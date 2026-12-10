use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::filter::Filter;
use crate::library::Track;
use crate::search::search_key;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortKey {
    Path,
    Artist,
    Title,
    Album,
    Length,
}

impl SortKey {
    pub fn next(self) -> Self {
        match self {
            Self::Path => Self::Artist,
            Self::Artist => Self::Title,
            Self::Title => Self::Album,
            Self::Album => Self::Length,
            Self::Length => Self::Path,
        }
    }

    pub fn previous(self) -> Self {
        match self {
            Self::Path => Self::Length,
            Self::Artist => Self::Path,
            Self::Title => Self::Artist,
            Self::Album => Self::Title,
            Self::Length => Self::Album,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Path => "Path",
            Self::Artist => "Artist",
            Self::Title => "Title",
            Self::Album => "Album",
            Self::Length => "Length",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    Ascending,
    Descending,
}

impl SortDirection {
    pub fn toggle(self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
        }
    }

    pub fn arrow(self) -> &'static str {
        match self {
            Self::Ascending => "↑",
            Self::Descending => "↓",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DirectoryId {
    Root,
    Relative(PathBuf),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirectoryView {
    id: DirectoryId,
    name: String,
    track_indices: Vec<usize>,
}

impl DirectoryView {
    pub fn id(&self) -> &DirectoryId {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn track_count(&self) -> usize {
        self.track_indices.len()
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DirectoryStats {
    pub directory_count: usize,
    pub track_reference_count: usize,
    /// Bytes reserved by directory `Vec<usize>` backing allocations only.
    pub track_reference_capacity_bytes: usize,
    pub max_depth: usize,
}

#[derive(Debug)]
struct SearchData {
    artist: Option<String>,
    title: String,
    album: Option<String>,
    path: String,
}

pub struct BrowserState {
    tracks: Vec<Track>,
    directories: Vec<DirectoryView>,
    directory_selected: usize,
    active_directory: usize,
    selected: usize,
    sort_key: SortKey,
    sort_direction: SortDirection,
    search_query: String,
    applied_query: String,
    search_editing: bool,
    view_indices: Vec<usize>,
    search_data: Vec<SearchData>,
    active_filter: Filter,
}

impl BrowserState {
    pub fn new(tracks: Vec<Track>) -> Self {
        let search_data = tracks.iter().map(SearchData::from_track).collect();
        let directories = build_directory_views(&tracks);
        let mut browser = Self {
            tracks,
            directories,
            directory_selected: 0,
            active_directory: 0,
            selected: 0,
            sort_key: SortKey::Path,
            sort_direction: SortDirection::Ascending,
            search_query: String::new(),
            applied_query: String::new(),
            search_editing: false,
            view_indices: Vec::new(),
            search_data,
            active_filter: Filter::default(),
        };
        let _ = browser.rebuild_view(None, 0);
        browser
    }

    pub fn active_directory(&self) -> Option<&DirectoryView> {
        self.directories.get(self.active_directory)
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    pub fn directories(&self) -> &[DirectoryView] {
        &self.directories
    }

    pub fn directory_selected(&self) -> usize {
        self.directory_selected
    }

    pub fn active_directory_index(&self) -> usize {
        self.active_directory
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn sort_key(&self) -> SortKey {
        self.sort_key
    }

    pub fn sort_direction(&self) -> SortDirection {
        self.sort_direction
    }

    pub fn search_query(&self) -> &str {
        &self.search_query
    }

    pub fn search_editing(&self) -> bool {
        self.search_editing
    }

    pub fn active_track_indices(&self) -> &[usize] {
        self.active_directory()
            .map_or(&[], |directory| directory.track_indices.as_slice())
    }

    pub fn visible_tracks(&self) -> impl Iterator<Item = &Track> {
        self.view_indices.iter().map(|index| &self.tracks[*index])
    }

    pub fn visible_indices(&self) -> &[usize] {
        &self.view_indices
    }

    pub fn stats(&self) -> DirectoryStats {
        directory_stats(&self.directories)
    }

    pub fn visible_track_count(&self) -> usize {
        self.view_indices.len()
    }

    pub fn active_total_count(&self) -> usize {
        self.active_track_indices().len()
    }

    pub fn selected_track_path(&self) -> Option<&PathBuf> {
        self.view_indices
            .get(self.selected)
            .and_then(|index| self.tracks.get(*index))
            .map(|track| &track.absolute_path)
    }

    pub fn sorted_directory_tracks(&self, directory_index: usize) -> Vec<Track> {
        let Some(directory) = self.directories.get(directory_index) else {
            return Vec::new();
        };
        let mut indices = directory.track_indices.clone();
        self.sort_indices(&mut indices);
        indices
            .into_iter()
            .filter_map(|index| self.tracks.get(index).cloned())
            .collect()
    }

    pub fn activate_selected_directory(&mut self) -> Result<(), String> {
        if self.directory_selected < self.directories.len() {
            self.active_directory = self.directory_selected;
            self.search_query.clear();
            self.applied_query.clear();
            self.search_editing = false;
            self.rebuild_view(None, 0)?;
        }
        Ok(())
    }

    pub fn select_next_directory(&mut self) {
        if !self.directories.is_empty() {
            self.directory_selected = (self.directory_selected + 1).min(self.directories.len() - 1);
        }
    }

    pub fn select_previous_directory(&mut self) {
        self.directory_selected = self.directory_selected.saturating_sub(1);
    }

    pub fn select_next_track(&mut self) {
        if !self.view_indices.is_empty() {
            self.selected = (self.selected + 1).min(self.view_indices.len() - 1);
        }
    }

    pub fn select_previous_track(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    pub fn set_directory_cursor(&mut self, index: usize) {
        self.directory_selected = index.min(self.directories.len().saturating_sub(1));
    }

    pub fn set_track_cursor(&mut self, index: usize) {
        self.selected = index.min(self.view_indices.len().saturating_sub(1));
    }

    pub fn restore_directory_cursors(&mut self, active: usize, cursor: usize) {
        self.active_directory = active.min(self.directories.len().saturating_sub(1));
        self.directory_selected = cursor.min(self.directories.len().saturating_sub(1));
    }

    pub fn set_sort(&mut self, key: SortKey) -> Result<(), String> {
        self.sort_key = key;
        self.rebuild_preserving_selection()
    }

    pub fn set_sort_direction(&mut self, direction: SortDirection) -> Result<(), String> {
        self.sort_direction = direction;
        self.rebuild_preserving_selection()
    }

    pub fn toggle_sort_direction(&mut self) -> Result<(), String> {
        self.set_sort_direction(self.sort_direction.toggle())
    }

    pub fn set_preferences(
        &mut self,
        key: SortKey,
        direction: SortDirection,
    ) -> Result<(), String> {
        self.sort_key = key;
        self.sort_direction = direction;
        self.rebuild_preserving_selection()
    }

    pub fn start_filter(&mut self) {
        self.search_editing = true;
    }

    pub fn set_filter(&mut self, query: String, editing: bool) -> Result<(), String> {
        if !editing {
            Filter::parse(&query)?;
            self.applied_query = query.clone();
        }
        self.search_query = query;
        self.search_editing = editing;
        self.rebuild_preserving_selection()
    }

    pub fn push_filter(&mut self, character: char) -> Result<(), String> {
        self.search_query.push(character);
        self.rebuild_preserving_selection()
    }

    pub fn pop_filter(&mut self) -> Result<(), String> {
        self.search_query.pop();
        self.rebuild_preserving_selection()
    }

    pub fn commit_filter(&mut self) {
        if Filter::parse(&self.search_query).is_err() {
            return;
        }
        self.applied_query = self.search_query.clone();
        self.search_editing = false;
    }

    pub fn cancel_filter(&mut self) -> Result<(), String> {
        self.search_query = self.applied_query.clone();
        self.search_editing = false;
        self.rebuild_preserving_selection()
    }
    pub fn filter_is_valid(&self) -> bool {
        Filter::parse(&self.search_query).is_ok()
    }
    pub fn clear_filter(&mut self) -> Result<(), String> {
        self.applied_query.clear();
        self.search_query.clear();
        self.search_editing = false;
        self.rebuild_preserving_selection()
    }

    pub fn rebuild_preserving_selection(&mut self) -> Result<(), String> {
        let selected_path = self.selected_track_path().cloned();
        let fallback_index = self.selected;
        self.rebuild_view(selected_path.as_deref(), fallback_index)
    }

    pub fn replace_catalog(&mut self, tracks: Vec<Track>) -> Result<(), String> {
        let active_id = self.active_directory().map(|view| view.id.clone());
        let cursor_id = self
            .directories
            .get(self.directory_selected)
            .map(|view| view.id.clone());
        let selected_path = self.selected_track_path().cloned();
        let fallback_index = self.selected;

        self.tracks = tracks;
        self.search_data = self.tracks.iter().map(SearchData::from_track).collect();
        self.directories = build_directory_views(&self.tracks);
        self.active_directory = active_id
            .as_ref()
            .and_then(|id| self.directories.iter().position(|view| &view.id == id))
            .unwrap_or(0);
        self.directory_selected = cursor_id
            .as_ref()
            .and_then(|id| self.directories.iter().position(|view| &view.id == id))
            .unwrap_or(self.active_directory);
        self.rebuild_view(selected_path.as_deref(), fallback_index)
    }

    pub fn rebuild_view(
        &mut self,
        selected_path: Option<&Path>,
        fallback_index: usize,
    ) -> Result<(), String> {
        let filter_error = match Filter::parse(&self.search_query) {
            Ok(filter) => {
                self.active_filter = filter;
                None
            }
            Err(error) => Some(error),
        };
        let mut indices: Vec<_> = self
            .active_track_indices()
            .iter()
            .copied()
            .filter(|index| {
                self.search_data.get(*index).is_some_and(|data| {
                    self.active_filter.matches_normalized(
                        data.artist.as_deref().unwrap_or(""),
                        data.album.as_deref().unwrap_or(""),
                        &data.path,
                        &data.title,
                    )
                })
            })
            .collect();
        self.sort_indices(&mut indices);
        self.view_indices = indices;
        self.selected = selected_path
            .and_then(|path| {
                self.view_indices.iter().position(|index| {
                    self.tracks
                        .get(*index)
                        .is_some_and(|track| track.absolute_path == path)
                })
            })
            .unwrap_or_else(|| fallback_index.min(self.view_indices.len().saturating_sub(1)));
        debug_assert!(
            self.view_indices
                .iter()
                .all(|index| *index < self.tracks.len())
        );
        filter_error.map_or(Ok(()), Err)
    }

    fn sort_indices(&self, indices: &mut [usize]) {
        indices.sort_by(|left, right| {
            compare_tracks(
                &self.tracks[*left],
                &self.tracks[*right],
                &self.search_data[*left],
                &self.search_data[*right],
                self.sort_key,
                self.sort_direction,
            )
        });
    }
}

pub fn directory_stats(directories: &[DirectoryView]) -> DirectoryStats {
    DirectoryStats {
        directory_count: directories.len(),
        track_reference_count: directories
            .iter()
            .map(|directory| directory.track_indices.len())
            .sum(),
        track_reference_capacity_bytes: directories
            .iter()
            .map(|directory| directory.track_indices.capacity() * std::mem::size_of::<usize>())
            .sum(),
        max_depth: directories
            .iter()
            .map(|directory| match &directory.id {
                DirectoryId::Root => 0,
                DirectoryId::Relative(path) => path.components().count(),
            })
            .max()
            .unwrap_or(0),
    }
}

pub fn build_directory_views(tracks: &[Track]) -> Vec<DirectoryView> {
    let mut directories: BTreeMap<String, (PathBuf, String, Vec<usize>)> = BTreeMap::new();
    for (index, track) in tracks.iter().enumerate() {
        let Some(parent) = track.relative_path.parent() else {
            continue;
        };
        let mut directory = PathBuf::new();
        for component in parent.components() {
            directory.push(component.as_os_str());
            let Some(path) = directory.to_str() else {
                continue;
            };
            let depth = directory.components().count().saturating_sub(1);
            let leaf = directory
                .file_name()
                .and_then(OsStr::to_str)
                .unwrap_or(path);
            let name = format!("{}{}", "  ".repeat(depth), leaf);
            directories
                .entry(path.to_owned())
                .or_insert_with(|| (directory.clone(), name, Vec::new()))
                .2
                .push(index);
        }
    }
    let mut views = vec![DirectoryView {
        id: DirectoryId::Root,
        name: "All music".to_owned(),
        track_indices: (0..tracks.len()).collect(),
    }];
    views.extend(
        directories
            .into_iter()
            .map(|(_, (directory, name, track_indices))| DirectoryView {
                id: DirectoryId::Relative(directory),
                name,
                track_indices,
            }),
    );
    views
}

impl SearchData {
    fn from_track(track: &Track) -> Self {
        Self {
            artist: track.artist.as_deref().map(search_key),
            title: search_key(&track.title),
            album: track.album.as_deref().map(search_key),
            path: search_key(&track.relative_path.to_string_lossy()),
        }
    }
}

fn compare_tracks(
    left: &Track,
    right: &Track,
    left_search: &SearchData,
    right_search: &SearchData,
    key: SortKey,
    direction: SortDirection,
) -> Ordering {
    let ordering = match key {
        SortKey::Path => direction.apply(left.relative_path.cmp(&right.relative_path)),
        SortKey::Artist => compare_optional_text(
            left_search.artist.as_deref(),
            right_search.artist.as_deref(),
            direction,
        ),
        SortKey::Title => direction.apply(left_search.title.cmp(&right_search.title)),
        SortKey::Album => compare_optional_text(
            left_search.album.as_deref(),
            right_search.album.as_deref(),
            direction,
        ),
        SortKey::Length => compare_optional(left.duration, right.duration, direction),
    };
    ordering.then_with(|| left.relative_path.cmp(&right.relative_path))
}

fn compare_optional_text(
    left: Option<&str>,
    right: Option<&str>,
    direction: SortDirection,
) -> Ordering {
    compare_optional(left, right, direction)
}

fn compare_optional<T: Ord>(
    left: Option<T>,
    right: Option<T>,
    direction: SortDirection,
) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => direction.apply(left.cmp(&right)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

impl SortDirection {
    fn apply(self, ordering: Ordering) -> Ordering {
        match self {
            Self::Ascending => ordering,
            Self::Descending => ordering.reverse(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(path: &str) -> Track {
        Track {
            absolute_path: PathBuf::from("/music").join(path),
            relative_path: path.into(),
            artist: None,
            title: path.into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: None,
        }
    }

    #[test]
    fn directories_are_recursive_and_only_come_from_audio_tracks() {
        let tracks = vec![track("Ambient/Biosphere/song.flac")];
        let views = build_directory_views(&tracks);
        assert_eq!(views.len(), 3);
        assert_eq!(views[0].track_indices, [0]);
        assert_eq!(views[1].track_indices, [0]);
        assert_eq!(views[2].track_indices, [0]);
    }

    #[test]
    fn catalog_replacement_preserves_directory_and_track_by_identity() {
        let mut browser = BrowserState::new(vec![track("A/one.flac"), track("B/two.flac")]);
        browser.restore_directory_cursors(2, 2);
        browser.rebuild_view(None, 0).unwrap();
        browser
            .replace_catalog(vec![track("AA/new.flac"), track("B/two.flac")])
            .unwrap();
        assert!(matches!(
            browser.active_directory().map(DirectoryView::id),
            Some(DirectoryId::Relative(path)) if path == Path::new("B")
        ));
        assert_eq!(
            browser.visible_tracks().next().unwrap().relative_path,
            Path::new("B/two.flac")
        );
    }

    #[test]
    fn cursor_setters_clamp_to_current_views() {
        let mut browser = BrowserState::new(vec![track("A/one.flac")]);
        browser.set_directory_cursor(usize::MAX);
        browser.set_track_cursor(usize::MAX);
        assert_eq!(
            browser.directory_selected(),
            browser.directories().len() - 1
        );
        assert_eq!(browser.selected(), browser.visible_track_count() - 1);

        browser.replace_catalog(Vec::new()).unwrap();
        assert_eq!(browser.directory_selected(), 0);
        assert_eq!(browser.active_directory_index(), 0);
        assert_eq!(browser.selected(), 0);
        assert!(browser.visible_indices().is_empty());
    }

    #[test]
    fn directory_stats_measure_depth_and_index_capacity() {
        let path = (0..32)
            .map(|depth| format!("d{depth:02}"))
            .chain(std::iter::once("song.flac".into()))
            .collect::<PathBuf>();
        let views = build_directory_views(&[track(path.to_str().unwrap())]);
        let stats = directory_stats(&views);
        assert_eq!(stats.directory_count, 33);
        assert_eq!(stats.track_reference_count, 33);
        assert_eq!(stats.max_depth, 32);
        assert_eq!(
            stats.track_reference_capacity_bytes,
            views
                .iter()
                .map(|view| view.track_indices.capacity() * std::mem::size_of::<usize>())
                .sum::<usize>()
        );
        assert!(
            stats.track_reference_capacity_bytes
                >= stats.track_reference_count * std::mem::size_of::<usize>()
        );
    }
}
