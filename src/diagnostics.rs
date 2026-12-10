//! Benchmark-only application harness; it never opens an audio device.
use std::path::Path;

use crate::app::App;
pub use crate::browser::{BrowserState, DirectoryStats, build_directory_views, directory_stats};
pub use crate::library::Track;
use crate::persistence::RootState;
use crate::playback::{PlaybackBackend, PlaybackEvent};

#[derive(Default)]
struct SilentBackend;
impl PlaybackBackend for SilentBackend {
    fn load(&mut self, _: &Path) -> Result<(), String> {
        Ok(())
    }
    fn toggle_pause(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn set_paused(&mut self, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn seek_relative(&mut self, _: f64) -> Result<(), String> {
        Ok(())
    }
    fn seek_absolute(&mut self, _: f64) -> Result<(), String> {
        Ok(())
    }
    fn change_volume(&mut self, _: f64) -> Result<(), String> {
        Ok(())
    }
    fn set_volume(&mut self, _: f64) -> Result<(), String> {
        Ok(())
    }
    fn stop(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn poll_events(&mut self) -> Vec<PlaybackEvent> {
        Vec::new()
    }
    fn shutdown(&mut self) {}
}

/// Exercises viewport rendering, snapshot construction and indexed restoration.
pub struct SessionDiagnostics {
    app: App<SilentBackend>,
    saved: RootState,
    terminal: ratatui::Terminal<ratatui::backend::TestBackend>,
}
impl SessionDiagnostics {
    pub fn new(tracks: Vec<Track>) -> Self {
        let mut app = App::new("/music".into(), tracks, vec![], SilentBackend);
        app.play_selected();
        let saved = app.session_snapshot(Path::new("/music"));
        Self {
            app,
            saved,
            terminal: ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 32)).unwrap(),
        }
    }
    pub fn render(&mut self) {
        self.terminal
            .draw(|frame| crate::ui::draw(frame, &self.app.view()))
            .unwrap();
    }
    pub fn snapshot(&self) {
        std::hint::black_box(self.app.session_snapshot(Path::new("/music")));
    }
    pub fn restore(&mut self) {
        self.app.restore_session(Path::new("/music"), &self.saved);
    }
}
