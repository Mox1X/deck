use super::*;

impl<B: PlaybackBackend> App<B> {
    pub fn activate_or_play(&mut self) {
        match self.focus {
            Focus::Folders => self.activate_selected_directory(),
            Focus::Tracks => self.play_selected(),
            Focus::Queue => self.play_queue_selected(),
        }
    }

    pub fn activate_selected_directory(&mut self) {
        if let Err(error) = self.browser.activate_selected_directory() {
            self.show_filter_error(error);
        } else if self.terminal_width < 110 {
            self.focus = Focus::Tracks;
        }
    }

    pub fn play_selected(&mut self) {
        let Some(track) = self
            .browser
            .visible_indices()
            .get(self.browser.selected())
            .and_then(|index| self.browser.tracks().get(*index))
            .cloned()
        else {
            return;
        };
        self.failed_items.clear();
        if let Some(action) = self.queue.play_path(&track.absolute_path, &mut rand::rng()) {
            self.state = PlaybackState::Playing;
            self.apply_queue_action(action, false);
            return;
        }
        self.start_single(track.absolute_path, false, 0.0);
    }

    pub(super) fn start_single(&mut self, path: PathBuf, paused: bool, position: f64) {
        if self.single.is_none() {
            self.suspended_queue_position = self.position;
        }
        self.single = Some(crate::persistence::SinglePlayback {
            track: crate::persistence::TrackRef {
                relative_path: path.strip_prefix(&self.root).unwrap_or(&path).into(),
                identity: crate::persistence::FileIdentity::from_path(&path),
            },
            position: Some(position),
            stopped: false,
        });
        self.pending_seek = None;
        self.restore_seek_sent = false;
        self.now_playing.begin(&path);
        let result = self
            .playback
            .set_paused(paused)
            .and_then(|()| self.playback.load(&path));
        match result {
            Ok(()) => {
                self.playing_path = Some(path);
                self.load_generation = self.playback.generation();
                self.state = if paused {
                    PlaybackState::Paused
                } else {
                    PlaybackState::Playing
                };
                self.position = Some(position);
                self.duration = None;
                self.pending_seek = (position > 0.0).then_some(position);
                self.status = None;
            }
            Err(error) => {
                let _ = self.playback.stop();
                self.finish_queue_view();
                self.add_warning(error.clone());
                self.record(Err(error));
            }
        }
    }

    fn return_to_queue(&mut self) {
        self.failed_items.clear();
        self.single = None;
        self.suspended_queue_position = None;
        let action = self.queue.resume_current(&mut rand::rng());
        self.apply_queue_action(action, false);
    }

    pub fn play_queue_selected(&mut self) {
        if self.queue.items().is_empty() {
            return;
        }
        self.state = PlaybackState::Playing;
        self.failed_items.clear();
        let action = self.queue.play_selected(&mut rand::rng());
        self.status = None;
        self.status_deadline = None;
        self.apply_queue_action(action, false);
    }

    pub fn append_focused_to_queue(&mut self) {
        let tracks = match self.focus {
            Focus::Tracks => self
                .browser
                .visible_indices()
                .get(self.browser.selected())
                .and_then(|index| self.browser.tracks().get(*index))
                .cloned()
                .into_iter()
                .collect(),
            Focus::Folders => self
                .browser
                .sorted_directory_tracks(self.browser.directory_selected()),
            Focus::Queue => Vec::new(),
        };
        let count = tracks.len();
        if count == 0 {
            return;
        }
        self.queue.append(tracks, &mut rand::rng());
        self.status = Some(format!("Added {count} track(s) to queue"));
        self.status_deadline = Some(Instant::now() + Duration::from_secs(2));
    }

    pub fn remove_queue_selected(&mut self) {
        if self.focus != Focus::Queue {
            return;
        }
        let action = self.queue.remove_selected(&mut rand::rng());
        if self.single.is_none() {
            self.apply_queue_action(action, false);
        }
    }

    pub fn move_queue_selected(&mut self, down: bool) {
        if self.focus == Focus::Queue {
            self.queue.move_selected(down);
        }
    }

    pub fn toggle_shuffle(&mut self) {
        self.queue.toggle_shuffle(&mut rand::rng());
        self.status = Some(format!(
            "Shuffle {}",
            if self.queue.shuffle_enabled() {
                "on"
            } else {
                "off"
            }
        ));
        self.status_deadline = Some(Instant::now() + Duration::from_secs(2));
    }

    pub fn cycle_repeat(&mut self) {
        self.queue.cycle_repeat();
        self.status = Some(format!("Repeat {}", self.queue.repeat_mode().label()));
        self.status_deadline = Some(Instant::now() + Duration::from_secs(2));
    }

    pub fn next(&mut self) {
        if self.single.is_some() {
            self.return_to_queue();
            return;
        }
        self.failed_items.clear();
        self.advance(AdvanceReason::Manual, false);
    }

    fn advance(&mut self, reason: AdvanceReason, preserve_status: bool) {
        let action = self.queue.next(reason, &mut rand::rng());
        if !preserve_status {
            self.status = None;
        }
        self.apply_queue_action(action, preserve_status);
    }

    pub fn previous(&mut self) {
        self.failed_items.clear();
        if self.position.is_some_and(|position| position >= 3.0) {
            let seconds = -self.position.unwrap_or_default();
            let result = self.playback.seek_relative(seconds);
            self.record(result);
            return;
        }
        if self.single.is_some() {
            self.return_to_queue();
            return;
        }
        let action = self.queue.previous();
        self.apply_queue_action(action, false);
    }

    pub fn toggle_pause(&mut self) {
        if self.state != PlaybackState::Stopped {
            let result = self.playback.toggle_pause();
            self.record(result);
        }
    }

    pub(super) fn set_paused_absolute(&mut self, paused: bool) {
        if self.playing_path.is_none() {
            return;
        }
        let result = self.playback.set_paused(paused);
        if result.is_ok() {
            self.now_playing.pause(paused);
            self.state = if paused {
                PlaybackState::Paused
            } else {
                PlaybackState::Playing
            };
        }
        self.record(result);
    }

    pub fn seek_relative(&mut self, seconds: f64) {
        if self.state != PlaybackState::Stopped {
            let result = self.playback.seek_relative(seconds);
            self.record(result);
        }
    }

    pub fn change_volume(&mut self, delta: f64) {
        let result = self.playback.change_volume(delta);
        self.record(result);
    }

    pub fn apply_preferences(
        &mut self,
        sort_key: SortKey,
        sort_direction: SortDirection,
        volume: f64,
    ) {
        if let Err(error) = self.browser.set_preferences(sort_key, sort_direction) {
            self.show_filter_error(error);
        }
        let result = self.playback.set_volume(volume);
        self.record(result);
    }
    pub fn poll_playback(&mut self) {
        for event in self.playback.poll_events() {
            self.render_revision = self.render_revision.wrapping_add(1);
            let event = match event {
                PlaybackEvent::Tagged(id, event) if id == self.load_generation => *event,
                PlaybackEvent::Tagged(_, _) => continue,
                event => event,
            };
            match event {
                PlaybackEvent::Tagged(_, _) => unreachable!(),
                PlaybackEvent::Diagnostic(message) => self.add_warning(message),
                PlaybackEvent::Seeked(position) => self.now_playing.position(position, true),
                PlaybackEvent::FileLoaded => {
                    let (position, duration) = self.playback.timing();
                    self.now_playing.loaded(
                        self.playback.tags(),
                        self.state == PlaybackState::Paused,
                        position,
                        duration,
                    );
                    if let Some(position) = self.pending_seek {
                        let result = self.playback.seek_absolute(position);
                        if result.is_ok() {
                            self.position = Some(position);
                            self.restore_seek_sent = true;
                        } else {
                            self.pending_seek = None;
                        }
                        self.record(result);
                    }
                }
                PlaybackEvent::PauseChanged(true) if self.playing_path.is_some() => {
                    self.state = PlaybackState::Paused;
                    self.now_playing.pause(true);
                }
                PlaybackEvent::PauseChanged(false) if self.playing_path.is_some() => {
                    self.state = PlaybackState::Playing;
                    self.now_playing.pause(false);
                }
                PlaybackEvent::PauseChanged(_) => {}
                PlaybackEvent::PositionChanged(position) => {
                    self.now_playing.position(position, false);
                    if self.restore_seek_sent
                        && self
                            .pending_seek
                            .zip(position)
                            .is_some_and(|(target, observed)| (target - observed).abs() < 0.5)
                    {
                        self.pending_seek = None;
                        self.restore_seek_sent = false;
                    }
                    if self.pending_seek.is_none() {
                        self.position = position;
                    }
                    if position.is_some_and(|p| p > 0.0) {
                        self.failed_items.clear();
                    }
                }
                PlaybackEvent::DurationChanged(duration) => {
                    self.now_playing.duration(duration);
                    self.duration = duration;
                    if let (Some(target), Some(duration)) = (self.pending_seek, duration)
                        && duration > 0.0
                        && target >= duration
                    {
                        let target = (duration - 0.05).max(0.0);
                        self.pending_seek = Some(target);
                        if self.restore_seek_sent {
                            let result = self.playback.seek_absolute(target);
                            self.record(result);
                        }
                    }
                }
                PlaybackEvent::VolumeChanged(volume) => {
                    self.volume = Some(volume);
                    if self.status.is_some() && self.status_deadline.is_none() {
                        continue;
                    }
                    self.status = Some(format!("Volume {:.0}%", volume.clamp(0.0, 100.0)));
                    self.status_deadline = Some(Instant::now() + Duration::from_secs(2));
                }
                PlaybackEvent::EndOfFile if self.single.is_some() => {
                    if self.queue.repeat_mode() == crate::queue::RepeatMode::Track {
                        if let Some(path) = self.playing_path.clone() {
                            let paused = self.state == PlaybackState::Paused;
                            self.start_single(path, paused, 0.0);
                        }
                    } else {
                        let result = self.playback.stop();
                        self.record(result);
                        self.finish_queue_view();
                    }
                }
                PlaybackEvent::EndOfFile => self.advance(AdvanceReason::EndOfFile, false),
                PlaybackEvent::Error(error) if self.single.is_some() => {
                    let _ = self.playback.stop();
                    self.finish_queue_view();
                    self.add_warning(error.clone());
                    self.record(Err(error));
                }
                PlaybackEvent::Error(error) => {
                    if let Some(id) = self.queue.current_id() {
                        self.failed_items.insert(id);
                    }
                    self.add_warning(error.clone());
                    self.status_deadline = None;
                    self.status = Some(error);
                    self.advance(AdvanceReason::PlaybackError, true);
                }
            }
        }
    }
    pub fn shutdown(&mut self) {
        let _ = self.playback.stop();
        self.now_playing.stop();
        self.playback.shutdown();
    }
    #[cfg(test)]
    pub fn queue_items(&self) -> &[QueueItem] {
        self.queue.items()
    }

    #[cfg(test)]
    pub fn queue_selected(&self) -> usize {
        self.queue.selected()
    }

    pub(crate) fn queue_current_id(&self) -> Option<crate::queue::QueueItemId> {
        self.queue.current_id()
    }

    #[cfg(test)]
    pub fn repeat_mode(&self) -> RepeatMode {
        self.queue.repeat_mode()
    }

    #[cfg(test)]
    pub fn shuffle_enabled(&self) -> bool {
        self.queue.shuffle_enabled()
    }
    fn apply_queue_action(&mut self, mut action: QueueAction, preserve_status: bool) {
        let attempts = self.queue.items().len().max(1);
        for _ in 0..attempts {
            match action {
                QueueAction::Load(id) => {
                    self.single = None;
                    self.suspended_queue_position = None;
                    if self.failed_items.contains(&id) {
                        if self.failed_items.len() >= self.queue.items().len() {
                            break;
                        }
                        action = self
                            .queue
                            .next(AdvanceReason::PlaybackError, &mut rand::rng());
                        continue;
                    }
                    self.pending_seek = None;
                    self.restore_seek_sent = false;
                    let paused = self.state == PlaybackState::Paused;
                    let Some(path) = self
                        .queue
                        .item(id)
                        .map(|item| item.track.absolute_path.clone())
                    else {
                        action = self
                            .queue
                            .next(AdvanceReason::PlaybackError, &mut rand::rng());
                        continue;
                    };
                    self.now_playing.begin(&path);
                    match self
                        .playback
                        .set_paused(paused)
                        .and_then(|()| self.playback.load(&path))
                    {
                        Ok(()) => {
                            self.playing_path = Some(path);
                            self.load_generation = self.playback.generation();
                            self.state = if paused {
                                PlaybackState::Paused
                            } else {
                                PlaybackState::Playing
                            };
                            self.position = None;
                            self.duration = None;
                            return;
                        }
                        Err(error) => {
                            self.failed_items.insert(id);
                            self.status_deadline = None;
                            self.status = Some(error);
                            action = self
                                .queue
                                .next(AdvanceReason::PlaybackError, &mut rand::rng());
                        }
                    }
                }
                QueueAction::Stop => {
                    let result = self.playback.stop();
                    if !preserve_status {
                        self.record(result);
                    }
                    self.finish_queue_view();
                    return;
                }
                QueueAction::None => return,
            }
        }
        self.queue.force_stop();
        let result = self.playback.stop();
        self.record(result);
        self.finish_queue_view();
    }

    pub(super) fn finish_queue_view(&mut self) {
        self.now_playing.stop();
        if let Some(single) = &mut self.single {
            single.stopped = true;
            single.position = None;
        }
        self.pending_seek = None;
        self.playing_path = None;
        self.state = PlaybackState::Stopped;
        self.position = None;
        self.duration = None;
    }

    pub(super) fn record(&mut self, result: Result<(), String>) {
        if let Err(error) = result {
            self.status = Some(error);
            self.status_deadline = None;
        }
    }
}
