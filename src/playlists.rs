#[cfg(test)]
use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

#[cfg(test)]
use crate::cache::resolve_alias;
#[cfg(test)]
use crate::library::Track;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub tracks: Vec<PathBuf>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PlaylistCatalog {
    playlists: Vec<Playlist>,
}

#[cfg(test)]
#[derive(Clone, Debug, Default)]
pub struct PlaylistResolution {
    pub tracks: Vec<Track>,
    pub notices: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlaylistFile {
    version: u32,
    name: String,
    tracks: Vec<String>,
}

impl PlaylistCatalog {
    pub fn load(
        playlists_directory: &Path,
        legacy_directory: &Path,
        previous: &Self,
    ) -> (Self, Vec<String>) {
        let (directory, legacy) = if playlists_directory.is_dir() {
            (playlists_directory, false)
        } else if legacy_directory.is_dir() {
            (legacy_directory, true)
        } else {
            return (Self::default(), Vec::new());
        };
        let mut warnings = Vec::new();
        if legacy {
            warnings.push(format!(
                "using legacy playlists directory {}; rename it to {}",
                legacy_directory.display(),
                playlists_directory.display()
            ));
        }
        let mut paths = match fs::read_dir(directory) {
            Ok(entries) => entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|value| value == "json"))
                .collect::<Vec<_>>(),
            Err(error) => {
                warnings.push(format!("could not read {}: {error}", directory.display()));
                return (previous.clone(), warnings);
            }
        };
        paths.sort();
        let mut playlists = Vec::new();
        for path in paths {
            match load_one(&path) {
                Ok(playlist) => playlists.push(playlist),
                Err(error) => {
                    warnings.push(format!("{}: {error}", path.display()));
                    let id = playlist_id(&path);
                    if let Some(playlist) = previous.get(&id) {
                        playlists.push(playlist.clone());
                    }
                }
            }
        }
        (Self { playlists }, warnings)
    }

    pub fn ids(&self) -> Vec<String> {
        self.playlists
            .iter()
            .map(|playlist| playlist.id.clone())
            .collect()
    }

    pub fn get(&self, id: &str) -> Option<&Playlist> {
        self.playlists.iter().find(|playlist| playlist.id == id)
    }

    #[cfg(test)]
    pub fn resolve(
        &self,
        id: &str,
        root: &Path,
        tracks: &[Track],
        cache_path: Option<&Path>,
    ) -> Result<PlaylistResolution, String> {
        let playlist = self
            .get(id)
            .ok_or_else(|| format!("unknown playlist `{id}`"))?;
        let by_path: HashMap<&Path, &Track> = tracks
            .iter()
            .map(|track| (track.relative_path.as_path(), track))
            .collect();
        let mut resolution = PlaylistResolution::default();
        for relative in &playlist.tracks {
            if let Some(track) = by_path.get(relative.as_path()) {
                resolution.tracks.push((*track).clone());
                continue;
            }
            let moved = cache_path
                .and_then(|cache| resolve_alias(cache, root, relative))
                .and_then(|new_path| {
                    by_path
                        .get(new_path.as_path())
                        .map(|track| (new_path, (*track).clone()))
                });
            if let Some((new_path, track)) = moved {
                resolution.notices.push(format!(
                    "playlist {}: {} → {}",
                    playlist.name,
                    relative.display(),
                    new_path.display()
                ));
                resolution.tracks.push(track);
            } else {
                resolution.notices.push(format!(
                    "playlist {}: missing {}",
                    playlist.name,
                    relative.display()
                ));
            }
        }
        Ok(resolution)
    }
}

pub(crate) fn load_one(path: &Path) -> Result<Playlist, String> {
    let bytes = fs::read(path).map_err(|error| error.to_string())?;
    let mut deserializer = serde_json::Deserializer::from_slice(&bytes);
    if let Ok(document) = serde_json::from_slice::<crate::playlist_store::Document>(&bytes) {
        document.validate()?;
        return Ok(Playlist {
            id: playlist_id(path),
            name: document.name,
            tracks: document.entries.into_iter().map(|e| e.path).collect(),
        });
    }
    let file: PlaylistFile =
        serde_path_to_error::deserialize(&mut deserializer).map_err(|error| error.to_string())?;
    if file.version != 1 {
        return Err(format!("version: unsupported value {}", file.version));
    }
    if file.name.trim().is_empty() {
        return Err("name: cannot be empty".to_owned());
    }
    let mut tracks = Vec::with_capacity(file.tracks.len());
    for (index, value) in file.tracks.into_iter().enumerate() {
        let relative = PathBuf::from(value);
        if !valid_relative(&relative) {
            return Err(format!(
                "tracks[{index}]: must be a relative path inside the music root"
            ));
        }
        tracks.push(relative);
    }
    Ok(Playlist {
        id: playlist_id(path),
        name: file.name,
        tracks,
    })
}

fn playlist_id(path: &Path) -> String {
    path.file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_owned()
}

pub(crate) fn valid_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && !path.is_absolute()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_paths_order_and_duplicates() {
        let directory = tempfile::tempdir().unwrap();
        let playlists = directory.path().join("playlists");
        fs::create_dir(&playlists).unwrap();
        fs::write(
            playlists.join("night-drive.json"),
            r#"{"version":1,"name":"Night drive","tracks":["a.flac","a.flac"]}"#,
        )
        .unwrap();
        let (catalog, warnings) = PlaylistCatalog::load(
            &playlists,
            &directory.path().join("collections"),
            &Default::default(),
        );
        assert!(warnings.is_empty());
        assert_eq!(catalog.ids(), ["night-drive"]);
        assert_eq!(
            catalog.get("night-drive").unwrap().tracks,
            [PathBuf::from("a.flac"), PathBuf::from("a.flac")]
        );
    }

    #[test]
    fn uses_legacy_only_when_new_directory_is_absent() {
        let directory = tempfile::tempdir().unwrap();
        let playlists = directory.path().join("playlists");
        let legacy = directory.path().join("collections");
        fs::create_dir(&legacy).unwrap();
        fs::write(
            legacy.join("old.json"),
            r#"{"version":1,"name":"Old","tracks":[]}"#,
        )
        .unwrap();
        let (catalog, warnings) = PlaylistCatalog::load(&playlists, &legacy, &Default::default());
        assert_eq!(catalog.ids(), ["old"]);
        assert_eq!(warnings.len(), 1);
        fs::create_dir(&playlists).unwrap();
        let (catalog, _) = PlaylistCatalog::load(&playlists, &legacy, &catalog);
        assert!(catalog.ids().is_empty());
    }

    #[test]
    fn invalid_edit_keeps_last_known_good() {
        let directory = tempfile::tempdir().unwrap();
        let playlists = directory.path().join("playlists");
        fs::create_dir(&playlists).unwrap();
        let path = playlists.join("saved.json");
        fs::write(&path, r#"{"version":1,"name":"Saved","tracks":[]}"#).unwrap();
        let (catalog, _) =
            PlaylistCatalog::load(&playlists, Path::new("unused"), &Default::default());
        fs::write(&path, "{").unwrap();
        let (reloaded, warnings) = PlaylistCatalog::load(&playlists, Path::new("unused"), &catalog);
        assert_eq!(reloaded.ids(), ["saved"]);
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn resolution_is_stable_when_catalog_indices_change() {
        let directory = tempfile::tempdir().unwrap();
        let playlists = directory.path().join("playlists");
        fs::create_dir(&playlists).unwrap();
        fs::write(
            playlists.join("ordered.json"),
            r#"{"version":1,"name":"Ordered","tracks":["b.flac","a.flac","b.flac","missing.flac"]}"#,
        )
        .unwrap();
        let (catalog, _) =
            PlaylistCatalog::load(&playlists, Path::new("unused"), &Default::default());
        let make_track = |relative: &str| Track {
            absolute_path: directory.path().join(relative),
            relative_path: relative.into(),
            artist: None,
            title: relative.into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: None,
        };
        let tracks = vec![make_track("b.flac"), make_track("a.flac")];
        let resolved = catalog
            .resolve("ordered", directory.path(), &tracks, None)
            .unwrap();
        assert_eq!(
            resolved
                .tracks
                .iter()
                .map(|track| track.relative_path.as_path())
                .collect::<Vec<_>>(),
            [
                Path::new("b.flac"),
                Path::new("a.flac"),
                Path::new("b.flac")
            ]
        );
        assert_eq!(resolved.notices.len(), 1);
    }

    #[test]
    fn resolution_follows_cache_aliases_after_a_rename() {
        let directory = tempfile::tempdir().unwrap();
        let playlists = directory.path().join("playlists");
        let root = directory.path().join("music");
        let cache = directory.path().join("metadata.sqlite3");
        fs::create_dir(&playlists).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(
            playlists.join("renamed.json"),
            r#"{"version":1,"name":"Renamed","tracks":["old.flac"]}"#,
        )
        .unwrap();
        drop(crate::cache::MetadataCache::open(&cache, &root).unwrap());
        let connection = rusqlite::Connection::open(&cache).unwrap();
        connection
            .execute(
                "INSERT INTO aliases(root,old_path,new_path) VALUES(?1,?2,?3)",
                rusqlite::params![root.to_string_lossy(), "old.flac", "new.flac"],
            )
            .unwrap();
        let (catalog, _) =
            PlaylistCatalog::load(&playlists, Path::new("unused"), &Default::default());
        let track = Track {
            absolute_path: root.join("new.flac"),
            relative_path: "new.flac".into(),
            artist: None,
            title: "new".into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: None,
        };
        let resolved = catalog
            .resolve("renamed", &root, &[track], Some(&cache))
            .unwrap();
        assert_eq!(resolved.tracks[0].relative_path, Path::new("new.flac"));
        assert_eq!(resolved.notices.len(), 1);
    }
}
