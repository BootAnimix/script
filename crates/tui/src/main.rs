//! `bootanimix-tui`: a terminal workspace for editing boot animations.

mod app;
mod ui;

use app::TuiApp;
use crossterm::{
    event::{self, DisableBracketedPaste, EnableBracketedPaste, Event},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

const USAGE: &str = "\
A terminal workspace for editing Android boot animations.

Usage: bootanimix-tui [PROJECT]

Arguments:
  [PROJECT]  Project folder to open

Options:
  -h, --help     Print help
  -V, --version  Print version

Inside the workspace, press ':' for commands and 5 for help.";

/// Puts the terminal back to normal, also when the program panics.
struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        // From here on the guard undoes whatever part of the setup succeeded.
        let guard = Self;
        execute!(io::stdout(), EnterAlternateScreen)?;
        // Legacy Windows consoles do not support this; pasting still works as typing.
        let _ = execute!(io::stdout(), EnableBracketedPaste);
        Ok(guard)
    }

    fn restore() {
        let _ = execute!(io::stdout(), DisableBracketedPaste);
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
        let _ = disable_raw_mode();
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        Self::restore();
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let project = match args.as_slice() {
        [] => None,
        [arg] if arg == "--help" || arg == "-h" => {
            println!("bootanimix-tui {}\n{USAGE}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        [arg] if arg == "--version" || arg == "-V" => {
            println!("bootanimix-tui {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        [path] if !path.to_string_lossy().starts_with('-') => Some(PathBuf::from(path)),
        _ => {
            eprintln!("error: unexpected arguments\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        eprintln!(
            "error: bootanimix-tui needs an interactive terminal; use `bootanimix` in scripts"
        );
        return ExitCode::FAILURE;
    }
    match run(project) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(project: Option<PathBuf>) -> io::Result<()> {
    // Show panics on the normal screen instead of losing them with the
    // alternate one. Worker panics are caught and reported in the status bar.
    let main_thread = std::thread::current().id();
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().id() == main_thread {
            TerminalGuard::restore();
            default_hook(info);
        }
    }));

    let _guard = TerminalGuard::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let mut app = TuiApp::new(project);
    while !app.should_quit {
        app.tick();
        terminal.draw(|f| ui::render(&mut app, f))?;
        let wait = if app.playing { 10 } else { 50 };
        if event::poll(Duration::from_millis(wait))? {
            // Handle everything that is queued, so a paste or key repeat does
            // not redraw once per character.
            loop {
                match event::read()? {
                    Event::Key(key) => app.handle_key(key),
                    Event::Paste(text) => app.handle_paste(&text),
                    _ => {}
                }
                if !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
    }
    Ok(())
}
