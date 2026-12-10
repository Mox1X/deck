use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};

use super::*;
use crate::action::{Panel, Visibility};

#[derive(Default)]
struct MockPlayback {
    loads: Vec<PathBuf>,
    events: VecDeque<PlaybackEvent>,
    fail: Vec<PathBuf>,
    seeks: Vec<f64>,
    absolute_seeks: Vec<f64>,
    fail_absolute_seek: bool,
    pauses: Vec<bool>,
    volumes: Vec<f64>,
    stops: usize,
    shutdowns: usize,
}

impl PlaybackBackend for MockPlayback {
    fn load(&mut self, path: &Path) -> Result<(), String> {
        self.loads.push(path.to_path_buf());
        if self.fail.contains(&path.to_path_buf()) {
            Err(format!("cannot play {}", path.display()))
        } else {
            Ok(())
        }
    }
    fn toggle_pause(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn set_paused(&mut self, paused: bool) -> Result<(), String> {
        self.pauses.push(paused);
        Ok(())
    }
    fn seek_relative(&mut self, seconds: f64) -> Result<(), String> {
        self.seeks.push(seconds);
        Ok(())
    }
    fn seek_absolute(&mut self, seconds: f64) -> Result<(), String> {
        self.absolute_seeks.push(seconds);
        if self.fail_absolute_seek {
            Err("absolute seek failed".into())
        } else {
            Ok(())
        }
    }
    fn change_volume(&mut self, _delta: f64) -> Result<(), String> {
        Ok(())
    }
    fn set_volume(&mut self, volume: f64) -> Result<(), String> {
        self.volumes.push(volume);
        Ok(())
    }
    fn stop(&mut self) -> Result<(), String> {
        self.stops += 1;
        Ok(())
    }
    fn poll_events(&mut self) -> Vec<PlaybackEvent> {
        self.events.drain(..).collect()
    }
    fn shutdown(&mut self) {
        assert!(self.stops > 0);
        self.shutdowns += 1;
    }
}

fn track(name: &str) -> Track {
    Track {
        absolute_path: PathBuf::from(format!("/music/{name}.flac")),
        relative_path: PathBuf::from(format!("{name}.flac")),
        artist: None,
        title: name.to_owned(),
        album: None,
        album_artist: None,
        compilation: false,
        disc_number: None,
        track_number: None,
        duration: None,
    }
}

fn app_with(tracks: Vec<Track>, backend: MockPlayback) -> App<MockPlayback> {
    App::new("/music".into(), tracks, vec![], backend)
}

// Queue-navigation tests arrange their complete queue explicitly; Tracks Enter
// now appends one track rather than populating the queue from the browser.
fn play_test_queue<B: PlaybackBackend>(app: &mut App<B>) {
    let selected = app.browser.selected();
    let tracks = app
        .browser
        .visible_indices()
        .iter()
        .map(|i| app.browser.tracks()[*i].clone())
        .collect();
    app.queue.replace_idle(tracks, &mut rand::rng());
    for _ in 0..selected {
        app.queue.select_next();
    }
    app.play_queue_selected();
}

#[test]
fn hidden_side_panels_are_skipped_by_focus_navigation() {
    let mut app = app_with(Vec::new(), MockPlayback::default());
    app.focus = Focus::Folders;
    app.dispatch(Action::SetPanelVisibility(Panel::Folders, Visibility::Off));
    assert_eq!(app.focus, Focus::Tracks);

    app.dispatch(Action::SetPanelVisibility(Panel::Queue, Visibility::Off));
    app.toggle_focus();
    assert_eq!(app.focus, Focus::Tracks);

    app.dispatch(Action::SetPanelVisibility(Panel::Folders, Visibility::On));
    app.toggle_focus();
    assert_eq!(app.focus, Focus::Folders);
    app.toggle_focus_back();
    assert_eq!(app.focus, Focus::Tracks);
}

fn filesystem_track(root: &Path, relative: &str) -> Track {
    Track {
        absolute_path: root.join(relative),
        relative_path: relative.into(),
        artist: None,
        title: relative.into(),
        album: None,
        album_artist: None,
        compilation: false,
        disc_number: None,
        track_number: None,
        duration: None,
    }
}

#[test]
fn tracks_enter_never_mutates_queue_and_prefers_current_duplicate() {
    let mut app = app_with(
        vec![track("a"), track("b"), track("c")],
        MockPlayback::default(),
    );
    app.play_selected();
    assert!(app.queue.items().is_empty());
    assert!(app.single.is_some());
    app.dispatch(Action::AppendQueue);
    app.set_track_cursor(1);
    app.dispatch(Action::AppendQueue);
    app.set_track_cursor(0);
    app.dispatch(Action::AppendQueue);
    app.focus = Focus::Queue;
    app.queue.select_next();
    app.queue.select_next();
    app.play_queue_selected();
    let id = app.queue.current_id();
    let history = app.queue.history().to_vec();
    app.focus = Focus::Tracks;
    app.play_selected();
    assert_eq!(app.queue.current_id(), id);
    assert_eq!(app.queue.items().len(), 3);
    assert!(app.single.is_none());
    app.set_track_cursor(2);
    app.play_selected();
    assert_eq!(app.queue.current_id(), id);
    assert_eq!(app.queue.items().len(), 3);
    assert_eq!(app.queue.history(), history);
    assert!(app.single.is_some());
    app.dispatch(Action::ClearQueueConfirmed);
    assert!(app.queue.items().is_empty());
    assert_eq!(app.state, PlaybackState::Playing);
}

#[test]
fn tracks_enter_with_empty_filtered_view_does_not_change_queue() {
    let mut app = app_with(vec![track("a"), track("b")], MockPlayback::default());
    app.play_selected();
    app.dispatch(Action::SetFilter("nonexistent".into()));
    app.dispatch(Action::ActivateFocused);
    assert!(app.queue.items().is_empty());
    assert_eq!(app.playback.loads.len(), 1);
}

#[test]
fn eof_advances_and_stops_at_end() {
    let mut backend = MockPlayback::default();
    backend.events.push_back(PlaybackEvent::EndOfFile);
    let mut app = app_with(vec![track("a"), track("b")], backend);
    play_test_queue(&mut app);
    app.poll_playback();
    assert_eq!(app.playing_path, Some(PathBuf::from("/music/b.flac")));

    app.playback.events.push_back(PlaybackEvent::EndOfFile);
    app.poll_playback();
    assert_eq!(app.state, PlaybackState::Stopped);

    app.previous();
    assert_eq!(app.playing_path, Some(PathBuf::from("/music/b.flac")));
}

#[test]
fn asynchronous_decode_error_skips_track_and_remains_visible() {
    let mut backend = MockPlayback::default();
    backend
        .events
        .push_back(PlaybackEvent::Error("broken audio".into()));
    let mut app = app_with(vec![track("a"), track("b")], backend);
    play_test_queue(&mut app);
    app.poll_playback();

    assert_eq!(app.playing_path, Some(PathBuf::from("/music/b.flac")));
    assert_eq!(app.status.as_deref(), Some("broken audio"));
}

#[test]
fn previous_restarts_current_track_after_three_seconds() {
    let mut app = app_with(vec![track("a"), track("b")], MockPlayback::default());
    app.set_track_cursor(1);
    app.play_selected();
    app.position = Some(12.5);
    app.previous();

    assert_eq!(app.playing_path, Some(PathBuf::from("/music/b.flac")));
    assert_eq!(app.playback.seeks, [-12.5]);
}

#[test]
fn observed_volume_shows_a_short_notification() {
    let mut backend = MockPlayback::default();
    backend.events.push_back(PlaybackEvent::VolumeChanged(64.6));
    let mut app = app_with(vec![track("a")], backend);
    let now = Instant::now();
    app.poll_playback();

    assert_eq!(app.volume, Some(64.6));
    assert_eq!(app.status.as_deref(), Some("Volume 65%"));
    app.tick_at(now + Duration::from_secs(3));
    assert_eq!(app.status, None);
}

#[test]
fn scan_progress_does_not_replace_playback_notifications() {
    let mut app = app_with(vec![track("a")], MockPlayback::default());
    app.status = Some("playback warning".into());
    app.begin_scan();
    app.update_scan_progress(42);

    assert_eq!(app.scan_progress, Some(42));
    assert_eq!(app.status.as_deref(), Some("playback warning"));
}

#[test]
fn warning_scroll_is_bounded_by_rendered_viewport() {
    let mut app = App::new(
        "/music".into(),
        vec![],
        vec!["one".into(), "two".into()],
        MockPlayback::default(),
    );
    for _ in 0..10 {
        app.scroll_warnings(true);
    }
    assert_eq!(app.overlay.warning_scroll, 0);
    app.scroll_warnings(false);
    app.scroll_warnings(false);
    assert_eq!(app.overlay.warning_scroll, 0);
}

#[test]
fn failed_tracks_are_skipped_without_wrapping() {
    let backend = MockPlayback {
        fail: vec![
            PathBuf::from("/music/a.flac"),
            PathBuf::from("/music/b.flac"),
        ],
        ..MockPlayback::default()
    };
    let mut app = app_with(vec![track("a"), track("b")], backend);
    play_test_queue(&mut app);
    assert_eq!(app.state, PlaybackState::Stopped);
    assert_eq!(app.playback.loads.len(), 2);
}

#[test]
fn repeat_queue_does_not_loop_forever_when_every_track_fails() {
    let backend = MockPlayback {
        fail: vec![
            PathBuf::from("/music/a.flac"),
            PathBuf::from("/music/b.flac"),
        ],
        ..MockPlayback::default()
    };
    let mut app = app_with(vec![track("a"), track("b")], backend);
    app.cycle_repeat();
    app.cycle_repeat();
    play_test_queue(&mut app);

    assert_eq!(app.state, PlaybackState::Stopped);
    assert_eq!(app.playback.loads.len(), 2);
    assert_eq!(app.playback.stops, 1);
}

#[test]
fn selecting_a_folder_filters_tracks_and_resets_selection() {
    let tracks = vec![
        Track {
            absolute_path: "/music/A/a.flac".into(),
            relative_path: "A/a.flac".into(),
            artist: None,
            title: "a".into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: None,
        },
        Track {
            absolute_path: "/music/B/b.flac".into(),
            relative_path: "B/b.flac".into(),
            artist: None,
            title: "b".into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: None,
        },
    ];
    let mut app = app_with(tracks, MockPlayback::default());
    app.set_track_cursor(1);
    app.focus = Focus::Folders;
    app.set_directory_cursor(1);
    app.activate_or_play();

    assert_eq!(app.active_directory_index(), 1);
    assert_eq!(app.selected_track_index(), 0);
    assert_eq!(
        app.visible_tracks()
            .map(|track| track.title.as_str())
            .collect::<Vec<_>>(),
        ["a"]
    );
}

#[test]
fn changing_folder_does_not_replace_playing_queue() {
    let tracks = vec![
        Track {
            absolute_path: "/music/A/a.flac".into(),
            relative_path: "A/a.flac".into(),
            artist: None,
            title: "a".into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: None,
        },
        Track {
            absolute_path: "/music/B/b.flac".into(),
            relative_path: "B/b.flac".into(),
            artist: None,
            title: "b".into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: None,
        },
    ];
    let mut app = app_with(tracks, MockPlayback::default());
    play_test_queue(&mut app);
    app.focus = Focus::Folders;
    app.set_directory_cursor(2);
    app.activate_or_play();
    app.next();

    assert_eq!(app.playing_path, Some(PathBuf::from("/music/B/b.flac")));
}

#[test]
fn search_filters_live_and_preserves_the_selected_path() {
    let mut first = track("first");
    first.artist = Some("Machine Girl".into());
    let mut second = track("second");
    second.album = Some("Machine Dreams".into());
    let mut app = app_with(vec![first, second, track("other")], MockPlayback::default());
    app.set_track_cursor(1);

    app.start_search();
    for character in "machine".chars() {
        app.push_search(character);
    }

    assert_eq!(app.visible_track_count(), 2);
    assert_eq!(app.active_total_count(), 3);
    assert_eq!(
        app.selected_track_path(),
        Some(&PathBuf::from("/music/second.flac"))
    );
    app.clear_search();
    assert_eq!(app.visible_track_count(), 3);
}

#[test]
fn search_includes_the_filesystem_path() {
    let mut nested = track("song");
    nested.relative_path = PathBuf::from("Games/Arcade/song.flac");
    let mut app = app_with(vec![nested, track("other")], MockPlayback::default());

    app.start_search();
    for character in "arcade".chars() {
        app.push_search(character);
    }

    assert_eq!(app.visible_track_count(), 1);
    assert_eq!(app.visible_tracks().next().unwrap().title, "song");
}

#[test]
fn sorting_keeps_missing_metadata_last_and_preserves_selection() {
    let missing = track("a");
    let mut zed = track("b");
    zed.artist = Some("Zed".into());
    let mut alpha = track("c");
    alpha.artist = Some("Alpha".into());
    let mut app = app_with(vec![missing.clone(), zed, alpha], MockPlayback::default());
    app.set_track_cursor(0);
    app.cycle_sort();
    app.toggle_sort_direction();

    assert_eq!(
        app.visible_tracks()
            .map(|track| track.artist.as_deref())
            .collect::<Vec<_>>(),
        [Some("Zed"), Some("Alpha"), None]
    );
    assert_eq!(app.selected_track_path(), Some(&missing.absolute_path));
}

#[test]
fn refreshing_catalog_preserves_queue_and_reports_path_diff() {
    let mut app = app_with(
        vec![track("a"), track("b"), track("c")],
        MockPlayback::default(),
    );
    play_test_queue(&mut app);
    let replacement = vec![track("a"), track("c"), track("d")];
    let summary = app.apply_full_scan(ScanResult {
        partial: false,
        root: "/music".into(),
        tracks: replacement,
        warnings: vec![],
    });

    assert_eq!(
        summary,
        RefreshSummary {
            added: 1,
            removed: 1,
            warnings: 0
        }
    );
    assert_eq!(app.status.as_deref(), Some("Catalog refreshed · +1 -1"));
    app.next();
    assert_eq!(app.playing_path, Some(PathBuf::from("/music/b.flac")));
}

#[test]
fn catalog_refresh_during_invalid_live_filter_keeps_view_consistent() {
    let mut foo = track("old-foo");
    foo.artist = Some("Foo".into());
    let mut bar = track("old-bar");
    bar.artist = Some("Bar".into());
    let mut app = app_with(vec![foo, bar], MockPlayback::default());
    app.dispatch(Action::SetFilter("artist:foo".into()));
    app.start_search();
    app.push_search('"');

    let mut new_bar = track("new-bar");
    new_bar.artist = Some("Bar".into());
    let mut new_foo = track("new-foo");
    new_foo.artist = Some("Foo".into());
    app.apply_full_scan(ScanResult {
        partial: false,
        root: "/music".into(),
        tracks: vec![new_bar, new_foo],
        warnings: Vec::new(),
    });

    assert_eq!(app.search_query(), "artist:foo\"");
    assert_eq!(
        app.status.as_deref(),
        Some("Invalid filter: unclosed quote in filter")
    );
    assert_eq!(
        app.visible_tracks()
            .map(|track| track.relative_path.as_path())
            .collect::<Vec<_>>(),
        [Path::new("new-foo.flac")]
    );
    assert!(
        app.browser()
            .visible_indices()
            .iter()
            .all(|index| *index < app.tracks().len())
    );
}

#[test]
fn branch_refresh_during_invalid_filter_preserves_folder_and_selection() {
    let mut old = track("A/old-foo");
    old.artist = Some("Foo".into());
    let mut kept = track("B/kept-foo");
    kept.artist = Some("Foo".into());
    let mut app = app_with(vec![old, kept], MockPlayback::default());
    app.set_directory_cursor(1);
    app.activate_selected_directory();
    app.dispatch(Action::SetFilter("artist:foo".into()));
    app.start_search();
    app.push_search('"');

    let mut replacement = track("A/new-foo");
    replacement.artist = Some("Foo".into());
    app.apply_branch_scan(
        Path::new("A"),
        ScanResult {
            partial: false,
            root: "/music".into(),
            tracks: vec![replacement],
            warnings: Vec::new(),
        },
    );

    assert!(matches!(
        app.active_directory().map(|directory| directory.id()),
        Some(DirectoryId::Relative(path)) if path == Path::new("A")
    ));
    assert_eq!(app.selected_track_index(), 0);
    assert_eq!(
        app.visible_tracks()
            .map(|track| track.relative_path.as_path())
            .collect::<Vec<_>>(),
        [Path::new("A/new-foo.flac")]
    );
    assert_eq!(
        app.status.as_deref(),
        Some("Invalid filter: unclosed quote in filter")
    );
}

#[test]
fn nested_branch_refresh_only_replaces_that_directory() {
    let mut app = app_with(
        vec![track("A/nested/old"), track("A/other/kept")],
        MockPlayback::default(),
    );
    let summary = app.apply_branch_scan(
        Path::new("A/nested"),
        ScanResult {
            partial: false,
            root: "/music".into(),
            tracks: vec![track("A/nested/new")],
            warnings: vec![],
        },
    );
    assert_eq!(summary.added, 1);
    assert_eq!(summary.removed, 1);
    assert_eq!(
        app.tracks()
            .iter()
            .map(|track| track.relative_path.as_path())
            .collect::<Vec<_>>(),
        [
            Path::new("A/nested/new.flac"),
            Path::new("A/other/kept.flac")
        ]
    );
}

#[test]
fn restore_follows_a_renamed_current_track_and_pauses_at_position() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(directory.path().join("a.flac"), b"a").unwrap();
    fs::write(directory.path().join("b.flac"), b"b").unwrap();
    let tracks = vec![
        filesystem_track(directory.path(), "a.flac"),
        filesystem_track(directory.path(), "b.flac"),
    ];
    let mut old = app_with(tracks, MockPlayback::default());
    old.set_track_cursor(1);
    old.play_selected();
    old.position = Some(23.5);
    let state = old.session_snapshot(directory.path());

    fs::rename(
        directory.path().join("b.flac"),
        directory.path().join("renamed.flac"),
    )
    .unwrap();
    let tracks = vec![
        filesystem_track(directory.path(), "a.flac"),
        filesystem_track(directory.path(), "renamed.flac"),
    ];
    let mut restored = app_with(tracks, MockPlayback::default());
    assert_eq!(restored.restore_session(directory.path(), &state), 0);

    assert_eq!(
        restored.playing_path,
        Some(directory.path().join("renamed.flac"))
    );
    assert_eq!(restored.state, PlaybackState::Paused);
    assert_eq!(restored.position, Some(23.5));
    assert_eq!(restored.playback.pauses, [true]);
    assert!(restored.playback.absolute_seeks.is_empty());
    restored
        .playback
        .events
        .push_back(PlaybackEvent::FileLoaded);
    restored.poll_playback();
    assert_eq!(restored.playback.absolute_seeks, [23.5]);
}

#[test]
fn restore_skips_a_deleted_current_track_and_selects_the_next_one() {
    let directory = tempfile::tempdir().unwrap();
    for name in ["a.flac", "b.flac", "c.flac"] {
        fs::write(directory.path().join(name), name).unwrap();
    }
    let tracks = ["a.flac", "b.flac", "c.flac"]
        .into_iter()
        .map(|name| filesystem_track(directory.path(), name))
        .collect();
    let mut old = app_with(tracks, MockPlayback::default());
    old.set_track_cursor(1);
    play_test_queue(&mut old);
    old.position = Some(12.0);
    let state = old.session_snapshot(directory.path());

    fs::remove_file(directory.path().join("b.flac")).unwrap();
    let tracks = ["a.flac", "c.flac"]
        .into_iter()
        .map(|name| filesystem_track(directory.path(), name))
        .collect();
    let mut restored = app_with(tracks, MockPlayback::default());
    assert_eq!(restored.restore_session(directory.path(), &state), 1);

    assert_eq!(restored.playing_path, Some(directory.path().join("c.flac")));
    assert_eq!(restored.position, Some(0.0));
    restored
        .playback
        .events
        .push_back(PlaybackEvent::FileLoaded);
    restored.poll_playback();
    assert_eq!(restored.playback.absolute_seeks, [0.0]);
}

#[test]
fn failed_restore_seek_keeps_the_loaded_track_visible_and_paused() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(directory.path().join("track.flac"), b"track").unwrap();
    let tracks = vec![filesystem_track(directory.path(), "track.flac")];
    let mut old = app_with(tracks.clone(), MockPlayback::default());
    old.play_selected();
    old.position = Some(30.0);
    let state = old.session_snapshot(directory.path());

    let backend = MockPlayback {
        fail_absolute_seek: true,
        ..MockPlayback::default()
    };
    let mut restored = app_with(tracks, backend);
    restored.restore_session(directory.path(), &state);
    restored
        .playback
        .events
        .push_back(PlaybackEvent::FileLoaded);
    restored.poll_playback();

    assert_eq!(
        restored.playing_path,
        Some(directory.path().join("track.flac"))
    );
    assert_eq!(restored.state, PlaybackState::Paused);
    assert_eq!(restored.position, Some(30.0));
    assert_eq!(restored.status.as_deref(), Some("absolute seek failed"));
}

#[test]
fn appending_does_not_start_playback_and_removing_current_loads_next() {
    let mut app = app_with(vec![track("a"), track("b")], MockPlayback::default());
    app.append_focused_to_queue();
    assert_eq!(app.queue_items().len(), 1);
    assert_eq!(app.state, PlaybackState::Stopped);

    play_test_queue(&mut app);
    app.focus = Focus::Queue;
    app.remove_queue_selected();
    assert_eq!(app.playing_path, Some(PathBuf::from("/music/b.flac")));
    assert_eq!(
        app.playback.loads,
        [
            PathBuf::from("/music/a.flac"),
            PathBuf::from("/music/b.flac")
        ]
    );
}

#[test]
fn removing_the_last_current_item_stops_the_backend() {
    let mut app = app_with(vec![track("a")], MockPlayback::default());
    play_test_queue(&mut app);
    app.focus = Focus::Queue;
    app.remove_queue_selected();

    assert_eq!(app.state, PlaybackState::Stopped);
    assert_eq!(app.playback.stops, 1);
    assert!(app.queue_items().is_empty());
}

#[test]
fn folder_append_uses_sorting_but_ignores_search_filter() {
    let mut alpha = track("z-path");
    alpha.relative_path = "A/z.flac".into();
    alpha.absolute_path = "/music/A/z.flac".into();
    alpha.title = "Alpha".into();
    let mut zulu = track("a-path");
    zulu.relative_path = "A/a.flac".into();
    zulu.absolute_path = "/music/A/a.flac".into();
    zulu.title = "Zulu".into();
    let mut app = app_with(vec![zulu, alpha], MockPlayback::default());
    app.dispatch(Action::SetSort(SortKey::Title));
    app.dispatch(Action::SetFilter("no match".into()));
    app.focus = Focus::Folders;
    app.set_directory_cursor(1);
    app.append_focused_to_queue();

    assert_eq!(
        app.queue_items()
            .iter()
            .map(|item| item.track.title.as_str())
            .collect::<Vec<_>>(),
        ["Alpha", "Zulu"]
    );
}

#[test]
fn restores_legacy_index_based_queue_state() {
    let tracks = vec![track("a"), track("b")];
    let mut old = app_with(tracks.clone(), MockPlayback::default());
    old.set_track_cursor(1);
    play_test_queue(&mut old);
    let mut state = old.session_snapshot(Path::new("/music"));
    let queue = state.queue.as_mut().unwrap();
    queue.item_ids.clear();
    queue.current_id = None;
    queue.next_id = 0;

    let mut restored = app_with(tracks, MockPlayback::default());
    restored.restore_session(Path::new("/music"), &state);
    assert_eq!(restored.playing_path, Some(PathBuf::from("/music/b.flac")));
    assert_eq!(restored.queue_items().len(), 2);
    assert_ne!(restored.queue_items()[0].id, restored.queue_items()[1].id);
}

#[test]
fn restore_reindexes_shuffle_history_after_an_earlier_track_is_deleted() {
    let directory = tempfile::tempdir().unwrap();
    for name in ["a.flac", "b.flac", "c.flac"] {
        fs::write(directory.path().join(name), name).unwrap();
    }
    let tracks = ["a.flac", "b.flac", "c.flac"]
        .into_iter()
        .map(|name| filesystem_track(directory.path(), name))
        .collect();
    let mut old = app_with(tracks, MockPlayback::default());
    old.set_track_cursor(1);
    play_test_queue(&mut old);
    let mut state = old.session_snapshot(directory.path());
    let queue = state.queue.as_mut().unwrap();
    queue.shuffle = true;
    queue.history = queue.item_ids.clone();
    queue.history_cursor = Some(1);
    queue.shuffle_remaining.clear();

    fs::remove_file(directory.path().join("a.flac")).unwrap();
    let tracks = ["b.flac", "c.flac"]
        .into_iter()
        .map(|name| filesystem_track(directory.path(), name))
        .collect();
    let mut restored = app_with(tracks, MockPlayback::default());
    restored.restore_session(directory.path(), &state);
    restored
        .playback
        .events
        .push_back(PlaybackEvent::FileLoaded);
    restored.poll_playback();
    assert_eq!(restored.playing_path, Some(directory.path().join("b.flac")));

    restored.previous();
    assert_eq!(restored.playback.loads, [directory.path().join("b.flac")]);
    restored.next();
    assert_eq!(restored.playing_path, Some(directory.path().join("c.flac")));
    assert_eq!(
        restored.playback.loads,
        [
            directory.path().join("b.flac"),
            directory.path().join("c.flac")
        ]
    );
}

#[test]
fn playlist_warnings_are_replaced_instead_of_accumulated() {
    let mut app = app_with(Vec::new(), MockPlayback::default());
    app.set_playlists(Vec::new(), vec!["broken.json: invalid JSON".into()]);
    app.set_playlists(Vec::new(), vec!["broken.json: invalid JSON".into()]);
    assert_eq!(app.warnings, ["broken.json: invalid JSON"]);
    app.set_playlists(Vec::new(), Vec::new());
    assert!(app.warnings.is_empty());
}

#[test]
fn playlist_load_notices_replace_the_previous_load_without_touching_catalog_warnings() {
    let mut app = app_with(Vec::new(), MockPlayback::default());
    app.set_playlists(Vec::new(), vec!["catalog warning".into()]);
    app.replace_queue_from_playlist("Broken", Vec::new(), vec!["missing song.flac".into()]);
    app.replace_queue_from_playlist("Broken", Vec::new(), vec!["missing song.flac".into()]);
    assert_eq!(app.warnings, ["catalog warning", "missing song.flac"]);

    app.replace_queue_from_playlist("Clean", Vec::new(), Vec::new());
    assert_eq!(app.warnings, ["catalog warning"]);
}

#[test]
fn loading_playlist_replaces_queue_without_starting_and_preserves_modes() {
    let mut app = app_with(vec![track("old")], MockPlayback::default());
    app.play_selected();
    app.queue.set_shuffle(true, &mut rand::rng());
    app.queue.set_repeat(RepeatMode::Queue);

    app.replace_queue_from_playlist(
        "Night drive",
        vec![track("second"), track("first")],
        Vec::new(),
    );

    assert_eq!(app.state, PlaybackState::Stopped);
    assert_eq!(app.queue_current_id(), None);
    assert_eq!(app.queue_selected(), 0);
    assert_eq!(app.queue_items().len(), 2);
    assert!(app.shuffle_enabled());
    assert_eq!(app.repeat_mode(), RepeatMode::Queue);
    assert_eq!(app.playback.loads, [PathBuf::from("/music/old.flac")]);
    assert_eq!(app.playback.stops, 1);
}

#[test]
fn palette_playback_actions_are_absolute_and_focus_independent() {
    let mut app = app_with(vec![track("song")], MockPlayback::default());
    app.focus = Focus::Folders;
    app.playing_path = Some("/music/song.flac".into());
    app.state = PlaybackState::Playing;
    app.dispatch(Action::Pause);
    app.dispatch(Action::Pause);
    app.dispatch(Action::Resume);
    app.dispatch(Action::Resume);
    assert_eq!(app.playback.pauses, [true, true, false, false]);
    assert!(app.queue_items().is_empty());
}

#[test]
fn real_mpv_pause_restore_and_async_failure_recovery() {
    use crate::playback::MpvPlayback;
    use std::time::{Duration, Instant};
    fn pump(app: &mut App<MpvPlayback>, ready: impl Fn(&App<MpvPlayback>) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            app.poll_playback();
            if ready(app) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "mpv deadline: {:?} {:?} {:?}",
                app.state,
                app.position,
                app.status
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("sample.wav");
    let samples = 8000u32 * 20;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + samples * 2).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&8000u32.to_le_bytes());
    bytes.extend_from_slice(&16000u32.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(samples * 2).to_le_bytes());
    bytes.resize(44 + samples as usize * 2, 0);
    std::fs::write(&wav, bytes).unwrap();
    let mut good = track("sample");
    good.absolute_path = wav;
    good.relative_path = "sample.wav".into();
    let mut app = App::new(
        dir.path().display().to_string(),
        vec![good.clone(), good],
        vec![],
        MpvPlayback::with_output(Some("null")).unwrap(),
    );
    play_test_queue(&mut app);
    pump(&mut app, |a| a.position.is_some_and(|p| p > 0.1));
    app.set_paused_absolute(true);
    app.next();
    pump(&mut app, |a| {
        a.state == PlaybackState::Paused && a.duration.is_some()
    });
    app.set_paused_absolute(false);
    pump(&mut app, |a| a.position.is_some_and(|p| p > 0.1));
    let result = app.playback.seek_absolute(10.0);
    app.record(result);
    pump(&mut app, |a| a.position.is_some_and(|p| p >= 9.5));
    let saved = app.session_snapshot(dir.path());
    app.restore_session(dir.path(), &saved);
    pump(&mut app, |a| {
        a.pending_seek.is_none() && a.state == PlaybackState::Paused
    });
    app.set_paused_absolute(false);
    pump(&mut app, |a| a.position.is_some_and(|p| p >= 9.5));
    // Require a new backend position notification, not the optimistic restored value.
    app.position = None;
    pump(&mut app, |a| a.position.is_some_and(|p| p >= 9.5));
    app.restore_session(dir.path(), &saved);
    app.dispatch(Action::SetRepeat(RepeatMode::Queue));
    app.next();
    assert!(app.pending_seek.is_none());
    for _ in 0..10 {
        app.previous();
        app.next();
    }
    pump(&mut app, |a| a.duration.is_some());
    app.set_paused_absolute(false);
    app.position = None;
    pump(&mut app, |a| a.position.is_some_and(|p| p > 0.0 && p < 2.0));
    let bad = dir.path().join("bad.mp3");
    std::fs::write(&bad, b"invalid audio").unwrap();
    let mut broken = track("bad");
    broken.absolute_path = bad;
    let mut app = App::new(
        "bad".into(),
        vec![broken],
        vec![],
        MpvPlayback::with_output(Some("null")).unwrap(),
    );
    app.dispatch(Action::SetRepeat(RepeatMode::Queue));
    app.play_selected();
    pump(&mut app, |a| a.state == PlaybackState::Stopped);
    assert!(
        app.status
            .as_deref()
            .is_some_and(|s| s.contains("Cannot play"))
    );
    let mut bytes = std::fs::read(dir.path().join("sample.wav")).unwrap();
    bytes.truncate(3244);
    bytes[4..8].copy_from_slice(&3236u32.to_le_bytes());
    bytes[40..44].copy_from_slice(&3200u32.to_le_bytes());
    let short = dir.path().join("short.wav");
    std::fs::write(&short, bytes).unwrap();
    let mut good = track("short");
    good.absolute_path = short;
    let mut app = App::new(
        "short".into(),
        vec![good],
        vec![],
        MpvPlayback::with_output(Some("null")).unwrap(),
    );
    app.dispatch(Action::SetRepeat(RepeatMode::Queue));
    play_test_queue(&mut app);
    pump(&mut app, |a| a.playback.generation() >= 4);
    assert_ne!(app.state, PlaybackState::Stopped);
    assert!(app.failed_items.is_empty());
}

#[test]
fn initial_pause_event_does_not_start_empty_queue() {
    let mut app = app_with(vec![], MockPlayback::default());
    app.playback
        .events
        .push_back(PlaybackEvent::PauseChanged(false));
    app.poll_playback();
    assert_eq!(app.state, PlaybackState::Stopped);
}

#[test]
fn partial_refresh_keeps_unseen_tracks_and_startup_warnings() {
    let mut app = App::new(
        "/music".into(),
        vec![track("A/old"), track("B/kept")],
        vec!["invalid config".into()],
        MockPlayback::default(),
    );
    app.apply_branch_scan(
        Path::new("A"),
        ScanResult {
            partial: true,
            root: "/music".into(),
            tracks: vec![track("A/new")],
            warnings: vec!["permission denied".into()],
        },
    );
    assert_eq!(app.tracks().len(), 3);
    assert!(app.warnings.iter().any(|w| w == "invalid config"));
    assert!(app.tracks().iter().any(|t| t.title == "B/kept"));
    app.apply_full_scan(ScanResult {
        partial: false,
        root: "/music".into(),
        tracks: vec![],
        warnings: vec![],
    });
    assert!(app.tracks().is_empty());
    assert!(app.warnings.iter().any(|w| w == "invalid config"));
}

#[test]
fn pause_navigation_enter_and_async_errors_obey_contract() {
    let mut app = app_with(vec![track("a"), track("b")], MockPlayback::default());
    play_test_queue(&mut app);
    app.set_paused_absolute(true);
    app.next();
    assert_eq!(app.state, PlaybackState::Paused);
    assert_eq!(app.playback.pauses.last(), Some(&true));
    app.previous();
    assert_eq!(app.state, PlaybackState::Paused);
    app.play_queue_selected();
    assert_eq!(app.state, PlaybackState::Playing);
    assert_eq!(app.playback.pauses.last(), Some(&false));
    app.dispatch(Action::SetRepeat(RepeatMode::Queue));
    for _ in 0..2 {
        app.playback
            .events
            .push_back(PlaybackEvent::Error("bad audio".into()));
        app.poll_playback();
    }
    assert_eq!(app.state, PlaybackState::Stopped);
    assert_eq!(app.status.as_deref(), Some("bad audio"));
    let loads = app.playback.loads.len();
    app.playback.events.push_back(PlaybackEvent::Tagged(
        99,
        Box::new(PlaybackEvent::EndOfFile),
    ));
    app.poll_playback();
    assert_eq!(app.playback.loads.len(), loads);
}

#[test]
fn correcting_filter_clears_only_its_own_error() {
    let mut app = app_with(vec![track("a")], MockPlayback::default());
    app.dispatch(Action::SetFilter("artist:".into()));
    assert!(app.status.as_deref().unwrap().starts_with("Invalid filter"));
    app.dispatch(Action::SetFilter("a".into()));
    assert!(app.status.is_none());
    app.dispatch(Action::SetFilter("artist:".into()));
    app.status = Some("audio error".into());
    app.dispatch(Action::SetFilter("a".into()));
    assert_eq!(app.status.as_deref(), Some("audio error"));
}

#[test]
fn keyboard_filter_corrections_clear_only_filter_diagnostics() {
    use crate::keymap::{InputContext, KeyMap};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let (keys, _) = KeyMap::from_config(&Default::default());
    let mut app = app_with(vec![track("song")], MockPlayback::default());
    fn key(app: &mut App<MockPlayback>, keys: &KeyMap, code: KeyCode) {
        let context = if app.search_editing() {
            InputContext::Filter
        } else {
            InputContext::Normal
        };
        let action = keys
            .action(context, KeyEvent::new(code, KeyModifiers::NONE))
            .unwrap();
        app.dispatch(action);
    }
    key(&mut app, &keys, KeyCode::Char('/'));
    for c in "artist:".chars() {
        key(&mut app, &keys, KeyCode::Char(c));
    }
    assert!(
        app.status
            .as_deref()
            .unwrap()
            .starts_with("Invalid filter:")
    );
    key(&mut app, &keys, KeyCode::Char('x'));
    assert!(app.status.is_none());
    key(&mut app, &keys, KeyCode::Backspace);
    assert!(
        app.status
            .as_deref()
            .unwrap()
            .starts_with("Invalid filter:")
    );
    key(&mut app, &keys, KeyCode::Backspace);
    assert!(app.status.is_none());
    key(&mut app, &keys, KeyCode::Char(':'));
    key(&mut app, &keys, KeyCode::Esc);
    assert!(app.status.is_none());
    assert!(!app.search_editing());
    key(&mut app, &keys, KeyCode::Char('/'));
    for c in "artist:".chars() {
        key(&mut app, &keys, KeyCode::Char(c));
    }
    app.status = Some("Playback failure".into());
    key(&mut app, &keys, KeyCode::Esc);
    assert_eq!(app.status.as_deref(), Some("Playback failure"));
}

#[test]
fn single_navigation_pause_eof_and_errors_leave_queue_intact() {
    let mut app = app_with(vec![track("a"), track("b")], MockPlayback::default());
    app.append_focused_to_queue();
    app.play_selected();
    let current = app.queue.current_id();
    let history = app.queue.history().to_vec();
    app.set_track_cursor(1);
    app.play_selected();
    app.set_paused_absolute(true);
    app.next();
    assert!(app.single.is_none());
    assert_eq!(app.queue.current_id(), current);
    assert_eq!(app.state, PlaybackState::Paused);
    app.play_selected();
    app.position = Some(4.0);
    app.previous();
    assert!(app.single.is_some());
    assert_eq!(app.playback.seeks.last(), Some(&-4.0));
    app.position = Some(1.0);
    app.previous();
    assert!(app.single.is_none());
    app.play_selected();
    app.queue.set_repeat(RepeatMode::Queue);
    app.playback.events.push_back(PlaybackEvent::EndOfFile);
    app.poll_playback();
    assert_eq!(app.state, PlaybackState::Stopped);
    assert_eq!(app.queue.current_id(), current);
    assert_eq!(app.queue.history(), history);
    app.play_selected();
    app.queue.set_repeat(RepeatMode::Track);
    let loads = app.playback.loads.len();
    app.playback.events.push_back(PlaybackEvent::EndOfFile);
    app.poll_playback();
    assert_eq!(app.playback.loads.len(), loads + 1);
    app.playback
        .events
        .push_back(PlaybackEvent::Error("solo failed".into()));
    app.poll_playback();
    assert_eq!(app.state, PlaybackState::Stopped);
    assert_eq!(app.queue.current_id(), current);
    assert_eq!(app.queue.items().len(), 1);
}

#[test]
fn single_restore_keeps_queue_position_and_pauses_and_missing_single_does_not_start_queue() {
    let dir = tempfile::tempdir().unwrap();
    let mut tracks = vec![track("a"), track("b")];
    for t in &mut tracks {
        t.absolute_path = dir.path().join(&t.relative_path);
        fs::write(&t.absolute_path, b"music").unwrap();
    }
    let mut app = App::new(
        dir.path().display().to_string(),
        tracks.clone(),
        vec![],
        MockPlayback::default(),
    );
    app.append_focused_to_queue();
    app.play_selected();
    app.position = Some(15.0);
    app.set_track_cursor(1);
    app.play_selected();
    app.position = Some(6.0);
    let state = app.session_snapshot(dir.path());
    assert_eq!(state.queue.as_ref().unwrap().position_seconds, Some(15.0));
    let mut restored = App::new(
        dir.path().display().to_string(),
        tracks.clone(),
        vec![],
        MockPlayback::default(),
    );
    restored.restore_session(dir.path(), &state);
    assert!(restored.single.is_some());
    assert_eq!(restored.state, PlaybackState::Paused);
    assert_eq!(restored.position, Some(6.0));
    assert_eq!(restored.queue.items().len(), 1);
    fs::remove_file(&tracks[1].absolute_path).unwrap();
    tracks.pop();
    let mut missing = App::new(
        dir.path().display().to_string(),
        tracks,
        vec![],
        MockPlayback::default(),
    );
    missing.restore_session(dir.path(), &state);
    assert_eq!(missing.state, PlaybackState::Stopped);
    assert!(missing.playback.loads.is_empty());
    assert_eq!(missing.queue.items().len(), 1);
}

#[test]
fn single_failure_empty_queue_navigation_and_shutdown_keep_session_data() {
    let backend = MockPlayback {
        fail: vec![PathBuf::from("/music/b.flac")],
        ..MockPlayback::default()
    };
    let mut app = app_with(vec![track("a"), track("b")], backend);
    app.set_track_cursor(1);
    app.play_selected();
    assert_eq!(app.state, PlaybackState::Stopped);
    assert!(app.queue.items().is_empty());
    app.set_track_cursor(0);
    app.play_selected();
    app.next();
    assert_eq!(app.state, PlaybackState::Stopped);
    app.play_selected();
    app.position = Some(9.0);
    let before = app.session_snapshot(Path::new("/music"));
    app.shutdown();
    assert_eq!(app.playback.shutdowns, 1);
    assert_eq!(app.session_snapshot(Path::new("/music")), before);
}

#[test]
fn filter_cancel_restores_applied_query_and_invalid_enter_stays_open() {
    let mut app = app_with(vec![track("alpha"), track("beta")], MockPlayback::default());
    app.dispatch(Action::SetFilter("alpha".into()));
    app.dispatch(Action::StartFilter);
    app.dispatch(Action::FilterInput('x'));
    assert_eq!(app.view().visible_track_count(), 0);
    app.dispatch(Action::Cancel);
    assert_eq!(app.view().search_query(), "alpha");
    assert_eq!(app.view().visible_track_count(), 1);
    app.dispatch(Action::StartFilter);
    app.dispatch(Action::ClearFilter);
    assert!(app.view().search_query().is_empty());
    app.dispatch(Action::StartFilter);
    for c in "artist:".chars() {
        app.dispatch(Action::FilterInput(c));
    }
    app.dispatch(Action::Accept);
    assert!(app.view().search_editing());
    app.dispatch(Action::Cancel);
    assert!(app.view().search_query().is_empty());
}

#[test]
fn palette_error_preserves_input_and_tab_uses_selected_suggestion() {
    let mut app = app_with(vec![], MockPlayback::default());
    app.dispatch(Action::OpenPalette);
    for c in "typo".chars() {
        app.dispatch(Action::PaletteInput(c));
    }
    app.dispatch(Action::Accept);
    assert!(app.view().palette_open);
    assert_eq!(app.view().palette_query, ":typo");
    assert!(app.view().palette_error.is_some());
    app.dispatch(Action::Cancel);
    app.dispatch(Action::OpenPalette);
    for c in "shuffle o".chars() {
        app.dispatch(Action::PaletteInput(c));
    }
    app.dispatch(Action::SelectNext);
    app.dispatch(Action::CompletePalette);
    assert_eq!(app.view().palette_query, ":shuffle off");
}

#[test]
fn opening_folder_switches_focus_only_in_single_panel_layout() {
    let mut app = app_with(vec![track("Album/a")], MockPlayback::default());
    app.focus = Focus::Folders;
    app.terminal_width = 60;
    app.activate_selected_directory();
    assert_eq!(app.focus, Focus::Tracks);
    app.terminal_width = 120;
    app.focus = Focus::Folders;
    app.activate_selected_directory();
    assert_eq!(app.focus, Focus::Folders);
}

#[test]
fn now_playing_loading_stale_events_seek_and_stop_share_one_playback_id() {
    let mut app = app_with(vec![track("a"), track("b")], MockPlayback::default());
    let reader = app.now_playing.reader();
    app.play_selected();
    let loading = reader.latest().1;
    assert_eq!(loading.state, "loading");
    assert_eq!(loading.track.unwrap().path, Path::new("/music/a.flac"));
    assert!(loading.position_ms.is_none());
    let id = loading.playback_id;
    app.playback.events.push_back(PlaybackEvent::Tagged(
        999,
        Box::new(PlaybackEvent::FileLoaded),
    ));
    app.poll_playback();
    assert_eq!(reader.latest().1.state, "loading");
    app.playback.events.push_back(PlaybackEvent::FileLoaded);
    app.poll_playback();
    assert_eq!(reader.latest().1.state, "playing");
    assert!(reader.latest().1.track.unwrap().title.is_none());
    app.playback
        .events
        .push_back(PlaybackEvent::Seeked(Some(12.450)));
    app.poll_playback();
    assert_eq!(reader.latest().1.position_ms, Some(12450));
    app.set_paused_absolute(true);
    assert_eq!(reader.latest().1.state, "paused");
    assert_eq!(reader.latest().1.playback_id, id);
    app.play_selected();
    assert_ne!(reader.latest().1.playback_id, id);
    app.next();
    assert_eq!(reader.latest().1.state, "stopped");
    assert!(reader.latest().1.playback_id.is_none());
}
#[test]
fn now_playing_restore_never_publishes_planned_seek_as_observed_position() {
    let mut old = app_with(vec![track("a")], MockPlayback::default());
    old.play_selected();
    old.position = Some(18.0);
    let saved = old.session_snapshot(Path::new("/music"));
    let mut app = app_with(vec![track("a")], MockPlayback::default());
    let reader = app.now_playing.reader();
    app.restore_session(Path::new("/music"), &saved);
    assert_eq!(reader.latest().1.state, "loading");
    assert!(reader.latest().1.position_ms.is_none());
    app.playback.events.push_back(PlaybackEvent::FileLoaded);
    app.poll_playback();
    assert_eq!(reader.latest().1.state, "paused");
    assert!(reader.latest().1.position_ms.is_none());
    app.playback
        .events
        .push_back(PlaybackEvent::Seeked(Some(18.0)));
    app.poll_playback();
    assert_eq!(reader.latest().1.position_ms, Some(18000));
    app.shutdown();
    assert_eq!(reader.latest().1.state, "stopped");
}
