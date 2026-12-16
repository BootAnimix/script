//! Drawing. Reads application state and never changes the project.

use crate::app::{display_dir, CommandInfo, StatusKind, TuiApp, WorkspaceTab, COMMANDS};
use bootanimix_core::{
    DiagnosticSeverity, PartDeclaration, PlaybackMode, RepeatCount, ValidationOutcome,
};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph, Tabs, Wrap},
    Frame,
};

const ACCENT: Color = Color::Rgb(238, 83, 150);
const MUTED: Color = Color::DarkGray;

pub fn render(app: &mut TuiApp, f: &mut Frame) {
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(3),
    ])
    .areas(f.area());

    render_header(app, f, header);
    match app.tab {
        WorkspaceTab::Summary => render_summary(app, f, body),
        WorkspaceTab::Parts => render_parts(app, f, body),
        WorkspaceTab::Diagnostics => render_diagnostics(app, f, body),
        WorkspaceTab::Preview => render_preview(app, f, body),
        WorkspaceTab::Help => render_help(app, f, body),
    }
    render_footer(app, f, footer);
    if app.command_mode {
        render_suggestions(app, f, body);
    }
    if let Some(confirmation) = &app.confirmation {
        let area = centered(f.area(), 70, 7);
        let lines = vec![
            Line::from(confirmation.question.as_str()),
            Line::from(""),
            Line::from(vec!["y".bold(), " yes   ".into(), "n".bold(), " no".into()]),
        ];
        f.render_widget(Clear, area);
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: true })
                .block(Block::bordered().title(" Please confirm ").yellow()),
            area,
        );
    }
}

fn render_header(app: &TuiApp, f: &mut Frame, area: Rect) {
    let selected = WorkspaceTab::ALL.iter().position(|t| *t == app.tab);
    let mut title = format!(" BootAnimix {} ", env!("CARGO_PKG_VERSION"));
    if let Some(manifest) = app.manifest() {
        let marker = if app.is_dirty() { " (unsaved)" } else { "" };
        title = format!("{title}· {}{marker} ", manifest.name);
    }
    f.render_widget(
        Tabs::new(WorkspaceTab::ALL.map(WorkspaceTab::title))
            .select(selected)
            .highlight_style(Style::new().fg(ACCENT).add_modifier(Modifier::BOLD))
            .block(Block::bordered().title(title)),
        area,
    );
}

fn render_footer(app: &TuiApp, f: &mut Frame, area: Rect) {
    if app.command_mode {
        // Keep the end of a long command, where the cursor is, in view.
        let room = area.width.saturating_sub(4) as usize;
        let length = app.command_input.chars().count();
        let visible: String = app
            .command_input
            .chars()
            .skip(length.saturating_sub(room))
            .collect();
        f.render_widget(
            Paragraph::new(format!(":{visible}█"))
                .block(Block::bordered().title(" Command · Tab completes, Esc cancels ")),
            area,
        );
        return;
    }
    let (title, text, color) = match (&app.busy, &app.status) {
        (Some(label), _) => (" Working ", format!("{label}…"), Color::Yellow),
        (None, (StatusKind::Info, text)) => (" Status ", text.clone(), Color::Reset),
        (None, (StatusKind::Success, text)) => (" Done ", text.clone(), Color::Green),
        (None, (StatusKind::Error, text)) => (" Problem ", text.clone(), Color::Red),
    };
    f.render_widget(
        Paragraph::new(text)
            .fg(color)
            .block(Block::bordered().title(title)),
        area,
    );
}

fn render_suggestions(app: &TuiApp, f: &mut Frame, body: Rect) {
    let lines: Vec<Line> = app
        .suggestions()
        .iter()
        .take(8)
        .map(|c| command_line(c))
        .collect();
    let height = (lines.len() as u16 + 2).min(body.height);
    if lines.is_empty() || height < 3 {
        return;
    }
    let area = Rect {
        y: body.y + body.height - height,
        height,
        ..body
    };
    f.render_widget(Clear, area);
    f.render_widget(Paragraph::new(lines).block(Block::bordered()), area);
}

fn command_line(command: &CommandInfo) -> Line<'static> {
    let CommandInfo { name, args, help } = command;
    let width = 28usize.saturating_sub(name.len());
    Line::from(vec![
        Span::styled(format!(":{name} "), Style::new().fg(ACCENT)),
        Span::raw(format!("{args:<width$}")),
        Span::styled(*help, Style::new().fg(MUTED)),
    ])
}

/// Draw wrapped lines with the shared scroll offset, clamped to the content.
fn scrollable(
    scroll: &mut usize,
    f: &mut Frame,
    area: Rect,
    title: impl Into<String>,
    lines: Vec<Line>,
) {
    let inner_width = area.width.saturating_sub(2).max(1) as usize;
    let rows: usize = lines
        .iter()
        .map(|l| l.width().div_ceil(inner_width).max(1))
        .sum();
    let visible = area.height.saturating_sub(2) as usize;
    let max_scroll = rows.saturating_sub(visible).min(u16::MAX as usize);
    *scroll = (*scroll).min(max_scroll);
    let mut block = Block::bordered().title(title.into());
    if max_scroll > 0 {
        block = block.title_bottom(format!(" ↑↓ {}/{} ", *scroll + 1, max_scroll + 1));
    }
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((*scroll as u16, 0))
            .block(block),
        area,
    );
}

fn render_summary(app: &mut TuiApp, f: &mut Frame, area: Rect) {
    let muted = Style::new().fg(MUTED);
    let field = |name: &str, value: Span<'static>| {
        Line::from(vec![Span::styled(format!("{name:<12}"), muted), value])
    };
    let lines = match (app.manifest(), &app.project_dir) {
        (Some(m), Some(dir)) => {
            let desc = &m.descriptor;
            let frames: usize = m.parts.iter().map(|p| p.frames.len()).sum();
            let state = match app.validation.as_ref().map(|v| v.outcome) {
                Some(ValidationOutcome::Valid) => "ready to build".green(),
                Some(ValidationOutcome::ValidWithWarnings) => {
                    "ready to build, with warnings (press 3)".yellow()
                }
                Some(ValidationOutcome::Invalid) => "has problems (press 3)".red(),
                None => "not checked".into(),
            };
            let mut lines = vec![
                field("Project", m.name.clone().into()),
                field("Folder", display_dir(dir).into()),
                field(
                    "Animation",
                    format!("{}x{} at {} fps", desc.width, desc.height, desc.fps).into(),
                ),
                field(
                    "Content",
                    format!("{} parts, {frames} frames", desc.parts.len()).into(),
                ),
                field("State", state),
                field(
                    "Magisk",
                    format!("{} replaces /{}", m.magisk.module_id, m.magisk.target_path).into(),
                ),
            ];
            if !m.import_warnings.is_empty() {
                lines.push(Line::from(""));
                lines.push(Line::from("Import notes".bold()));
                let notes = m.import_warnings.iter();
                lines.extend(notes.map(|w| Line::from(format!("• {w}"))));
            }
            lines
        }
        _ => {
            let mut lines = vec![
                Line::from("No project is open.".bold()),
                Line::from(""),
                Line::from("Press ':' and type one of these:"),
                Line::from(""),
            ];
            let starters = COMMANDS
                .iter()
                .filter(|c| matches!(c.name, "open" | "import" | "sample"));
            lines.extend(starters.map(command_line));
            lines
        }
    };
    scrollable(&mut app.scroll, f, area, " Summary ", lines);
}

fn describe(part: &PartDeclaration) -> String {
    let repeat = match part.repeat {
        RepeatCount::Infinite => "until booted".to_string(),
        RepeatCount::Finite(n) => format!("{n}x"),
    };
    let mut text = match part.mode {
        PlaybackMode::PlayInterruptible => format!("p {repeat}"),
        PlaybackMode::PlayToCompletion => format!("c {repeat}"),
        PlaybackMode::FadeOut(n) => format!("f {repeat}, fade {n}"),
        PlaybackMode::SystemFallback => "device animation".to_string(),
    };
    if part.pause_frames > 0 {
        text += &format!(", hold {}", part.pause_frames);
    }
    text
}

fn render_parts(app: &mut TuiApp, f: &mut Frame, area: Rect) {
    let Some(manifest) = app.manifest() else {
        return render_summary(app, f, area);
    };
    let [left, right] =
        Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)]).areas(area);

    let parts = &manifest.descriptor.parts;
    let visible = left.height.saturating_sub(2) as usize;
    let first = (app.selected_part + 1).saturating_sub(visible);
    let rows: Vec<Line> = parts
        .iter()
        .enumerate()
        .skip(first)
        .take(visible)
        .map(|(idx, part)| {
            let text = format!("{:<14} {}", part.path, describe(part));
            if idx == app.selected_part {
                Line::from(format!("▸ {text}")).fg(ACCENT).bold()
            } else {
                Line::from(format!("  {text}"))
            }
        })
        .collect();
    f.render_widget(
        Paragraph::new(rows).block(Block::bordered().title(" Parts · j/k select ")),
        left,
    );

    // Frames are looked up by name: `$SYSTEM` and shared parts shift the indices.
    let name = parts
        .get(app.selected_part)
        .map(|p| p.path.clone())
        .unwrap_or_default();
    let lines: Vec<Line> = manifest
        .part(&name)
        .map(|part| {
            part.frames
                .iter()
                .enumerate()
                .map(|(i, frame)| {
                    let trim = frame.trim.map(|t| format!("  {t}")).unwrap_or_default();
                    Line::from(format!("{:>4}  {}{trim}", i + 1, frame.relative_path))
                })
                .collect()
        })
        .unwrap_or_default();
    let title = format!(" {name} · {} frames · PgUp/PgDn ", lines.len());
    scrollable(&mut app.scroll, f, right, title, lines);
}

fn render_diagnostics(app: &mut TuiApp, f: &mut Frame, area: Rect) {
    let muted = Style::new().fg(MUTED);
    let lines = match &app.validation {
        None => vec![Line::from("Open a project to check it.")],
        Some(report) if report.diagnostics.is_empty() => {
            vec![Line::from("No problems found.".green())]
        }
        Some(report) => report
            .diagnostics
            .iter()
            .flat_map(|d| {
                let label = match d.severity {
                    _ if d.blocks_export => "error ".red(),
                    DiagnosticSeverity::Error => "error ".red(),
                    DiagnosticSeverity::Warning => "warning ".yellow(),
                    DiagnosticSeverity::Info => "note ".cyan(),
                };
                [
                    Line::from(vec![
                        label,
                        Span::raw(d.message.clone()),
                        Span::styled(format!("  {}", d.code), muted),
                    ]),
                    Line::styled(format!("  → {}", d.remediation), muted),
                    Line::from(""),
                ]
            })
            .collect(),
    };
    let title = " Diagnostics · v checks again ";
    scrollable(&mut app.scroll, f, area, title, lines);
}

fn render_preview(app: &mut TuiApp, f: &mut Frame, area: Rect) {
    let Some(schedule) = app.schedule.as_ref().filter(|s| !s.frames.is_empty()) else {
        f.render_widget(
            Paragraph::new("Nothing to preview yet.").block(Block::bordered().title(" Preview ")),
            area,
        );
        return;
    };
    let frame = &schedule.frames[app.preview_tick.min(schedule.frames.len() - 1)];
    let booted = schedule
        .boot_exit_tick
        .is_some_and(|exit| app.preview_tick >= exit);
    let info = format!(
        " {} {}/{} · {:.2}s · {} frame {}{}{} ",
        if app.playing { "▶" } else { "‖" },
        app.preview_tick + 1,
        schedule.frames.len(),
        frame.timestamp_seconds,
        frame.part_name,
        frame.frame_index_in_part + 1,
        if frame.is_pause_hold { " (hold)" } else { "" },
        if booted { " · boot finished" } else { "" },
    );
    let block = Block::bordered()
        .title(info)
        .title_bottom(" space plays, ←/→ steps ");
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.is_empty() {
        return;
    }

    // A character cell is about twice as tall as wide, so it holds two pixels:
    // '▀' paints the upper one and the background colour the lower one.
    match app.preview_image((inner.width as u32, inner.height as u32 * 2)) {
        Some(Ok(image)) => {
            let columns = image.width() as u16;
            let rows = image.height().div_ceil(2) as u16;
            let left = inner.x + inner.width.saturating_sub(columns) / 2;
            let top = inner.y + inner.height.saturating_sub(rows) / 2;
            let color = |x: u16, y: u32| {
                image
                    .get_pixel_checked(x as u32, y)
                    .map_or(Color::Reset, |p| Color::Rgb(p[0], p[1], p[2]))
            };
            let buffer = f.buffer_mut();
            for y in 0..rows {
                for x in 0..columns {
                    if let Some(cell) = buffer.cell_mut((left + x, top + y)) {
                        cell.set_char('▀')
                            .set_fg(color(x, y as u32 * 2))
                            .set_bg(color(x, y as u32 * 2 + 1));
                    }
                }
            }
        }
        Some(Err(message)) => f.render_widget(
            Paragraph::new(message).red().wrap(Wrap { trim: true }),
            inner,
        ),
        None => {}
    }
}

fn render_help(app: &mut TuiApp, f: &mut Frame, area: Rect) {
    let key = |keys: &str, help: &str| {
        Line::from(vec![
            Span::styled(format!("{keys:<14}"), Style::new().fg(ACCENT)),
            Span::raw(help.to_string()),
        ])
    };
    let mut lines = vec![
        Line::from("Keys".bold()),
        key("1-5, Tab", "Switch panes"),
        key("j/k, ↑/↓", "Select a part, or scroll"),
        key("PgUp/PgDn", "Scroll quickly"),
        key("space, ←/→", "Play or step the preview"),
        key("Ctrl+Z, u", "Undo"),
        key("Ctrl+Y, r", "Redo"),
        key("Ctrl+S, s", "Save"),
        key("v", "Check the project again"),
        key("q, Ctrl+C", "Quit"),
        Line::from(""),
        Line::from("Commands · press ':' first, quote paths with spaces".bold()),
    ];
    lines.extend(COMMANDS.iter().map(command_line));
    lines.extend([
        Line::from(""),
        Line::from("How parts end".bold()),
        key(
            "p",
            "Stops as soon as Android has booted. Use it for loops.",
        ),
        key("c", "Always plays to the end. Use it for an outro."),
        key("f <frames>", "Like p, but fades out instead of cutting."),
    ]);
    scrollable(&mut app.scroll, f, area, " Help ", lines);
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let (width, height) = (width.min(area.width), height.min(area.height));
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}
