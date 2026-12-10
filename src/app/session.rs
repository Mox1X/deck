use std::collections::HashSet;
use std::path::Path;

use super::{App, PlaybackState};
use crate::app::Focus;
use crate::browser::{BrowserState, DirectoryId};
use crate::persistence::{
    DirectoryIdentity, DirectoryRef, FileIdentity, QueueState, RootState, TrackRef,
};
use crate::playback::PlaybackBackend;
use crate::queue::{Queue, QueueItem, QueueItemId, RestoredQueue};

pub(crate) struct RestoredSession {
    pub focus: Focus,
    pub queue: Queue,
    pub missing: usize,
    pub position: f64,
}

impl<B: PlaybackBackend> App<B> {
    pub fn session_snapshot(&self, root: &Path) -> RootState {
        let mut state = SessionController::snapshot(
            root,
            &self.browser,
            self.focus,
            &self.queue,
            if self.single.is_some() {
                self.suspended_queue_position
            } else {
                self.position
            },
        );
        state.single_playback = self.single.clone().map(|mut single| {
            single.position = self.position;
            single
        });
        state.playlist_binding = self.playlist_binding.clone();
        state
    }

    pub fn restore_session(&mut self, root: &Path, state: &RootState) -> usize {
        self.single = None;
        self.suspended_queue_position = None;
        self.playlist_binding = state.playlist_binding.clone();
        self.now_playing.stop();
        let stopped = self.playback.stop();
        self.record(stopped);
        self.pending_seek = None;
        self.restore_seek_sent = false;
        let (restored, view_error) = SessionController::restore(root, state, &mut self.browser);
        if let Some(error) = view_error {
            self.show_filter_error(error);
        }
        self.focus = restored.focus;
        self.ensure_visible_focus();
        self.queue = restored.queue;
        let missing = restored.missing;
        if let Some(single) = &state.single_playback {
            self.suspended_queue_position = Some(restored.position);
            self.single = Some(single.clone());
            self.finish_queue_view();
            if single.stopped {
                return missing;
            }
            let path = self
                .browser
                .tracks()
                .iter()
                .find(|t| {
                    t.relative_path == single.track.relative_path
                        && (single.track.identity.is_none()
                            || FileIdentity::from_path(&t.absolute_path) == single.track.identity)
                })
                .or_else(|| {
                    self.browser.tracks().iter().find(|t| {
                        single.track.identity.is_some()
                            && FileIdentity::from_path(&t.absolute_path) == single.track.identity
                    })
                })
                .map(|t| t.absolute_path.clone());
            if let Some(path) = path {
                self.start_single(
                    path,
                    true,
                    single
                        .position
                        .filter(|p| p.is_finite())
                        .unwrap_or(0.0)
                        .max(0.0),
                );
            } else {
                self.add_warning("Single track is unavailable; Queue was retained".into());
            }
            return missing;
        }
        let Some(path) = self
            .queue
            .current_item()
            .map(|item| item.track.absolute_path.clone())
        else {
            self.playing_path = None;
            self.state = PlaybackState::Stopped;
            self.position = None;
            self.duration = None;
            return missing;
        };

        self.now_playing.begin(&path);
        let loaded = self
            .playback
            .set_paused(true)
            .and_then(|()| self.playback.load(&path));
        match loaded {
            Ok(()) => {
                self.playing_path = Some(path);
                self.state = PlaybackState::Paused;
                self.position = Some(0.0);
                self.duration = None;
                self.load_generation = self.playback.generation();
                self.pending_seek = Some(restored.position);
                self.position = Some(restored.position);
            }
            Err(error) => {
                self.now_playing.stop();
                self.playing_path = None;
                self.state = PlaybackState::Stopped;
                self.position = None;
                self.status = Some(error);
            }
        }
        missing
    }
}

pub(crate) struct SessionController;

impl SessionController {
    pub fn snapshot(
        root: &Path,
        browser: &BrowserState,
        focus: Focus,
        queue: &Queue,
        position: Option<f64>,
    ) -> RootState {
        RootState {
            playlist_binding: None,
            single_playback: None,
            root: root.to_path_buf(),
            active_directory: directory_ref(root, browser, browser.active_directory_index()),
            directory_cursor: directory_ref(root, browser, browser.directory_selected()),
            track_cursor: browser.selected_track_path().map(|path| TrackRef {
                relative_path: path.strip_prefix(root).unwrap_or(path).to_path_buf(),
                identity: FileIdentity::from_path(path),
            }),
            track_cursor_index: browser.selected(),
            focus,
            queue: Some(QueueState {
                tracks: queue
                    .items()
                    .iter()
                    .map(|item| TrackRef {
                        relative_path: item.track.relative_path.clone(),
                        identity: item.identity,
                    })
                    .collect(),
                item_ids: queue.items().iter().map(|item| item.id).collect(),
                current: queue
                    .current_id()
                    .and_then(|id| queue.items().iter().position(|item| item.id == id))
                    .unwrap_or(queue.items().len()),
                current_id: queue.current_id(),
                finished: queue.is_finished(),
                selected: queue.selected(),
                repeat: queue.repeat_mode(),
                shuffle: queue.shuffle_enabled(),
                history: queue.history().to_vec(),
                history_cursor: queue.history_cursor(),
                shuffle_remaining: queue.shuffle_remaining().to_vec(),
                next_id: queue.next_id(),
                position_seconds: queue.current_id().and(position),
            }),
        }
    }

    pub fn restore(
        root: &Path,
        state: &RootState,
        browser: &mut BrowserState,
    ) -> (RestoredSession, Option<String>) {
        let _ = browser.clear_filter();
        let active = resolve_directory_ref(root, browser, &state.active_directory);
        let cursor = resolve_directory_ref(root, browser, &state.directory_cursor);
        browser.restore_directory_cursors(active, cursor);
        let by_path: std::collections::HashMap<_, _> = browser
            .tracks()
            .iter()
            .map(|t| (t.relative_path.clone(), t.clone()))
            .collect();
        let needs_identity = state.queue.as_ref().is_some_and(|q| {
            q.tracks
                .iter()
                .any(|r| !by_path.contains_key(&r.relative_path))
        }) || state
            .track_cursor
            .as_ref()
            .is_some_and(|r| !by_path.contains_key(&r.relative_path));
        let by_identity: std::collections::HashMap<_, _> = if needs_identity {
            browser
                .tracks()
                .iter()
                .filter_map(|t| FileIdentity::from_path(&t.absolute_path).map(|id| (id, t.clone())))
                .collect()
        } else {
            std::collections::HashMap::new()
        };
        let resolve = |reference: &TrackRef| {
            by_path
                .get(&reference.relative_path)
                .or_else(|| reference.identity.and_then(|id| by_identity.get(&id)))
        };
        let selected_path = state
            .track_cursor
            .as_ref()
            .and_then(resolve)
            .map(|track| track.absolute_path.clone());
        let view_error = browser
            .rebuild_view(selected_path.as_deref(), state.track_cursor_index)
            .err();

        let Some(saved) = &state.queue else {
            return (
                RestoredSession {
                    focus: state.focus,
                    queue: Queue::default(),
                    missing: 0,
                    position: 0.0,
                },
                view_error,
            );
        };
        let ids_are_valid = valid_item_ids(saved);
        let item_ids: Vec<_> = if ids_are_valid {
            saved.item_ids.clone()
        } else {
            (0..saved.tracks.len())
                .map(|index| QueueItemId(index as u64))
                .collect()
        };
        let resolved: Vec<_> = saved
            .tracks
            .iter()
            .enumerate()
            .filter_map(|(original, reference)| {
                resolve(reference).cloned().map(|track| {
                    (
                        original,
                        QueueItem {
                            id: item_ids[original],
                            identity: reference
                                .identity
                                .or_else(|| FileIdentity::from_path(&track.absolute_path)),
                            track,
                        },
                    )
                })
            })
            .collect();
        let missing = saved.tracks.len().saturating_sub(resolved.len());
        let saved_current = saved
            .current_id
            .or_else(|| item_ids.get(saved.current).copied());
        let current_original =
            saved_current.and_then(|id| item_ids.iter().position(|candidate| *candidate == id));
        let finished = saved.finished
            || (!ids_are_valid
                && saved.current_id.is_none()
                && saved.current >= saved.tracks.len());
        let (current, restored_same_track) = resolve_current(finished, current_original, &resolved);
        let selected = resolved
            .iter()
            .position(|(original, _)| *original >= saved.selected)
            .unwrap_or_else(|| resolved.len().saturating_sub(1));
        let maximum_id = item_ids.iter().map(|id| id.0).max().unwrap_or(0);
        let queue = Queue::restore(RestoredQueue {
            items: resolved.into_iter().map(|(_, item)| item).collect(),
            selected,
            current,
            finished,
            repeat: saved.repeat,
            shuffle: saved.shuffle,
            history: saved.history.clone(),
            history_cursor: saved.history_cursor,
            shuffle_remaining: saved.shuffle_remaining.clone(),
            next_id: saved.next_id.max(maximum_id.saturating_add(1)),
        });
        let position = restored_same_track
            .then_some(saved.position_seconds)
            .flatten()
            .filter(|position| position.is_finite())
            .unwrap_or(0.0)
            .max(0.0);
        (
            RestoredSession {
                focus: state.focus,
                queue,
                missing,
                position,
            },
            view_error,
        )
    }
}

fn valid_item_ids(queue: &QueueState) -> bool {
    queue.item_ids.len() == queue.tracks.len()
        && queue.item_ids.iter().copied().collect::<HashSet<_>>().len() == queue.item_ids.len()
}

fn resolve_current(
    finished: bool,
    original: Option<usize>,
    resolved: &[(usize, QueueItem)],
) -> (Option<QueueItemId>, bool) {
    match (finished, original) {
        (true, _) | (false, None) => (None, false),
        (false, Some(original)) => {
            if let Some(index) = resolved
                .iter()
                .position(|(candidate, _)| *candidate == original)
            {
                (Some(resolved[index].1.id), true)
            } else if let Some(index) = resolved
                .iter()
                .position(|(candidate, _)| *candidate > original)
            {
                (Some(resolved[index].1.id), false)
            } else {
                (resolved.last().map(|(_, item)| item.id), false)
            }
        }
    }
}

fn directory_ref(root: &Path, browser: &BrowserState, index: usize) -> DirectoryRef {
    match browser.directories().get(index).map(|view| view.id()) {
        Some(DirectoryId::Relative(relative_path)) => DirectoryRef::Directory {
            relative_path: relative_path.clone(),
            identity: DirectoryIdentity::from_path(&root.join(relative_path)),
        },
        _ => DirectoryRef::Root,
    }
}

fn resolve_directory_ref(root: &Path, browser: &BrowserState, reference: &DirectoryRef) -> usize {
    match reference {
        DirectoryRef::Root => 0,
        DirectoryRef::Directory {
            relative_path,
            identity,
        } => browser
            .directories()
            .iter()
            .position(|directory| {
                matches!(directory.id(), DirectoryId::Relative(path) if path == relative_path)
            })
            .or_else(|| {
                let identity = identity.as_ref()?;
                browser.directories().iter().position(|directory| {
                    let DirectoryId::Relative(path) = directory.id() else {
                        return false;
                    };
                    DirectoryIdentity::from_path(&root.join(path)).as_ref() == Some(identity)
                })
            })
            .unwrap_or(0),
    }
}
