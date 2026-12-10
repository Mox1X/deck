use std::io;
use std::path::PathBuf;
use std::time::Duration;

use clap::Parser;
use crossterm::event::{self, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ormancy_deck::Runtime;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// Root directory to scan recursively for music
    directory: Option<PathBuf>,
    /// Publish spectrum as JSON Lines on a local Unix socket
    #[arg(long)]
    spectrum_socket: Option<PathBuf>,
    /// Publish read-only now-playing JSON Lines on a local Unix socket
    #[arg(long)]
    now_playing_socket: Option<PathBuf>,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("ormancy-deck: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let cli = Cli::parse();
    let terminate = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut signals = Vec::new();
    for signal in [
        signal_hook::consts::SIGTERM,
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGHUP,
    ] {
        signals.push(
            signal_hook::flag::register(signal, terminate.clone()).map_err(|e| e.to_string())?,
        );
    }
    let _diagnostics = StderrGuard::new().map_err(|e| e.to_string())?;
    let mut runtime = Runtime::new(cli.directory)?;
    if let Some(path) = cli.spectrum_socket {
        runtime.bind_spectrum_socket(&path)?;
    }
    if let Some(path) = cli.now_playing_socket {
        runtime.bind_now_playing_socket(&path)?;
    }
    let mut terminal = TerminalGuard::new().map_err(|error| error.to_string())?;
    let mut previous_size = None;
    let loop_result = (|| -> Result<(), String> {
        while !runtime.should_quit() && !terminate.load(std::sync::atomic::Ordering::Relaxed) {
            let terminal_size = terminal
                .terminal
                .size()
                .map_err(|error| format!("cannot read terminal size: {error}"))?;
            runtime.resize(terminal_size.width, terminal_size.height);
            runtime.update(terminal_size.height);
            if previous_size != Some(terminal_size) || runtime.take_redraw() {
                terminal
                    .terminal
                    .draw(|frame| runtime.draw(frame))
                    .map_err(|error| error.to_string())?;
                previous_size = Some(terminal_size);
            }
            if event::poll(Duration::from_millis(50)).map_err(|error| error.to_string())?
                && let Event::Key(key) = event::read().map_err(|error| error.to_string())?
                && key.kind == KeyEventKind::Press
            {
                runtime.handle_key(key);
            }
        }
        Ok(())
    })();
    let shutdown = runtime.shutdown();
    for signal in signals {
        signal_hook::low_level::unregister(signal);
    }
    loop_result?;
    shutdown
}

struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<io::Stdout>>,
}

impl TerminalGuard {
    fn new() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(error) = execute!(stdout, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(error);
        }
        let backend = CrosstermBackend::new(stdout);
        match Terminal::new(backend) {
            Ok(terminal) => Ok(Self { terminal }),
            Err(error) => {
                let mut stdout = io::stdout();
                let _ = execute!(stdout, LeaveAlternateScreen);
                let _ = disable_raw_mode();
                Err(error)
            }
        }
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let _ = self.terminal.show_cursor();
    }
}

/// Prevent native audio libraries from writing over the alternate screen.
struct StderrGuard {
    saved: std::os::fd::OwnedFd,
    _file: std::fs::File,
}
impl StderrGuard {
    fn new() -> io::Result<Self> {
        use std::os::fd::{AsRawFd, FromRawFd};
        let file = tempfile::tempfile()?;
        // SAFETY: dup returns a new owned descriptor; stderr remains open.
        let saved = unsafe { libc::dup(libc::STDERR_FILENO) };
        if saved < 0 {
            return Err(io::Error::last_os_error());
        }
        let saved = unsafe { std::os::fd::OwnedFd::from_raw_fd(saved) };
        // SAFETY: both descriptors are live for the duration of the call.
        if unsafe { libc::dup2(file.as_raw_fd(), libc::STDERR_FILENO) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { saved, _file: file })
    }
}
impl Drop for StderrGuard {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        // SAFETY: saved owns the original stderr descriptor until this drop finishes.
        unsafe {
            libc::dup2(self.saved.as_raw_fd(), libc::STDERR_FILENO);
        }
    }
}
