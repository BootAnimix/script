//! Application state, key handling, and commands. Contains no drawing code.

use bootanimix_core::{
    build_playback_schedule, build_project_to_archive, create_sample_project, detect_ffmpeg,
    export_magisk_module, export_preview_video_with_ffmpeg, export_samsung_module, holds_project,
    import_to_project, render_frame, scale_to, validate_project_cached, CoreError,
    EditableProjectSession, ExistingProject, ImportOptions, PlaybackMode, PlaybackSchedule,
    ProjectManifest, RepeatCount, RgbColor, RgbaImage, ScheduleOptions, ValidationCache,
    ValidationOutcome, ValidationReport, MANIFEST_FILE_NAME,
};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceTab {
    Summary,
    Parts,
    Diagnostics,
    Preview,
    Help,
}

impl WorkspaceTab {
    pub const ALL: [WorkspaceTab; 5] = [
        Self::Summary,
        Self::Parts,
        Self::Diagnostics,
        Self::Preview,
        Self::Help,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Summary => "1 Summary",
            Self::Parts => "2 Parts",
            Self::Diagnostics => "3 Diagnostics",
            Self::Preview => "4 Preview",
            Self::Help => "5 Help",
        }
    }
}

pub struct CommandInfo {
    pub name: &'static str,
    pub args: &'static str,
    pub help: &'static str,
}

const fn cmd(name: &'static str, args: &'static str, help: &'static str) -> CommandInfo {
    CommandInfo { name, args, help }
}

/// Every command, in help order.
pub const COMMANDS: &[CommandInfo] = &[
    cmd("open", "<project>", "Open a project folder"),
    cmd(
        "import",
        "<source> <project>",
        "Import frames, .zip, .qmg, video",
    ),
    cmd("sample", "<project>", "Create a sample project"),
    cmd("save", "", "Save the project"),
    cmd("build", "<out.zip>", "Build bootanimation.zip"),
    cmd("magisk", "<out.zip>", "Export a Magisk module"),
    cmd("samsung", "<out.zip>", "Export a module for Samsung phones"),
    cmd("video", "<out.mp4>", "Render a preview video (FFmpeg)"),
    cmd("size", "<WxH>", "Set the animation size"),
    cmd("fps", "<n>", "Set the frame rate"),
    cmd("mode", "p | c | f <frames>", "Set how the part ends"),
    cmd("repeat", "<n>", "Repeat the part (0 = until booted)"),
    cmd("pause", "<frames>", "Hold the part's last frame"),
    cmd("bg", "<#RRGGBB> | none", "Set the part's background"),
    cmd("addpart", "<name>", "Add an empty part"),
    cmd("rmpart", "", "Remove the selected part"),
    cmd("undo", "", "Undo the last edit"),
    cmd("redo", "", "Redo the last undone edit"),
    cmd("validate", "", "Check the project again"),
    cmd("doctor", "", "Check for FFmpeg"),
    cmd("quit", "", "Leave the workspace"),
];

const NO_PROJECT: &str = "Open a project first, for example with ':open <project>'.";

/// Longest stretch of timeline to lay out: a minute at 60 fps.
const PREVIEW_TICKS: usize = 3600;

fn preview_options() -> ScheduleOptions {
    ScheduleOptions {
        max_window_ticks: PREVIEW_TICKS,
        infinite_loop_limit: Some(2),
        ..Default::default()
    }
}

struct LoadedProject {
    manifest: ProjectManifest,
    dir: PathBuf,
    validation: ValidationReport,
    message: String,
}

enum WorkerEvent {
    Loaded(Box<LoadedProject>),
    Done(String),
    Failed(String),
}

/// A command waiting for a yes/no answer.
pub struct Confirmation {
    pub question: String,
    command: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    Info,
    Success,
    Error,
}

struct RenderedFrame {
    tick: usize,
    max: (u32, u32),
    image: Result<RgbaImage, String>,
}

pub struct TuiApp {
    pub tab: WorkspaceTab,
    pub project_dir: Option<PathBuf>,
    pub session: Option<EditableProjectSession>,
    pub validation: Option<ValidationReport>,
    pub schedule: Option<PlaybackSchedule>,
    /// Index into `descriptor.parts`, not into the asset list.
    pub selected_part: usize,
    pub preview_tick: usize,
    pub playing: bool,
    pub scroll: usize,
    pub command_input: String,
    pub command_mode: bool,
    pub confirmation: Option<Confirmation>,
    pub status: (StatusKind, String),
    /// Label of the background operation in progress.
    pub busy: Option<String>,
    pub should_quit: bool,
    command_history: Vec<String>,
    history_cursor: Option<usize>,
    last_advance: Instant,
    cache: Arc<Mutex<ValidationCache>>,
    rendered: Option<RenderedFrame>,
    tx: Sender<WorkerEvent>,
    rx: Receiver<WorkerEvent>,
}

impl TuiApp {
    pub fn new(initial_project: Option<PathBuf>) -> Self {
        let (tx, rx) = mpsc::channel();
        let mut app = Self {
            tab: WorkspaceTab::Summary,
            project_dir: None,
            session: None,
            validation: None,
            schedule: None,
            selected_part: 0,
            preview_tick: 0,
            playing: false,
            scroll: 0,
            command_input: String::new(),
            command_mode: false,
            confirmation: None,
            status: (
                StatusKind::Info,
                "Press ':' for commands, 5 for help, q to quit.".to_string(),
            ),
            busy: None,
            should_quit: false,
            command_history: Vec::new(),
            history_cursor: None,
            last_advance: Instant::now(),
            cache: Arc::default(),
            rendered: None,
            tx,
            rx,
        };
        if let Some(path) = initial_project {
            app.open_project(path);
        }
        app
    }

    pub fn manifest(&self) -> Option<&ProjectManifest> {
        self.session.as_ref().map(EditableProjectSession::current)
    }

    pub fn is_dirty(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(EditableProjectSession::is_dirty)
    }

    fn say(&mut self, kind: StatusKind, message: impl Into<String>) {
        self.status = (kind, message.into());
    }

    // --------------------------------------------------------- background work

    /// Run `work` on a worker thread. Exactly one result always comes back,
    /// even if the work panics, so the interface can never stay stuck on busy.
    fn run_in_background(
        &mut self,
        label: &str,
        work: impl FnOnce() -> Result<WorkerEvent, CoreError> + Send + 'static,
    ) {
        self.busy = Some(label.to_string());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let event = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)) {
                Ok(Ok(event)) => event,
                Ok(Err(err)) => WorkerEvent::Failed(err.to_string()),
                Err(_) => WorkerEvent::Failed("unexpected internal error".to_string()),
            };
            let _ = tx.send(event);
        });
    }

    fn load_in_background(
        &mut self,
        label: &str,
        load: impl FnOnce() -> Result<(ProjectManifest, PathBuf, String), CoreError> + Send + 'static,
    ) {
        let cache = Arc::clone(&self.cache);
        self.run_in_background(label, move || {
            let (manifest, dir, message) = load()?;
            let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
            let validation = validate_project_cached(&manifest, &dir, &mut cache)?;
            Ok(WorkerEvent::Loaded(Box::new(LoadedProject {
                manifest,
                dir,
                validation,
                message,
            })))
        });
    }

    fn open_project(&mut self, path: PathBuf) {
        self.load_in_background("Opening project", move || {
            let (manifest, dir) = ProjectManifest::load_project(&path)?;
            let message = format!("Opened '{}'.", manifest.name);
            Ok((manifest, dir, message))
        });
    }

    /// Apply finished background work and advance playback.
    pub fn tick(&mut self) {
        while let Ok(event) = self.rx.try_recv() {
            self.busy = None;
            match event {
                WorkerEvent::Loaded(loaded) => {
                    let suffix = match loaded.manifest.import_warnings.len() {
                        0 => "",
                        _ => " Import notes are listed in Summary.",
                    };
                    self.session = Some(EditableProjectSession::new(loaded.manifest));
                    self.project_dir = Some(loaded.dir);
                    self.validation = Some(loaded.validation);
                    self.selected_part = 0;
                    self.preview_tick = 0;
                    self.scroll = 0;
                    self.playing = false;
                    self.rebuild_schedule();
                    self.say(StatusKind::Success, loaded.message + suffix);
                }
                WorkerEvent::Done(message) => self.say(StatusKind::Success, message),
                WorkerEvent::Failed(message) => self.say(StatusKind::Error, message),
            }
        }

        if self.playing {
            let (fps, len) = self
                .schedule
                .as_ref()
                .map_or((1, 0), |s| (s.fps.max(1), s.frames.len()));
            // Skip ticks rather than slow down when drawing cannot keep up.
            let due = (self.last_advance.elapsed().as_secs_f64() * fps as f64) as usize;
            if due > 0 && len > 0 {
                self.preview_tick = (self.preview_tick + due) % len;
                self.last_advance = Instant::now();
            }
        }
    }

    fn rebuild_schedule(&mut self) {
        self.rendered = None;
        self.schedule = self
            .manifest()
            .map(|manifest| build_playback_schedule(manifest, preview_options()));
        let len = self.schedule.as_ref().map_or(0, |s| s.frames.len());
        self.preview_tick = self.preview_tick.min(len.saturating_sub(1));
    }

    fn revalidate(&mut self) -> Result<(), CoreError> {
        if let (Some(session), Some(dir)) = (&self.session, &self.project_dir) {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            let report = validate_project_cached(session.current(), dir, &mut cache)?;
            self.validation = Some(report);
        }
        Ok(())
    }

    fn after_edit(&mut self) {
        let parts = self.manifest().map_or(0, |m| m.descriptor.parts.len());
        self.selected_part = self.selected_part.min(parts.saturating_sub(1));
        self.rebuild_schedule();
        if let Err(err) = self.revalidate() {
            self.say(StatusKind::Error, err.to_string());
        }
    }

    /// The current preview frame, scaled down to fit `max` pixels.
    pub fn preview_image(&mut self, max: (u32, u32)) -> Option<Result<&RgbaImage, &str>> {
        let schedule = self.schedule.as_ref()?;
        let dir = self.project_dir.as_ref()?;
        let frame = schedule.frames.get(self.preview_tick)?;
        let tick = self.preview_tick;
        let is_current = self
            .rendered
            .as_ref()
            .is_some_and(|r| r.tick == tick && r.max == max);
        if !is_current {
            let (w, h) = (schedule.width.max(1), schedule.height.max(1));
            let scale = (max.0 as f64 / w as f64).min(max.1 as f64 / h as f64);
            let fit = |side: u32| ((side as f64 * scale.min(1.0)) as u32).max(1);
            // Trim rectangles are in animation coordinates: compose first, then scale.
            let image = render_frame(dir, frame, (w, h))
                .map(|full| scale_to(&full, fit(w), fit(h)))
                .map_err(|e| e.to_string());
            self.rendered = Some(RenderedFrame { tick, max, image });
        }
        self.rendered
            .as_ref()
            .map(|r| r.image.as_ref().map_err(String::as_str))
    }

    // ------------------------------------------------------------------- keys

    pub fn handle_paste(&mut self, text: &str) {
        if self.command_mode {
            self.command_input
                .extend(text.chars().filter(|c| !c.is_control()));
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            if self.command_mode {
                self.leave_command_mode();
            } else {
                self.execute_line("quit");
            }
            return;
        }

        if let Some(confirmation) = self.confirmation.take() {
            match key.code {
                // Ctrl+Y is redo, not a yes.
                KeyCode::Char(_) if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.confirmation = Some(confirmation)
                }
                KeyCode::Char('y' | 'Y') | KeyCode::Enter => {
                    self.execute(confirmation.command, true)
                }
                KeyCode::Char('n' | 'N') | KeyCode::Esc => self.say(StatusKind::Info, "Cancelled."),
                // Any other key is probably a slip; keep asking.
                _ => self.confirmation = Some(confirmation),
            }
            return;
        }

        if self.command_mode {
            self.handle_command_key(key);
            return;
        }

        // Caps Lock changes the letter, so only Shift tells undo from redo.
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Char(c) if key.modifiers - KeyModifiers::SHIFT == KeyModifiers::CONTROL => {
                match c.to_ascii_lowercase() {
                    'z' if !shift => return self.execute_line("undo"),
                    'z' | 'y' => return self.execute_line("redo"),
                    's' => return self.execute_line("save"),
                    _ => {}
                }
            }
            _ => {}
        }

        let tabs = WorkspaceTab::ALL.len();
        let tab = WorkspaceTab::ALL
            .iter()
            .position(|t| *t == self.tab)
            .unwrap_or(0);
        match key.code {
            KeyCode::Char('q') => self.execute_line("quit"),
            KeyCode::Char(':') => {
                self.leave_command_mode();
                self.command_mode = true;
            }
            KeyCode::Tab => self.show_tab(WorkspaceTab::ALL[(tab + 1) % tabs]),
            KeyCode::BackTab => self.show_tab(WorkspaceTab::ALL[(tab + tabs - 1) % tabs]),
            KeyCode::Char(c @ '1'..='5') => {
                self.show_tab(WorkspaceTab::ALL[c as usize - '1' as usize])
            }
            KeyCode::Char('?') => self.show_tab(WorkspaceTab::Help),
            KeyCode::Down | KeyCode::Char('j') => self.move_vertical(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_vertical(-1),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_add(10),
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(10),
            KeyCode::Right | KeyCode::Char('l') => self.step_preview(1),
            KeyCode::Left | KeyCode::Char('h') => self.step_preview(-1),
            KeyCode::Char(' ') => {
                self.show_tab(WorkspaceTab::Preview);
                self.playing = !self.playing && self.schedule.is_some();
                self.last_advance = Instant::now();
            }
            KeyCode::Char('u') => self.execute_line("undo"),
            KeyCode::Char('r') => self.execute_line("redo"),
            KeyCode::Char('s') => self.execute_line("save"),
            KeyCode::Char('v') => self.execute_line("validate"),
            _ => {}
        }
    }

    fn show_tab(&mut self, tab: WorkspaceTab) {
        if self.tab != tab {
            self.tab = tab;
            self.scroll = 0;
            self.playing = false;
        }
    }

    fn move_vertical(&mut self, delta: isize) {
        if self.tab == WorkspaceTab::Parts {
            let parts = self.manifest().map_or(0, |m| m.descriptor.parts.len());
            if parts > 0 {
                self.selected_part =
                    (self.selected_part as isize + delta).rem_euclid(parts as isize) as usize;
                self.scroll = 0;
            }
        } else {
            self.scroll = self.scroll.saturating_add_signed(delta);
        }
    }

    fn step_preview(&mut self, delta: isize) {
        self.playing = false;
        let len = self.schedule.as_ref().map_or(0, |s| s.frames.len());
        if len > 0 {
            self.preview_tick =
                (self.preview_tick as isize + delta).rem_euclid(len as isize) as usize;
        }
    }

    fn leave_command_mode(&mut self) {
        self.command_mode = false;
        self.command_input.clear();
        self.history_cursor = None;
    }

    fn handle_command_key(&mut self, key: KeyEvent) {
        // AltGr, which types '@' or '\' on many layouts, reports both modifiers.
        let alt_gr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        let is_text = !key.modifiers.intersects(alt_gr) || key.modifiers.contains(alt_gr);
        match key.code {
            KeyCode::Esc => self.leave_command_mode(),
            KeyCode::Enter => {
                let line = self.command_input.trim().to_string();
                self.leave_command_mode();
                if line.is_empty() {
                    return;
                }
                if self.command_history.last() != Some(&line) {
                    self.command_history.push(line.clone());
                }
                self.execute_line(&line);
            }
            KeyCode::Backspace => {
                if self.command_input.pop().is_none() {
                    self.leave_command_mode();
                }
            }
            KeyCode::Tab => self.autocomplete(),
            KeyCode::Up if !self.command_history.is_empty() => {
                let last = self.command_history.len() - 1;
                let index = self.history_cursor.map_or(last, |i| i.saturating_sub(1));
                self.history_cursor = Some(index);
                self.command_input = self.command_history[index].clone();
            }
            KeyCode::Down => {
                self.history_cursor = self
                    .history_cursor
                    .map(|i| i + 1)
                    .filter(|i| *i < self.command_history.len());
                self.command_input = self
                    .history_cursor
                    .map_or_else(String::new, |i| self.command_history[i].clone());
            }
            KeyCode::Char(c) if is_text => self.command_input.push(c),
            _ => {}
        }
    }

    /// Commands that match what has been typed so far.
    pub fn suggestions(&self) -> Vec<&'static CommandInfo> {
        let (typed, has_args) = match self.command_input.split_once(' ') {
            Some((name, _)) => (name, true),
            None => (self.command_input.as_str(), false),
        };
        COMMANDS
            .iter()
            .filter(|c| {
                if has_args {
                    c.name == typed
                } else {
                    c.name.starts_with(typed)
                }
            })
            .collect()
    }

    fn autocomplete(&mut self) {
        if self.command_input.contains(' ') {
            return;
        }
        if let Some(command) = self.suggestions().first() {
            self.command_input = command.name.to_string();
            if !command.args.is_empty() {
                self.command_input.push(' ');
            }
        }
    }

    // --------------------------------------------------------------- commands

    fn ask(&mut self, question: impl Into<String>, command: Vec<String>) {
        self.confirmation = Some(Confirmation {
            question: question.into(),
            command,
        });
    }

    fn execute_line(&mut self, line: &str) {
        match split_arguments(line) {
            Ok(command) => self.execute(command, false),
            Err(message) => self.say(StatusKind::Error, message),
        }
    }

    fn execute(&mut self, command: Vec<String>, confirmed: bool) {
        if let Err(message) = self.try_execute(command, confirmed) {
            self.say(StatusKind::Error, message);
        }
    }

    fn try_execute(&mut self, command: Vec<String>, confirmed: bool) -> Result<(), String> {
        let words: Vec<&str> = command.iter().map(String::as_str).collect();
        let Some((&name, args)) = words.split_first() else {
            return Ok(());
        };
        if name == "quit" || name == "q" {
            let reason = match &self.busy {
                Some(label) => Some(format!("{label} is still running. Quit anyway?")),
                None if self.is_dirty() => {
                    Some("There are unsaved changes. Quit without saving?".to_string())
                }
                None => None,
            };
            match reason.filter(|_| !confirmed) {
                Some(question) => self.ask(question, command),
                None => self.should_quit = true,
            }
            return Ok(());
        }

        let Some(info) = COMMANDS.iter().find(|c| c.name == name) else {
            return Err(format!("Unknown command '{name}'. Press 5 for help."));
        };
        let usage = || format!("Usage: :{} {}", info.name, info.args);
        if let Some(label) = &self.busy {
            return Err(format!("{label} is still running. Please wait."));
        }

        match (name, args) {
            ("open", [_, ..]) => {
                if self.is_dirty() && !confirmed {
                    self.ask("There are unsaved changes. Discard them?", command);
                    return Ok(());
                }
                self.open_project(PathBuf::from(args.join(" ")));
            }
            ("import", [source, target]) => {
                self.create_project(Some(PathBuf::from(source)), target, &command, confirmed)
            }
            ("sample", [target]) => self.create_project(None, target, &command, confirmed),
            ("build" | "magisk" | "samsung" | "video", [_, ..]) => {
                let (manifest, dir) = self.open_files()?;
                let output = PathBuf::from(args.join(" "));
                if output.exists() && !confirmed {
                    let question = format!("'{}' exists. Replace it?", output.display());
                    self.ask(question, command);
                    return Ok(());
                }
                self.export(info.name, manifest, dir, output);
            }
            ("save", []) => {
                let (manifest, dir) = self.open_files()?;
                manifest
                    .save_to_file(&dir.join(MANIFEST_FILE_NAME))
                    .map_err(|e| e.to_string())?;
                if let Some(session) = &mut self.session {
                    session.mark_saved();
                }
                self.say(StatusKind::Success, "Saved.");
            }
            ("undo" | "redo", []) => {
                let session = self.session.as_mut().ok_or(NO_PROJECT)?;
                let (verb, label) = match name {
                    "undo" => ("Undid", session.undo()),
                    _ => ("Redid", session.redo()),
                };
                let label = label.ok_or_else(|| format!("Nothing to {name}."))?;
                self.after_edit();
                self.say(StatusKind::Info, format!("{verb}: {label}"));
            }
            ("validate", []) => {
                self.open_files()?;
                self.revalidate().map_err(|e| e.to_string())?;
                let (kind, message) = match self.validation.as_ref().map(|v| v.outcome) {
                    Some(ValidationOutcome::Invalid) => {
                        (StatusKind::Error, "Problems found. Press 3 for details.")
                    }
                    Some(ValidationOutcome::ValidWithWarnings) => (
                        StatusKind::Info,
                        "Valid, with warnings. Press 3 for details.",
                    ),
                    _ => (StatusKind::Success, "The project is valid."),
                };
                self.say(kind, message);
            }
            ("doctor", []) => {
                let message = match detect_ffmpeg(None).version_line {
                    Some(version) => format!("Everything is available. {version}"),
                    None => "FFmpeg not found: video import and export are unavailable.".into(),
                };
                self.say(StatusKind::Info, message);
            }
            ("size" | "fps" | "mode" | "repeat" | "pause" | "bg" | "addpart" | "rmpart", _) => {
                self.edit(name, args, usage)?
            }
            _ => return Err(usage()),
        }
        Ok(())
    }

    /// Import `source`, or create the sample when there is none.
    fn create_project(
        &mut self,
        source: Option<PathBuf>,
        target: &str,
        command: &[String],
        confirmed: bool,
    ) {
        let target = PathBuf::from(target);
        if !confirmed {
            let mut concerns = Vec::new();
            if self.is_dirty() {
                concerns.push("Your unsaved changes will be lost.".to_string());
            }
            if holds_project(&target) {
                concerns.push(format!(
                    "The project in '{}' will be replaced.",
                    target.display()
                ));
            }
            if !concerns.is_empty() {
                let question = format!("{} Continue?", concerns.join(" "));
                self.ask(question, command.to_vec());
                return;
            }
        }
        let label = match source {
            Some(_) => "Importing",
            None => "Creating the sample",
        };
        self.load_in_background(label, move || {
            let manifest = match source {
                Some(source) => {
                    let options = ImportOptions {
                        existing: ExistingProject::Replace,
                        ..Default::default()
                    };
                    import_to_project(&source, &target, &options)?
                }
                None => create_sample_project(&target)?,
            };
            let message = format!("Created a project in '{}'.", target.display());
            Ok((manifest, target, message))
        });
    }

    fn open_files(&self) -> Result<(ProjectManifest, PathBuf), String> {
        match (self.manifest(), &self.project_dir) {
            (Some(manifest), Some(dir)) => Ok((manifest.clone(), dir.clone())),
            _ => Err(NO_PROJECT.to_string()),
        }
    }

    fn edit(
        &mut self,
        name: &str,
        args: &[&str],
        usage: impl Fn() -> String,
    ) -> Result<(), String> {
        let part = self.selected_part;
        let session = self.session.as_mut().ok_or(NO_PROJECT)?;
        let number = |text: &str| text.parse::<u32>().map_err(|_| usage());
        let changed = match (name, args) {
            ("size", [size]) => {
                let (w, h) = size.split_once(['x', 'X']).ok_or_else(&usage)?;
                session.set_dimensions(number(w)?, number(h)?)
            }
            ("fps", [fps]) => session.set_fps(number(fps)?),
            ("mode", ["p"]) => {
                session.edit_part(part, |p| p.mode = PlaybackMode::PlayInterruptible)
            }
            ("mode", ["c"]) => session.edit_part(part, |p| p.mode = PlaybackMode::PlayToCompletion),
            ("mode", ["f", frames]) => {
                let frames = number(frames)?;
                session.edit_part(part, |p| p.mode = PlaybackMode::FadeOut(frames))
            }
            ("repeat", [count]) => {
                let repeat = RepeatCount::from_raw(number(count)?);
                session.edit_part(part, |p| p.repeat = repeat)
            }
            ("pause", [frames]) => {
                let frames = number(frames)?;
                session.edit_part(part, |p| p.pause_frames = frames)
            }
            ("bg", [color]) => {
                let color = match *color {
                    "none" => None,
                    hex => Some(RgbColor::parse_hex(hex).ok_or_else(&usage)?),
                };
                session.edit_part(part, |p| p.background_color = color)
            }
            ("addpart", [part_name]) => session.add_part(part_name),
            ("rmpart", []) => session.remove_part(part),
            _ => return Err(usage()),
        }
        .map_err(|e| e.to_string())?;

        if changed {
            let label = session.undo_label().unwrap_or_default().to_string();
            self.after_edit();
            self.say(
                StatusKind::Success,
                format!("{label}. Press Ctrl+Z to undo."),
            );
        } else {
            self.say(StatusKind::Info, "Nothing changed.");
        }
        Ok(())
    }

    fn export(
        &mut self,
        kind: &'static str,
        manifest: ProjectManifest,
        dir: PathBuf,
        output: PathBuf,
    ) {
        let label = match kind {
            "build" => "Building",
            "magisk" | "samsung" => "Exporting the module",
            _ => "Rendering the video",
        };
        self.run_in_background(label, move || {
            let message = match kind {
                "build" => {
                    let report = build_project_to_archive(&manifest, &dir, &output)?;
                    format!(
                        "Built {} ({} frames, {} bytes, verified).",
                        report.output_path, report.frame_count, report.output_size_bytes
                    )
                }
                "magisk" => {
                    let report = export_magisk_module(&manifest, &dir, &output)?;
                    format!("Exported module {}.", report.module_zip_path)
                }
                "samsung" => {
                    let report = export_samsung_module(&manifest, &dir, &output)?;
                    let notes: String = report.plan.notes.iter().map(|n| format!(" {n}")).collect();
                    format!("Exported module {}.{notes}", report.module_zip_path)
                }
                _ => {
                    let options = preview_options();
                    export_preview_video_with_ffmpeg(&manifest, &dir, &output, options, None)?;
                    format!("Rendered {}.", output.display())
                }
            };
            Ok(WorkerEvent::Done(message))
        });
    }
}

/// Split a command line into words. Quotes group words, so paths with spaces
/// work; backslashes are literal because they are Windows path separators.
fn split_arguments(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut current: Option<String> = None;
    let mut quote: Option<char> = None;
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => current.get_or_insert_with(String::new).push(c),
            // An apostrophe inside a word is just an apostrophe.
            None if c == '"' || (c == '\'' && current.is_none()) => {
                quote = Some(c);
                current.get_or_insert_with(String::new);
            }
            None if c.is_whitespace() => words.extend(current.take()),
            None => current.get_or_insert_with(String::new).push(c),
        }
    }
    if quote.is_some() {
        return Err("Missing closing quote.".to_string());
    }
    words.extend(current);
    Ok(words)
}

/// A project directory for display; a bare manifest path has an empty parent.
pub fn display_dir(dir: &Path) -> String {
    if dir.as_os_str().is_empty() {
        ".".to_string()
    } else {
        dir.display().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui;
    use ratatui::{backend::TestBackend, Terminal};

    fn wait(app: &mut TuiApp) {
        let start = Instant::now();
        while app.busy.is_some() {
            assert!(start.elapsed().as_secs() < 60, "worker never finished");
            std::thread::sleep(std::time::Duration::from_millis(5));
            app.tick();
        }
    }

    fn press(app: &mut TuiApp, code: KeyCode) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn ctrl(app: &mut TuiApp, c: char) {
        app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
    }

    fn command(app: &mut TuiApp, line: &str) {
        press(app, KeyCode::Char(':'));
        line.chars().for_each(|c| press(app, KeyCode::Char(c)));
        press(app, KeyCode::Enter);
    }

    fn screen(app: &mut TuiApp, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| ui::render(app, f)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        buffer.content().iter().map(|c| c.symbol()).collect()
    }

    fn sample_app(dir: &Path) -> TuiApp {
        let mut app = TuiApp::new(None);
        // The space and the quotes are part of the test.
        let project = dir.join("my project");
        command(&mut app, &format!("sample \"{}\"", project.display()));
        wait(&mut app);
        assert_eq!(app.status.0, StatusKind::Success, "{}", app.status.1);
        app
    }

    #[test]
    fn every_tab_renders_at_any_size_with_and_without_a_project() {
        let dir = tempfile::tempdir().unwrap();
        for mut app in [TuiApp::new(None), sample_app(dir.path())] {
            for tab in WorkspaceTab::ALL {
                app.tab = tab;
                for (w, h) in [(120, 40), (80, 24), (30, 8), (5, 3), (1, 1)] {
                    app.command_mode = false;
                    screen(&mut app, w, h);
                    app.command_mode = true;
                    screen(&mut app, w, h);
                }
            }
        }
    }

    #[test]
    fn editing_undo_save_and_quit_guard() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = sample_app(dir.path());
        press(&mut app, KeyCode::Char('2'));
        press(&mut app, KeyCode::Char('j'));
        command(&mut app, "mode f 12");
        command(&mut app, "bg #102030");
        let part = &app.manifest().unwrap().descriptor.parts[1];
        assert_eq!(part.mode, PlaybackMode::FadeOut(12));
        assert_eq!(part.background_color, Some(RgbColor::new(16, 32, 48)));

        press(&mut app, KeyCode::Char('u'));
        let part = &app.manifest().unwrap().descriptor.parts[1];
        assert!(part.background_color.is_none());

        let has_background = |app: &TuiApp| {
            app.manifest().unwrap().descriptor.parts[1]
                .background_color
                .is_some()
        };
        ctrl(&mut app, 'y');
        assert!(has_background(&app));
        ctrl(&mut app, 'z');
        assert!(!has_background(&app));
        app.handle_key(KeyEvent::new(
            KeyCode::Char('Z'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));
        assert!(has_background(&app));
        ctrl(&mut app, 'z');

        press(&mut app, KeyCode::Char('q'));
        assert!(!app.should_quit && app.confirmation.is_some());
        ctrl(&mut app, 'y');
        assert!(
            !app.should_quit && app.confirmation.is_some(),
            "Ctrl+Y is not a yes"
        );
        press(&mut app, KeyCode::Char('n'));
        press(&mut app, KeyCode::Char('s'));
        assert!(!app.is_dirty());
        let (saved, _) = ProjectManifest::load_project(app.project_dir.as_ref().unwrap()).unwrap();
        assert_eq!(saved.descriptor.parts[1].mode, PlaybackMode::FadeOut(12));
        press(&mut app, KeyCode::Char('q'));
        assert!(app.should_quit);
    }

    #[test]
    fn exports_run_in_background_and_confirm_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = sample_app(dir.path());
        let zip = dir.path().join("out file.zip");
        let build = format!("build {}", zip.display());
        command(&mut app, &build);
        assert!(app.busy.is_some());
        command(&mut app, &build);
        assert!(app.status.1.contains("still running"));
        wait(&mut app);
        assert!(zip.is_file(), "{}", app.status.1);

        command(&mut app, &build);
        assert!(screen(&mut app, 140, 30).contains("Please confirm"));
        press(&mut app, KeyCode::Char('x'));
        assert!(app.confirmation.is_some(), "stray keys do not answer");
        press(&mut app, KeyCode::Char('y'));
        wait(&mut app);
        assert_eq!(app.status.0, StatusKind::Success);
    }

    #[test]
    fn a_samsung_export_says_what_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = sample_app(dir.path());
        let zip = dir.path().join("samsung.zip");
        command(&mut app, &format!("samsung {}", zip.display()));
        wait(&mut app);
        assert_eq!(app.status.0, StatusKind::Success, "{}", app.status.1);
        assert!(app.status.1.contains("Left out: 'part2'"));
        assert!(zip.is_file());
    }

    #[test]
    fn bad_input_is_reported_not_fatal() {
        let mut app = TuiApp::new(Some(PathBuf::from("definitely/not/here")));
        wait(&mut app);
        assert_eq!(app.status.0, StatusKind::Error);
        for line in [
            "fps 30", "build", "save", "undo", "import a", "nope", "open", "bg", "size 3",
        ] {
            app.status.0 = StatusKind::Info;
            command(&mut app, line);
            assert_eq!(app.status.0, StatusKind::Error, "{line}");
            assert!(app.busy.is_none());
        }
        command(&mut app, "open \"unfinished");
        assert!(app.status.1.contains("quote"));
    }

    #[test]
    fn command_line_editing() {
        let mut app = TuiApp::new(None);
        press(&mut app, KeyCode::Char(':'));
        press(&mut app, KeyCode::Char('d'));
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.command_input, "doctor");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char(':'));
        press(&mut app, KeyCode::Up);
        assert_eq!(app.command_input, "doctor");
        press(&mut app, KeyCode::Down);
        assert_eq!(app.command_input, "");
        app.handle_paste("open C:\\a b\n");
        assert_eq!(app.command_input, "open C:\\a b");
        assert_eq!(
            split_arguments(r#"import "C:\my files\x" 'b c' it's"#).unwrap(),
            ["import", r"C:\my files\x", "b c", "it's"]
        );
    }

    #[test]
    fn preview_shows_pixels_and_plays() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = sample_app(dir.path());
        press(&mut app, KeyCode::Char('4'));
        app.preview_tick = 40;
        assert!(screen(&mut app, 100, 40).contains('▀'));
        press(&mut app, KeyCode::Char(' '));
        assert!(app.playing);
        std::thread::sleep(std::time::Duration::from_millis(80));
        app.tick();
        assert!(app.preview_tick > 40);
        press(&mut app, KeyCode::Left);
        assert!(!app.playing);
    }
}
