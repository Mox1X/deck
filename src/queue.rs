use std::collections::HashSet;

use rand::Rng;
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};

use crate::library::Track;
use crate::persistence::FileIdentity;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct QueueItemId(pub u64);

#[derive(Clone, Debug)]
pub struct QueueItem {
    pub id: QueueItemId,
    pub track: Track,
    pub identity: Option<FileIdentity>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepeatMode {
    #[default]
    Off,
    Track,
    Queue,
}

impl RepeatMode {
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Track,
            Self::Track => Self::Queue,
            Self::Queue => Self::Off,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Track => "track",
            Self::Queue => "queue",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AdvanceReason {
    Manual,
    EndOfFile,
    PlaybackError,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueAction {
    Load(QueueItemId),
    Stop,
    None,
}

#[derive(Debug, Default)]
pub struct Queue {
    items: Vec<QueueItem>,
    selected: usize,
    current: Option<QueueItemId>,
    finished: bool,
    repeat: RepeatMode,
    shuffle: bool,
    history: Vec<QueueItemId>,
    history_cursor: Option<usize>,
    shuffle_remaining: Vec<QueueItemId>,
    next_id: u64,
}

pub struct RestoredQueue {
    pub items: Vec<QueueItem>,
    pub selected: usize,
    pub current: Option<QueueItemId>,
    pub finished: bool,
    pub repeat: RepeatMode,
    pub shuffle: bool,
    pub history: Vec<QueueItemId>,
    pub history_cursor: Option<usize>,
    pub shuffle_remaining: Vec<QueueItemId>,
    pub next_id: u64,
}

#[derive(Clone, Copy, Debug)]
struct RemovedHistory {
    forward: Option<QueueItemId>,
    resume_at: usize,
}

impl Queue {
    pub fn clear(&mut self) {
        self.items.clear();
        self.current = None;
        self.finished = false;
        self.selected = 0;
        self.history.clear();
        self.history_cursor = None;
        self.shuffle_remaining.clear();
    }

    pub fn items(&self) -> &[QueueItem] {
        &self.items
    }
    pub fn selected(&self) -> usize {
        self.selected
    }
    pub fn current_id(&self) -> Option<QueueItemId> {
        self.current
    }
    pub fn current_item(&self) -> Option<&QueueItem> {
        self.current.and_then(|id| self.item(id))
    }
    pub fn selected_item(&self) -> Option<&QueueItem> {
        self.items.get(self.selected)
    }
    pub fn is_finished(&self) -> bool {
        self.finished
    }
    pub fn repeat_mode(&self) -> RepeatMode {
        self.repeat
    }
    pub fn shuffle_enabled(&self) -> bool {
        self.shuffle
    }
    pub fn history(&self) -> &[QueueItemId] {
        &self.history
    }
    pub fn history_cursor(&self) -> Option<usize> {
        self.history_cursor
    }
    pub fn shuffle_remaining(&self) -> &[QueueItemId] {
        &self.shuffle_remaining
    }
    pub fn next_id(&self) -> u64 {
        self.next_id
    }

    pub fn position(&self) -> Option<(usize, usize)> {
        let current = self.current?;
        self.items
            .iter()
            .position(|item| item.id == current)
            .map(|index| (index + 1, self.items.len()))
    }

    pub fn item(&self, id: QueueItemId) -> Option<&QueueItem> {
        self.items.iter().find(|item| item.id == id)
    }

    pub fn select_next(&mut self) {
        if !self.items.is_empty() {
            self.selected = (self.selected + 1).min(self.items.len() - 1);
        }
    }
    pub fn select_previous(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    pub fn play_path<R: Rng + ?Sized>(
        &mut self,
        path: &std::path::Path,
        rng: &mut R,
    ) -> Option<QueueAction> {
        let index = self
            .current
            .and_then(|id| {
                self.items
                    .iter()
                    .position(|i| i.id == id && i.track.absolute_path == path)
            })
            .or_else(|| {
                self.items
                    .iter()
                    .position(|i| i.track.absolute_path == path)
            })?;
        self.selected = index;
        Some(self.play_selected(rng))
    }

    pub fn resume_current<R: Rng + ?Sized>(&mut self, rng: &mut R) -> QueueAction {
        if self.items.is_empty() {
            return QueueAction::Stop;
        }
        self.selected = self
            .current
            .and_then(|id| self.items.iter().position(|i| i.id == id))
            .unwrap_or(0);
        self.play_selected(rng)
    }

    pub fn replace_idle<R: Rng + ?Sized>(&mut self, tracks: Vec<Track>, rng: &mut R) {
        self.items.clear();
        self.history.clear();
        self.shuffle_remaining.clear();
        self.history_cursor = None;
        self.current = None;
        self.finished = false;
        self.selected = 0;
        self.append(tracks, rng);
    }

    pub fn append<R: Rng + ?Sized>(&mut self, tracks: Vec<Track>, rng: &mut R) {
        let mut added = Vec::with_capacity(tracks.len());
        for track in tracks {
            let id = QueueItemId(self.next_id);
            self.next_id = self.next_id.saturating_add(1);
            let identity = FileIdentity::from_path(&track.absolute_path);
            self.items.push(QueueItem {
                id,
                track,
                identity,
            });
            added.push(id);
        }
        if self.shuffle {
            self.shuffle_remaining.extend(added);
            self.shuffle_remaining.shuffle(rng);
        }
        self.clamp_selection();
    }

    pub fn play_selected<R: Rng + ?Sized>(&mut self, rng: &mut R) -> QueueAction {
        let Some(id) = self.selected_item().map(|item| item.id) else {
            return QueueAction::None;
        };
        self.current = Some(id);
        self.finished = false;
        if self.shuffle {
            self.start_shuffle_cycle(id, rng);
        }
        QueueAction::Load(id)
    }

    pub fn next<R: Rng + ?Sized>(&mut self, reason: AdvanceReason, rng: &mut R) -> QueueAction {
        if self.items.is_empty() {
            return QueueAction::None;
        }
        if reason == AdvanceReason::EndOfFile
            && self.repeat == RepeatMode::Track
            && let Some(id) = self.current
        {
            return QueueAction::Load(id);
        }
        if self.shuffle {
            return self.next_shuffled(rng);
        }
        let next = self.current.and_then(|id| {
            self.items
                .iter()
                .position(|item| item.id == id)
                .and_then(|index| self.items.get(index + 1))
                .map(|item| item.id)
        });
        let next = next.or_else(|| {
            (self.current.is_none() && !self.finished)
                .then(|| self.items.first().map(|item| item.id))
                .flatten()
        });
        let next = next.or_else(|| {
            (self.repeat == RepeatMode::Queue)
                .then(|| self.items.first().map(|item| item.id))
                .flatten()
        });
        self.load_or_stop(next)
    }

    pub fn previous(&mut self) -> QueueAction {
        if self.items.is_empty() {
            return QueueAction::None;
        }
        if self.shuffle {
            let cursor = if self.finished {
                self.history.len()
            } else {
                self.history_cursor.unwrap_or(0)
            };
            let Some(previous) = cursor.checked_sub(1) else {
                return QueueAction::None;
            };
            let Some(id) = self.history.get(previous).copied() else {
                return QueueAction::None;
            };
            self.history_cursor = Some(previous);
            self.current = Some(id);
            self.finished = false;
            return QueueAction::Load(id);
        }
        let target = if self.finished {
            self.items.last().map(|item| item.id)
        } else {
            self.current.and_then(|id| {
                self.items
                    .iter()
                    .position(|item| item.id == id)
                    .and_then(|index| index.checked_sub(1))
                    .and_then(|index| self.items.get(index))
                    .map(|item| item.id)
            })
        };
        match target {
            Some(id) => {
                self.current = Some(id);
                self.finished = false;
                QueueAction::Load(id)
            }
            None => QueueAction::None,
        }
    }

    pub fn remove_selected<R: Rng + ?Sized>(&mut self, rng: &mut R) -> QueueAction {
        if self.items.is_empty() {
            return QueueAction::None;
        }
        let removed_index = self.selected;
        let removed = self.items.remove(removed_index);
        let was_current = self.current == Some(removed.id);
        let removed_history = self.remove_from_history(removed.id, was_current);
        self.shuffle_remaining.retain(|id| *id != removed.id);
        self.clamp_selection();
        if !was_current {
            return QueueAction::None;
        }
        self.current = None;
        self.finished = false;
        if self.items.is_empty() {
            return self.stop();
        }
        if self.shuffle {
            if let Some(id) = removed_history.forward
                && let Some(cursor) = self
                    .history
                    .iter()
                    .enumerate()
                    .skip(removed_history.resume_at)
                    .find_map(|(index, candidate)| (*candidate == id).then_some(index))
            {
                self.history_cursor = Some(cursor);
                self.current = Some(id);
                return QueueAction::Load(id);
            }
            return self.next_shuffled(rng);
        }
        let target = self
            .items
            .get(removed_index)
            .or_else(|| {
                (self.repeat == RepeatMode::Queue)
                    .then(|| self.items.first())
                    .flatten()
            })
            .map(|item| item.id);
        self.load_or_stop(target)
    }

    fn remove_from_history(&mut self, removed: QueueItemId, was_current: bool) -> RemovedHistory {
        let old_cursor = self.history_cursor;
        let forward = old_cursor.and_then(|cursor| {
            self.history
                .iter()
                .skip(cursor + 1)
                .find(|id| **id != removed)
                .copied()
        });
        let kept_before = old_cursor.map_or(0, |cursor| {
            self.history
                .iter()
                .take(cursor)
                .filter(|id| **id != removed)
                .count()
        });
        let removed_through_cursor = old_cursor.map_or(0, |cursor| {
            self.history
                .iter()
                .take(cursor + 1)
                .filter(|id| **id == removed)
                .count()
        });

        self.history.retain(|id| *id != removed);
        self.history_cursor = if self.history.is_empty() {
            None
        } else if was_current {
            kept_before.checked_sub(1)
        } else {
            old_cursor.map(|cursor| {
                cursor
                    .saturating_sub(removed_through_cursor)
                    .min(self.history.len() - 1)
            })
        };
        RemovedHistory {
            forward,
            resume_at: kept_before,
        }
    }

    pub fn move_selected(&mut self, down: bool) {
        if self.items.len() < 2 {
            return;
        }
        let target = if down {
            (self.selected + 1).min(self.items.len() - 1)
        } else {
            self.selected.saturating_sub(1)
        };
        self.items.swap(self.selected, target);
        self.selected = target;
    }

    pub fn toggle_shuffle<R: Rng + ?Sized>(&mut self, rng: &mut R) {
        self.shuffle = !self.shuffle;
        self.history.clear();
        self.history_cursor = None;
        self.shuffle_remaining.clear();
        if self.shuffle {
            if let Some(current) = self.current {
                self.start_shuffle_cycle(current, rng);
            } else {
                self.shuffle_remaining = self.items.iter().map(|item| item.id).collect();
                self.shuffle_remaining.shuffle(rng);
            }
        }
    }

    pub fn set_shuffle<R: Rng + ?Sized>(&mut self, enabled: bool, rng: &mut R) {
        if self.shuffle != enabled {
            self.toggle_shuffle(rng);
        }
    }

    pub fn set_repeat(&mut self, repeat: RepeatMode) {
        self.repeat = repeat;
    }
    pub fn cycle_repeat(&mut self) {
        self.repeat = self.repeat.next();
    }
    pub fn force_stop(&mut self) {
        self.stop();
    }

    pub fn restore(state: RestoredQueue) -> Self {
        let valid: HashSet<_> = state.items.iter().map(|item| item.id).collect();
        let current = state.current.filter(|id| valid.contains(id));
        let history_cursor =
            restored_history_cursor(&state.history, state.history_cursor, current, &valid);
        let history = state
            .history
            .into_iter()
            .filter(|id| valid.contains(id))
            .collect();
        let shuffle_remaining = state
            .shuffle_remaining
            .into_iter()
            .filter(|id| valid.contains(id))
            .collect();
        let mut queue = Self {
            items: state.items,
            selected: state.selected,
            current,
            finished: state.finished || (state.current.is_some() && current.is_none()),
            repeat: state.repeat,
            shuffle: state.shuffle,
            history,
            history_cursor,
            shuffle_remaining,
            next_id: state.next_id.max(1),
        };
        queue.clamp_selection();
        if queue.shuffle
            && let Some(current) = queue.current
        {
            if !queue.history.contains(&current) {
                queue.history.push(current);
                queue.history_cursor = Some(queue.history.len() - 1);
            }
            queue.shuffle_remaining.retain(|id| *id != current);
        }
        queue
    }

    fn next_shuffled<R: Rng + ?Sized>(&mut self, rng: &mut R) -> QueueAction {
        if self.history_cursor.is_none()
            && let Some(id) = self.history.first().copied()
        {
            self.history_cursor = Some(0);
            self.current = Some(id);
            self.finished = false;
            return QueueAction::Load(id);
        }
        if let Some(cursor) = self.history_cursor
            && cursor + 1 < self.history.len()
        {
            let cursor = cursor + 1;
            let id = self.history[cursor];
            self.history_cursor = Some(cursor);
            self.current = Some(id);
            self.finished = false;
            return QueueAction::Load(id);
        }
        if self.shuffle_remaining.is_empty() && self.repeat == RepeatMode::Queue {
            let current = self.current;
            self.shuffle_remaining = self
                .items
                .iter()
                .map(|item| item.id)
                .filter(|id| self.items.len() == 1 || Some(*id) != current)
                .collect();
            self.shuffle_remaining.shuffle(rng);
        }
        let Some(id) = self.shuffle_remaining.pop() else {
            return self.stop();
        };
        if let Some(cursor) = self.history_cursor {
            self.history.truncate(cursor + 1);
        }
        self.history.push(id);
        self.history_cursor = Some(self.history.len() - 1);
        self.current = Some(id);
        self.finished = false;
        QueueAction::Load(id)
    }

    fn start_shuffle_cycle<R: Rng + ?Sized>(&mut self, current: QueueItemId, rng: &mut R) {
        self.history = vec![current];
        self.history_cursor = Some(0);
        self.shuffle_remaining = self
            .items
            .iter()
            .map(|item| item.id)
            .filter(|id| *id != current)
            .collect();
        self.shuffle_remaining.shuffle(rng);
    }
    fn load_or_stop(&mut self, target: Option<QueueItemId>) -> QueueAction {
        match target {
            Some(id) => {
                self.current = Some(id);
                self.finished = false;
                QueueAction::Load(id)
            }
            None => self.stop(),
        }
    }
    fn stop(&mut self) -> QueueAction {
        self.current = None;
        self.finished = true;
        QueueAction::Stop
    }
    fn clamp_selection(&mut self) {
        self.selected = self.selected.min(self.items.len().saturating_sub(1));
    }
}

fn restored_history_cursor(
    history: &[QueueItemId],
    cursor: Option<usize>,
    current: Option<QueueItemId>,
    valid: &HashSet<QueueItemId>,
) -> Option<usize> {
    let cursor = cursor.filter(|cursor| *cursor < history.len())?;
    let target = match current {
        Some(current) if history[cursor] == current && valid.contains(&current) => Some(cursor),
        Some(current) => history
            .iter()
            .enumerate()
            .skip(cursor + 1)
            .find_map(|(index, id)| (*id == current && valid.contains(id)).then_some(index))
            .or_else(|| {
                history
                    .iter()
                    .enumerate()
                    .take(cursor + 1)
                    .rev()
                    .find_map(|(index, id)| (*id == current && valid.contains(id)).then_some(index))
            }),
        None if valid.contains(&history[cursor]) => Some(cursor),
        None => history
            .iter()
            .enumerate()
            .take(cursor + 1)
            .rev()
            .find_map(|(index, id)| valid.contains(id).then_some(index)),
    }?;
    history
        .iter()
        .take(target + 1)
        .filter(|id| valid.contains(id))
        .count()
        .checked_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::SeedableRng;
    use rand::rngs::StdRng;
    use std::path::PathBuf;

    fn track(name: &str) -> Track {
        Track {
            absolute_path: PathBuf::from(format!("/music/{name}.flac")),
            relative_path: PathBuf::from(format!("{name}.flac")),
            artist: None,
            title: name.into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: None,
        }
    }

    #[test]
    fn shuffle_visits_every_item_once_and_previous_replays_history() {
        let mut rng = StdRng::seed_from_u64(7);
        let mut queue = Queue::default();
        queue.append(
            vec![track("a"), track("b"), track("c"), track("d")],
            &mut rng,
        );
        queue.toggle_shuffle(&mut rng);
        queue.play_selected(&mut rng);
        let mut visited = vec![queue.current_id().unwrap()];
        for _ in 0..3 {
            let QueueAction::Load(id) = queue.next(AdvanceReason::Manual, &mut rng) else {
                panic!("shuffle ended early");
            };
            visited.push(id);
        }
        assert_eq!(visited.iter().copied().collect::<HashSet<_>>().len(), 4);
        assert_eq!(
            queue.next(AdvanceReason::Manual, &mut rng),
            QueueAction::Stop
        );
        assert_eq!(
            queue.previous(),
            QueueAction::Load(*visited.last().unwrap())
        );
    }

    #[test]
    fn repeat_track_only_affects_eof() {
        let mut rng = StdRng::seed_from_u64(1);
        let mut queue = Queue::default();
        queue.append(vec![track("a"), track("b")], &mut rng);
        let QueueAction::Load(first) = queue.play_selected(&mut rng) else {
            unreachable!()
        };
        queue.cycle_repeat();
        assert_eq!(
            queue.next(AdvanceReason::EndOfFile, &mut rng),
            QueueAction::Load(first)
        );
        assert_ne!(
            queue.next(AdvanceReason::Manual, &mut rng),
            QueueAction::Load(first)
        );
    }

    #[test]
    fn moving_items_does_not_change_current_identity() {
        let mut rng = StdRng::seed_from_u64(1);
        let mut queue = Queue::default();
        queue.append(vec![track("a"), track("b")], &mut rng);
        let QueueAction::Load(current) = queue.play_selected(&mut rng) else {
            unreachable!()
        };
        queue.move_selected(true);
        assert_eq!(queue.current_id(), Some(current));
        assert_eq!(queue.items()[1].id, current);
    }

    #[test]
    fn next_after_previous_walks_shuffle_history_forward() {
        let mut rng = StdRng::seed_from_u64(9);
        let mut queue = Queue::default();
        queue.append(vec![track("a"), track("b"), track("c")], &mut rng);
        queue.toggle_shuffle(&mut rng);
        queue.play_selected(&mut rng);
        queue.next(AdvanceReason::Manual, &mut rng);
        let QueueAction::Load(third) = queue.next(AdvanceReason::Manual, &mut rng) else {
            unreachable!()
        };
        queue.previous();
        assert_eq!(
            queue.next(AdvanceReason::Manual, &mut rng),
            QueueAction::Load(third)
        );
    }

    #[test]
    fn repeat_queue_starts_a_new_shuffle_cycle_without_immediate_repeat() {
        let mut rng = StdRng::seed_from_u64(3);
        let mut queue = Queue::default();
        queue.append(vec![track("a"), track("b")], &mut rng);
        queue.toggle_shuffle(&mut rng);
        queue.cycle_repeat();
        queue.cycle_repeat();
        queue.play_selected(&mut rng);
        queue.next(AdvanceReason::Manual, &mut rng);
        let last = queue.current_id().unwrap();
        let QueueAction::Load(first_of_next_cycle) = queue.next(AdvanceReason::Manual, &mut rng)
        else {
            unreachable!()
        };
        assert_ne!(first_of_next_cycle, last);
    }

    #[test]
    fn appended_shuffle_item_enters_the_current_remaining_set() {
        let mut rng = StdRng::seed_from_u64(4);
        let mut queue = Queue::default();
        queue.append(vec![track("a"), track("b")], &mut rng);
        queue.toggle_shuffle(&mut rng);
        queue.play_selected(&mut rng);
        queue.append(vec![track("new")], &mut rng);
        let new_id = queue.items().last().unwrap().id;
        assert!(queue.shuffle_remaining().contains(&new_id));
    }

    #[test]
    fn removing_current_shuffle_item_uses_forward_history() {
        let mut rng = StdRng::seed_from_u64(8);
        let mut queue = Queue::default();
        queue.append(vec![track("a"), track("b"), track("c")], &mut rng);
        queue.toggle_shuffle(&mut rng);
        queue.play_selected(&mut rng);
        queue.next(AdvanceReason::Manual, &mut rng);
        let QueueAction::Load(forward) = queue.next(AdvanceReason::Manual, &mut rng) else {
            unreachable!()
        };
        queue.previous();
        let current = queue.current_id().unwrap();
        let selected = queue
            .items()
            .iter()
            .position(|item| item.id == current)
            .unwrap();
        while queue.selected() < selected {
            queue.select_next();
        }
        assert_eq!(queue.remove_selected(&mut rng), QueueAction::Load(forward));
    }
}
