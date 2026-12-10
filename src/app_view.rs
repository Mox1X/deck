use std::path::Path;

use crate::app::{Focus, PlaybackState};
use crate::browser::{BrowserState, DirectoryView, SortDirection, SortKey};
use crate::library::Track;
use crate::queue::{Queue, QueueItem, QueueItemId, RepeatMode};
use crate::theme::Theme;

/// Read-only projection of application state consumed by the terminal UI.
///
/// Keeping this type independent of the playback backend prevents rendering from
/// acquiring command or mutation capabilities merely to inspect application state.
pub struct AppView<'a> {
    browser: &'a BrowserState,
    queue: &'a Queue,
    pub help_text: &'a str,
    pub hint: String,
    pub location_hint: String,
    pub empty_queue_hint: String,
    pub help_keys: String,
    pub clear_hint: String,
    pub palette_error: Option<&'a str>,
    pub palette_selected: usize,
    pub root: &'a str,
    pub focus: Focus,
    pub playing_path: Option<&'a Path>,
    pub palette_open: bool,
    pub palette_query: &'a str,
    pub playback_state: PlaybackState,
    pub position: Option<f64>,
    pub duration: Option<f64>,
    pub status: Option<&'a str>,
    pub temporary_session: bool,
    pub warnings: &'a [String],
    pub show_help: bool,
    pub show_warnings: bool,
    pub warning_scroll: u16,
    pub help_scroll: u16,
    pub sort_picker: Option<SortKey>,
    pub scan_progress: Option<usize>,
    pub theme: &'a Theme,
    pub single_playback: bool,
    pub queue_name: Option<&'a str>,
    pub playlist_dirty: bool,
    pub playlist_ids: &'a [String],
    pub show_folders: bool,
    pub show_cava: bool,
    pub show_queue: bool,
    pub visualizer_bars: &'a [u16],
    pub visualizer_error: Option<&'a str>,
    pub visualizer_message_is_warning: bool,
}

impl<'a> AppView<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        browser: &'a BrowserState,
        queue: &'a Queue,
        root: &'a str,
        focus: Focus,
        playing_path: Option<&'a Path>,
        palette_open: bool,
        palette_query: &'a str,
        playback_state: PlaybackState,
        position: Option<f64>,
        duration: Option<f64>,
        status: Option<&'a str>,
        warnings: &'a [String],
        show_help: bool,
        show_warnings: bool,
        warning_scroll: u16,
        sort_picker: Option<SortKey>,
        scan_progress: Option<usize>,
        theme: &'a Theme,
        playlist_ids: &'a [String],
        show_folders: bool,
        show_cava: bool,
        show_queue: bool,
        visualizer_bars: &'a [u16],
        visualizer_error: Option<&'a str>,
        visualizer_message_is_warning: bool,
    ) -> Self {
        Self {
            browser,
            queue,
            help_text: "",
            hint: String::new(),
            location_hint: String::new(),
            empty_queue_hint: "Add tracks with a in Tracks".into(),
            help_keys: String::new(),
            clear_hint: String::new(),
            palette_error: None,
            palette_selected: 0,
            root,
            focus,
            playing_path,
            palette_open,
            palette_query,
            playback_state,
            position,
            duration,
            status,
            temporary_session: false,
            warnings,
            show_help,
            show_warnings,
            warning_scroll,
            help_scroll: 0,
            sort_picker,
            scan_progress,
            theme,
            single_playback: false,
            queue_name: None,
            playlist_dirty: false,
            playlist_ids,
            show_folders,
            show_cava,
            show_queue,
            visualizer_bars,
            visualizer_error,
            visualizer_message_is_warning,
        }
    }

    pub fn directories(&self) -> &[DirectoryView] {
        self.browser.directories()
    }
    pub fn active_directory(&self) -> Option<&DirectoryView> {
        self.browser.active_directory()
    }
    pub fn active_directory_index(&self) -> usize {
        self.browser.active_directory_index()
    }
    pub fn directory_selected(&self) -> usize {
        self.browser.directory_selected()
    }
    pub fn selected_track_index(&self) -> usize {
        self.browser.selected()
    }
    pub fn visible_tracks(&self) -> impl Iterator<Item = &Track> {
        self.browser.visible_tracks()
    }
    pub fn visible_track_count(&self) -> usize {
        self.browser.visible_track_count()
    }
    pub fn active_total_count(&self) -> usize {
        self.browser.active_total_count()
    }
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
    pub fn queue_items(&self) -> &[QueueItem] {
        self.queue.items()
    }
    pub fn queue_selected(&self) -> usize {
        self.queue.selected()
    }
    pub fn queue_current_id(&self) -> Option<QueueItemId> {
        if self.single_playback {
            None
        } else {
            self.queue.current_id()
        }
    }
    pub fn queue_position(&self) -> Option<(usize, usize)> {
        if self.single_playback {
            None
        } else {
            self.queue.position()
        }
    }
    pub fn repeat_mode(&self) -> RepeatMode {
        self.queue.repeat_mode()
    }
    pub fn shuffle_enabled(&self) -> bool {
        self.queue.shuffle_enabled()
    }

    pub fn playing_track(&self) -> Option<&Track> {
        let path = self.playing_path?;
        self.browser
            .tracks()
            .iter()
            .find(|track| track.absolute_path == path)
            .or_else(|| {
                self.queue
                    .current_item()
                    .map(|item| &item.track)
                    .filter(|track| track.absolute_path == path)
            })
    }
}
