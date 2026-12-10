use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::action::{Action, AppEffect, Panel, Visibility};
use crate::app_state::OverlayState;
use crate::app_view::AppView;
use crate::browser::BrowserState;
#[cfg(test)]
use crate::browser::DirectoryId;
pub use crate::browser::{SortDirection, SortKey};
use crate::library::{ScanResult, Track};
use crate::playback::{PlaybackBackend, PlaybackEvent, VisualizerSource};
use crate::queue::{AdvanceReason, Queue, QueueAction};
#[cfg(test)]
use crate::queue::{QueueItem, RepeatMode};

mod playback;
mod session;
use crate::theme::Theme;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaybackState {
    Stopped,
    Playing,
    Paused,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Focus {
    #[serde(rename = "folders", alias = "libraries")]
    Folders,
    #[serde(rename = "tracks")]
    Tracks,
    #[serde(rename = "queue")]
    Queue,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefreshSummary {
    pub added: usize,
    pub removed: usize,
    pub warnings: usize,
}

pub struct App<B> {
    pub root: String,
    pub(crate) help_text: String,
    pub(crate) terminal_width: u16,
    browser: BrowserState,
    pub focus: Focus,
    pub playing_path: Option<PathBuf>,
    overlay: OverlayState,
    pub state: PlaybackState,
    pub position: Option<f64>,
    pub duration: Option<f64>,
    pub volume: Option<f64>,
    pub status: Option<String>,
    pub warnings: Vec<String>,
    pub scan_progress: Option<usize>,
    pub should_quit: bool,
    pub theme: Theme,
    show_folders: bool,
    show_cava: bool,
    show_queue: bool,
    visualizer_bars: Vec<u16>,
    visualizer_error: Option<String>,
    status_deadline: Option<Instant>,
    queue: Queue,
    single: Option<crate::persistence::SinglePlayback>,
    suspended_queue_position: Option<f64>,
    pub(crate) playlist_binding: Option<crate::playlist_store::Binding>,
    playback: B,
    pub(crate) now_playing: crate::now_playing::Publisher,
    scan_warnings: Vec<String>,
    startup_warnings: Vec<String>,
    runtime_warnings: Vec<String>,
    warnings_revision: u64,
    overlay_layout: Option<(ratatui::layout::Rect, u64)>,
    filter_error: Option<String>,
    pub temporary_session: bool,
    pub(crate) pending_seek: Option<f64>,
    pub(crate) restore_seek_sent: bool,
    pub(crate) load_generation: u64,
    pub(crate) render_revision: u64,
    pub(crate) failed_items: HashSet<crate::queue::QueueItemId>,
    playlist_ids: Vec<String>,
    playlist_catalog_warnings: Vec<String>,
    playlist_load_notices: Vec<String>,
    visualizer_warning: Option<String>,
}

impl<B: PlaybackBackend> App<B> {
    pub(crate) fn add_warning(&mut self, warning: String) {
        if !self.runtime_warnings.contains(&warning) {
            if self.runtime_warnings.len() == 128 {
                self.runtime_warnings.remove(0);
            }
            self.runtime_warnings.push(warning);
        }
        self.rebuild_warnings();
    }

    pub fn view(&self) -> AppView<'_> {
        let mut view = AppView::new(
            &self.browser,
            &self.queue,
            &self.root,
            self.focus,
            self.playing_path.as_deref(),
            self.overlay.palette_open,
            &self.overlay.palette_query,
            self.state,
            self.position,
            self.duration,
            self.status.as_deref(),
            &self.warnings,
            self.overlay.show_help,
            self.overlay.show_warnings,
            self.overlay.warning_scroll,
            self.overlay.sort_picker,
            self.scan_progress,
            &self.theme,
            &self.playlist_ids,
            self.show_folders,
            self.show_cava,
            self.show_queue,
            &self.visualizer_bars,
            self.visualizer_error.as_deref(),
            self.visualizer_warning.is_some(),
        );
        view.temporary_session = self.temporary_session;
        view.help_text = &self.help_text;
        view.palette_error = self.overlay.palette_error.as_deref();
        view.palette_selected = self.overlay.palette_selected;
        view.queue_name = self
            .playlist_binding
            .as_ref()
            .map(|b| b.document.name.as_str());
        view.single_playback = self.single.is_some();
        view.help_scroll = self.overlay.help_scroll;
        view.playlist_dirty = self
            .playlist_binding
            .as_ref()
            .map_or(!self.queue.items().is_empty(), |b| b.dirty);
        view
    }

    pub fn dispatch(&mut self, action: Action) -> AppEffect {
        if let Some(effect) = self.dispatch_overlay_action(&action) {
            return effect;
        }

        use Action::*;
        match action {
            ActivateFocused => self.activate_or_play(),
            Resume => self.set_paused_absolute(false),
            Pause => self.set_paused_absolute(true),
            TogglePause => self.toggle_pause(),
            Next => self.next(),
            Previous => self.previous(),
            SetVolume(value) => {
                let result = self.playback.set_volume(f64::from(value));
                self.record(result);
            }
            ChangeVolume(delta) => self.change_volume(f64::from(delta)),
            SetShuffle(enabled) => self.queue.set_shuffle(enabled, &mut rand::rng()),
            ToggleShuffle => self.toggle_shuffle(),
            SetRepeat(mode) => self.queue.set_repeat(mode),
            CycleRepeat => self.cycle_repeat(),
            OpenPlaylists => return AppEffect::OpenPlaylists,
            LoadPlaylist(id) => return AppEffect::LoadPlaylist(id),
            SelectNext => self.select_next(),
            SelectPrevious => self.select_previous(),
            FocusNext => self.toggle_focus(),
            FocusPrevious => self.toggle_focus_back(),
            Seek(seconds) => self.seek_relative(f64::from(seconds)),
            StartFilter => self.start_search(),
            SetFilter(query) => {
                if let Err(error) = self.browser.set_filter(query, false) {
                    self.show_filter_error(error);
                } else {
                    self.clear_filter_error();
                }
            }
            FilterInput(character) => self.push_search(character),
            Backspace => self.pop_search(),
            Accept if self.browser.search_editing() => self.commit_search(),
            Accept => self.activate_or_play(),
            Cancel if self.browser.search_editing() => {
                let result = self.browser.cancel_filter();
                if result.is_ok() {
                    self.clear_filter_error();
                } else if let Err(error) = result {
                    self.show_filter_error(error);
                }
            }
            ClearFilter => self.clear_search(),
            Cancel => {}
            ClearQueue => return AppEffect::ClearQueue,
            ShuffleTracks => return AppEffect::ShuffleTracks,
            SaveQueue => return AppEffect::SaveQueue,
            SaveQueueAs(name) => return AppEffect::SaveQueueAs(name),
            ClearQueueConfirmed => {
                self.queue.clear();
                self.suspended_queue_position = None;
                if self.single.is_some() {
                    return AppEffect::None;
                }
                let result = self.playback.stop();
                self.now_playing.stop();
                self.record(result);
                self.pending_seek = None;
                self.load_generation = self.playback.generation();
                self.playing_path = None;
                self.state = PlaybackState::Stopped;
                self.position = None;
                self.duration = None;
            }
            SetSort(key) => {
                if let Err(error) = self.browser.set_sort(key) {
                    self.show_filter_error(error);
                }
            }
            ToggleSortDirection => self.toggle_sort_direction(),
            AppendQueue => self.append_focused_to_queue(),
            RemoveQueue => self.remove_queue_selected(),
            MoveQueue(delta) => self.move_queue_selected(delta > 0),
            SetPanelVisibility(panel, visibility) => self.set_panel_visibility(panel, visibility),
            Rescan { all } => return AppEffect::Rescan { all },
            Quit => self.should_quit = true,
            OpenSort | OpenPalette | PaletteInput(_) | CompletePalette | ToggleHelp
            | ToggleWarnings => unreachable!("overlay action was handled before dispatch"),
        }
        AppEffect::None
    }

    fn dispatch_overlay_action(&mut self, action: &Action) -> Option<AppEffect> {
        use Action::*;
        match action {
            SelectNext if self.overlay.sort_picker.is_some() => self.move_sort_picker(true),
            SelectPrevious if self.overlay.sort_picker.is_some() => self.move_sort_picker(false),
            SelectNext if self.overlay.show_help => {
                self.overlay.help_scroll = self
                    .overlay
                    .help_scroll
                    .saturating_add(1)
                    .min(self.overlay.help_max)
            }
            SelectPrevious if self.overlay.show_help => {
                self.overlay.help_scroll = self.overlay.help_scroll.saturating_sub(1)
            }
            SelectNext if self.overlay.show_warnings => self.scroll_warnings(true),
            SelectPrevious if self.overlay.show_warnings => self.scroll_warnings(false),
            SelectNext if self.overlay.palette_open => {
                let count =
                    crate::palette::completions(&self.overlay.palette_query, &self.playlist_ids)
                        .len();
                self.overlay.palette_selected =
                    (self.overlay.palette_selected + 1).min(count.saturating_sub(1));
            }
            SelectPrevious if self.overlay.palette_open => {
                self.overlay.palette_selected = self.overlay.palette_selected.saturating_sub(1);
            }
            PaletteInput(character) => {
                self.overlay.palette_query.push(*character);
                self.overlay.palette_error = None;
                self.overlay.palette_selected = 0;
            }
            Backspace if self.overlay.palette_open => {
                self.overlay.palette_error = None;
                self.overlay.palette_selected = 0;
                self.overlay.palette_query.pop();
                if self.overlay.palette_query.is_empty() {
                    self.overlay.palette_query.push(':');
                }
            }
            Accept if self.overlay.palette_open => {
                let query = self.overlay.palette_query.clone();
                return Some(match crate::palette::parse(&query) {
                    Ok(action) => {
                        self.overlay.palette_open = false;
                        self.overlay.palette_error = None;
                        self.dispatch(action)
                    }
                    Err(error) => {
                        self.overlay.palette_error = Some(error);
                        AppEffect::None
                    }
                });
            }
            Accept if self.overlay.sort_picker.is_some() => self.commit_sort_picker(),
            Cancel if self.overlay.palette_open => {
                self.overlay.palette_open = false;
                self.overlay.palette_query.clear();
            }
            Cancel if self.overlay.sort_picker.is_some() => self.close_sort_picker(),
            Cancel if self.overlay.show_help => self.toggle_help(),
            Cancel if self.overlay.show_warnings => self.toggle_warnings(),
            OpenSort => self.open_sort_picker(),
            OpenPalette => {
                self.overlay.palette_open = true;
                self.overlay.palette_query = ":".into();
                self.overlay.palette_error = None;
                self.overlay.palette_selected = 0;
            }
            CompletePalette => {
                if let Some(value) =
                    crate::palette::completions(&self.overlay.palette_query, &self.playlist_ids)
                        .into_iter()
                        .nth(self.overlay.palette_selected)
                {
                    self.overlay.palette_query = value;
                }
            }
            ToggleHelp => self.toggle_help(),
            ToggleWarnings => self.toggle_warnings(),
            _ => return None,
        }
        Some(AppEffect::None)
    }

    pub fn new(root: String, tracks: Vec<Track>, warnings: Vec<String>, playback: B) -> Self {
        Self {
            root,
            help_text: crate::ui::help_text(),
            terminal_width: 120,
            browser: BrowserState::new(tracks),
            focus: Focus::Tracks,
            playing_path: None,
            overlay: OverlayState::default(),
            state: PlaybackState::Stopped,
            position: None,
            duration: None,
            volume: None,
            status: (!warnings.is_empty())
                .then(|| format!("scan completed with {} warning(s)", warnings.len())),
            warnings: warnings.clone(),
            scan_progress: None,
            should_quit: false,
            theme: Theme::default(),
            status_deadline: None,
            queue: Queue::default(),
            single: None,
            suspended_queue_position: None,
            playlist_binding: None,
            playback,
            now_playing: Default::default(),
            scan_warnings: Vec::new(),
            startup_warnings: warnings,
            runtime_warnings: Vec::new(),
            warnings_revision: 0,
            overlay_layout: None,
            filter_error: None,
            temporary_session: false,
            pending_seek: None,
            restore_seek_sent: false,
            load_generation: 0,
            render_revision: 0,
            failed_items: HashSet::new(),
            playlist_ids: Vec::new(),
            playlist_catalog_warnings: Vec::new(),
            playlist_load_notices: Vec::new(),
            visualizer_warning: None,
            show_folders: true,
            show_cava: true,
            show_queue: true,
            visualizer_bars: Vec::new(),
            visualizer_error: None,
        }
    }

    #[cfg(test)]
    pub fn browser(&self) -> &BrowserState {
        &self.browser
    }

    pub fn tracks(&self) -> &[Track] {
        self.browser.tracks()
    }

    pub fn active_directory(&self) -> Option<&crate::browser::DirectoryView> {
        self.browser.active_directory()
    }

    #[cfg(test)]
    pub fn active_directory_index(&self) -> usize {
        self.browser.active_directory_index()
    }

    #[cfg(test)]
    pub fn selected_track_index(&self) -> usize {
        self.browser.selected()
    }

    #[cfg(test)]
    pub fn set_track_cursor(&mut self, index: usize) {
        self.browser.set_track_cursor(index);
    }

    #[cfg(test)]
    pub fn set_directory_cursor(&mut self, index: usize) {
        self.browser.set_directory_cursor(index);
    }

    #[cfg(test)]
    pub fn selected_track_path(&self) -> Option<&PathBuf> {
        self.browser.selected_track_path()
    }

    #[cfg(test)]
    pub fn visible_tracks(&self) -> impl Iterator<Item = &Track> {
        self.browser.visible_tracks()
    }

    #[cfg(test)]
    pub fn visible_track_count(&self) -> usize {
        self.browser.visible_track_count()
    }

    #[cfg(test)]
    pub fn active_total_count(&self) -> usize {
        self.browser.active_total_count()
    }

    #[cfg(test)]
    pub fn search_query(&self) -> &str {
        self.browser.search_query()
    }

    pub fn search_editing(&self) -> bool {
        self.browser.search_editing()
    }

    pub fn sort_key(&self) -> SortKey {
        self.browser.sort_key()
    }

    pub fn sort_direction(&self) -> SortDirection {
        self.browser.sort_direction()
    }

    pub fn select_next(&mut self) {
        match self.focus {
            Focus::Folders => self.browser.select_next_directory(),
            Focus::Tracks => self.browser.select_next_track(),
            Focus::Queue => self.queue.select_next(),
        }
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
    }

    pub fn apply_panel_visibility(&mut self, folders: bool, cava: bool, queue: bool) {
        self.show_folders = folders;
        self.show_cava = cava;
        self.show_queue = queue;
        self.ensure_visible_focus();
    }

    pub fn panel_visibility(&self) -> (bool, bool, bool) {
        (self.show_folders, self.show_cava, self.show_queue)
    }

    pub fn set_visualizer(&mut self, bars: Vec<u16>, message: Option<String>, warning: bool) {
        self.visualizer_bars = bars;
        let next_warning = warning
            .then_some(message.as_ref())
            .flatten()
            .map(|error| format!("visualizer unavailable: {error}"));
        if self.visualizer_error != message || self.visualizer_warning != next_warning {
            self.visualizer_error = message;
            self.visualizer_warning = next_warning;
            self.rebuild_warnings();
        }
    }

    pub fn visualizer_source(&self) -> VisualizerSource {
        self.playback.visualizer_source()
    }

    pub(crate) fn visible_queue_tracks(&self) -> Result<Vec<Track>, String> {
        if !self.browser.filter_is_valid() {
            return Err("Correct or clear the filter first".into());
        }
        let tracks = self
            .browser
            .visible_indices()
            .iter()
            .map(|i| self.browser.tracks()[*i].clone())
            .collect::<Vec<_>>();
        if tracks.is_empty() {
            return Err("No visible Tracks; clear the filter or open another folder".into());
        }
        Ok(tracks)
    }
    pub(crate) fn start_shuffled_tracks(&mut self, tracks: Vec<Track>) {
        self.single = None;
        self.suspended_queue_position = None;
        self.playlist_binding = None;
        self.queue.replace_idle(tracks, &mut rand::rng());
        self.queue.set_shuffle(true, &mut rand::rng());
        self.state = PlaybackState::Playing;
        self.failed_items.clear();
        self.next();
    }

    pub fn set_playlists(&mut self, ids: Vec<String>, warnings: Vec<String>) {
        self.playlist_ids = ids;
        self.playlist_catalog_warnings = warnings;
        self.rebuild_warnings();
    }

    pub fn palette_is_open(&self) -> bool {
        self.overlay.palette_open
    }

    pub fn sort_picker_is_open(&self) -> bool {
        self.overlay.sort_picker.is_some()
    }

    pub fn modal_is_open(&self) -> bool {
        self.overlay.show_help || self.overlay.show_warnings
    }

    pub fn replace_queue_from_playlist(
        &mut self,
        name: &str,
        tracks: Vec<Track>,
        notices: Vec<String>,
    ) {
        let count = tracks.len();
        self.single = None;
        self.suspended_queue_position = None;
        self.queue.replace_idle(tracks, &mut rand::rng());
        let result = self.playback.stop();
        self.now_playing.stop();
        self.finish_queue_view();
        self.record(result);
        self.playlist_load_notices = notices;
        self.rebuild_warnings();
        self.status = Some(format!("Playlist {name} loaded · {count} track(s)"));
        self.status_deadline = Some(Instant::now() + Duration::from_secs(3));
    }

    pub fn show_playlist_error(&mut self, error: impl Into<String>) {
        self.status = Some(format!("Playlist: {}", error.into()));
        self.status_deadline = None;
    }

    fn rebuild_warnings(&mut self) {
        self.warnings_revision = self.warnings_revision.wrapping_add(1);
        self.warnings.clone_from(&self.startup_warnings);
        self.warnings.extend(self.scan_warnings.iter().cloned());
        self.warnings.extend(self.runtime_warnings.iter().cloned());
        self.warnings
            .extend(self.playlist_catalog_warnings.iter().cloned());
        self.warnings
            .extend(self.playlist_load_notices.iter().cloned());
        self.warnings
            .extend(self.visualizer_warning.iter().cloned());
        self.overlay.warning_scroll = self.overlay.warning_scroll.min(self.overlay.warning_max);
    }

    pub fn select_previous(&mut self) {
        match self.focus {
            Focus::Folders => {
                self.browser.select_previous_directory();
            }
            Focus::Tracks => self.browser.select_previous_track(),
            Focus::Queue => self.queue.select_previous(),
        }
    }

    pub fn toggle_focus(&mut self) {
        self.focus = self.next_visible_focus(true);
    }

    pub fn toggle_focus_back(&mut self) {
        self.focus = self.next_visible_focus(false);
    }

    fn set_panel_visibility(&mut self, panel: Panel, visibility: Visibility) {
        let target = match panel {
            Panel::Folders => &mut self.show_folders,
            Panel::Cava => &mut self.show_cava,
            Panel::Queue => &mut self.show_queue,
        };
        *target = match visibility {
            Visibility::On => true,
            Visibility::Off => false,
            Visibility::Toggle => !*target,
        };
        self.ensure_visible_focus();
    }

    fn ensure_visible_focus(&mut self) {
        if (self.focus == Focus::Folders && !self.show_folders)
            || (self.focus == Focus::Queue && !self.show_queue)
        {
            self.focus = Focus::Tracks;
        }
    }

    fn next_visible_focus(&self, forward: bool) -> Focus {
        let candidates = if forward {
            [Focus::Folders, Focus::Tracks, Focus::Queue]
        } else {
            [Focus::Queue, Focus::Tracks, Focus::Folders]
        };
        let current = candidates
            .iter()
            .position(|candidate| *candidate == self.focus)
            .unwrap_or(0);
        (1..=candidates.len())
            .map(|offset| candidates[(current + offset) % candidates.len()])
            .find(|candidate| match candidate {
                Focus::Folders => self.show_folders,
                Focus::Tracks => true,
                Focus::Queue => self.show_queue,
            })
            .unwrap_or(Focus::Tracks)
    }

    pub(crate) fn resize_overlays(&mut self, size: ratatui::layout::Rect) {
        if !self.overlay.show_help && !self.overlay.show_warnings {
            return;
        }
        let key = (size, self.warnings_revision);
        if self.overlay_layout == Some(key) {
            return;
        }
        self.overlay_layout = Some(key);
        self.overlay.warning_max = crate::ui::overlay_max(size, 80, &self.warnings.join("\n"));
        self.overlay.help_max = crate::ui::overlay_max(size, 72, &self.help_text);
        self.overlay.warning_scroll = self.overlay.warning_scroll.min(self.overlay.warning_max);
        self.overlay.help_scroll = self.overlay.help_scroll.min(self.overlay.help_max);
    }

    pub fn toggle_help(&mut self) {
        self.overlay.help_scroll = 0;
        self.overlay.show_help = !self.overlay.show_help;
        self.overlay.show_warnings = false;
    }

    pub fn toggle_warnings(&mut self) {
        self.overlay.show_warnings = !self.overlay.show_warnings;
        self.overlay.show_help = false;
        if self.overlay.show_warnings {
            self.overlay.warning_scroll = 0;
        }
    }

    pub fn scroll_warnings(&mut self, down: bool) {
        let maximum = self.overlay.warning_max;
        self.overlay.warning_scroll = if down {
            self.overlay.warning_scroll.saturating_add(1).min(maximum)
        } else {
            self.overlay.warning_scroll.saturating_sub(1)
        };
    }

    pub fn begin_scan(&mut self) {
        self.scan_progress = Some(0);
    }

    pub fn update_scan_progress(&mut self, found: usize) {
        self.scan_progress = Some(found);
    }

    pub fn tick(&mut self) {
        self.tick_at(Instant::now());
    }

    fn tick_at(&mut self, now: Instant) {
        if self.status_deadline.is_some_and(|deadline| now >= deadline) {
            self.status = None;
            self.status_deadline = None;
        }
    }

    pub fn start_search(&mut self) {
        self.focus = Focus::Tracks;
        self.browser.start_filter();
    }

    pub fn push_search(&mut self, character: char) {
        if let Err(error) = self.browser.push_filter(character) {
            self.show_filter_error(error);
        } else {
            self.clear_filter_error();
        }
    }

    pub fn pop_search(&mut self) {
        if let Err(error) = self.browser.pop_filter() {
            self.show_filter_error(error);
        } else {
            self.clear_filter_error();
        }
    }

    pub fn commit_search(&mut self) {
        self.browser.commit_filter();
    }

    pub fn clear_search(&mut self) {
        if let Err(error) = self.browser.clear_filter() {
            self.show_filter_error(error);
        } else {
            self.clear_filter_error();
        }
    }

    #[cfg(test)]
    pub fn cycle_sort(&mut self) {
        let key = self.browser.sort_key().next();
        if let Err(error) = self.browser.set_sort(key) {
            self.show_filter_error(error);
        }
    }

    pub fn open_sort_picker(&mut self) {
        self.overlay.sort_picker = Some(self.browser.sort_key());
    }

    pub fn move_sort_picker(&mut self, down: bool) {
        if let Some(candidate) = self.overlay.sort_picker {
            self.overlay.sort_picker = Some(if down {
                candidate.next()
            } else {
                candidate.previous()
            });
        }
    }

    pub fn commit_sort_picker(&mut self) {
        if let Some(candidate) = self.overlay.sort_picker.take()
            && let Err(error) = self.browser.set_sort(candidate)
        {
            self.show_filter_error(error);
        }
    }

    pub fn close_sort_picker(&mut self) {
        self.overlay.sort_picker = None;
    }

    pub fn toggle_sort_direction(&mut self) {
        if let Err(error) = self.browser.toggle_sort_direction() {
            self.show_filter_error(error);
        }
    }

    pub fn apply_full_scan(&mut self, mut scan: ScanResult) -> RefreshSummary {
        self.scan_progress = None;
        self.root = scan.root.display().to_string();
        if scan.partial {
            let present: HashSet<_> = scan
                .tracks
                .iter()
                .map(|t| t.absolute_path.clone())
                .collect();
            scan.tracks.extend(
                self.tracks()
                    .iter()
                    .filter(|t| !present.contains(&t.absolute_path))
                    .cloned(),
            );
        }
        self.scan_warnings = scan.warnings.clone();
        self.rebuild_warnings();
        self.overlay.warning_scroll = 0;
        let old_paths: HashSet<_> = self
            .tracks()
            .iter()
            .map(|track| track.absolute_path.clone())
            .collect();
        let new_paths: HashSet<_> = scan
            .tracks
            .iter()
            .map(|track| track.absolute_path.clone())
            .collect();
        let summary = RefreshSummary {
            added: new_paths.difference(&old_paths).count(),
            removed: old_paths.difference(&new_paths).count(),
            warnings: scan.warnings.len(),
        };
        match self.browser.replace_catalog(scan.tracks) {
            Ok(()) => self.show_refresh_status(&summary),
            Err(error) => self.show_filter_error(error),
        }
        summary
    }

    pub fn apply_branch_scan(&mut self, directory: &Path, mut scan: ScanResult) -> RefreshSummary {
        self.scan_progress = None;
        if scan.partial {
            let present: HashSet<_> = scan
                .tracks
                .iter()
                .map(|t| t.absolute_path.clone())
                .collect();
            scan.tracks.extend(
                self.tracks()
                    .iter()
                    .filter(|t| {
                        track_in_branch(t, directory) && !present.contains(&t.absolute_path)
                    })
                    .cloned(),
            );
        }
        self.scan_warnings = scan.warnings.clone();
        self.rebuild_warnings();
        self.overlay.warning_scroll = 0;
        let old_branch_paths: HashSet<_> = self
            .tracks()
            .iter()
            .filter(|track| track_in_branch(track, directory))
            .map(|track| track.absolute_path.clone())
            .collect();
        let new_branch_paths: HashSet<_> = scan
            .tracks
            .iter()
            .map(|track| track.absolute_path.clone())
            .collect();
        let summary = RefreshSummary {
            added: new_branch_paths.difference(&old_branch_paths).count(),
            removed: old_branch_paths.difference(&new_branch_paths).count(),
            warnings: scan.warnings.len(),
        };

        let mut tracks: Vec<_> = self
            .tracks()
            .iter()
            .filter(|track| !track_in_branch(track, directory))
            .cloned()
            .collect();
        tracks.extend(scan.tracks);
        tracks.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
        match self.browser.replace_catalog(tracks) {
            Ok(()) => self.show_refresh_status(&summary),
            Err(error) => self.show_filter_error(error),
        }
        summary
    }

    pub fn show_refresh_error(&mut self, error: impl Into<String>) {
        self.scan_progress = None;
        self.status = Some(format!("Refresh failed · {}", error.into()));
        self.status_deadline = Some(Instant::now() + Duration::from_secs(3));
    }

    pub fn show_persistence_error(&mut self, error: impl Into<String>) {
        let message = format!("Persistence failed · {}", error.into());
        self.add_warning(message.clone());
        self.status = Some(message);
        self.status_deadline = None;
    }

    fn clear_filter_error(&mut self) {
        if self.filter_error.is_some() && self.status == self.filter_error {
            self.status = None;
            self.status_deadline = None;
        }
        self.filter_error = None;
    }

    fn show_filter_error(&mut self, error: String) {
        self.status = Some(format!("Invalid filter: {error}"));
        self.filter_error = self.status.clone();
        self.status_deadline = None;
    }

    fn show_refresh_status(&mut self, summary: &RefreshSummary) {
        let warnings = if summary.warnings == 0 {
            String::new()
        } else {
            format!(" · {} warnings", summary.warnings)
        };
        self.status = Some(format!(
            "Catalog refreshed · +{} -{}{}",
            summary.added, summary.removed, warnings
        ));
        self.status_deadline = Some(Instant::now() + Duration::from_secs(3));
    }
}

fn track_in_branch(track: &Track, directory: &Path) -> bool {
    track.relative_path.starts_with(directory)
}

#[cfg(test)]
mod tests;
