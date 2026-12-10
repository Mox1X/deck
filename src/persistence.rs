use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::app::{Focus, SortDirection, SortKey};
use crate::queue::{QueueItemId, RepeatMode};
use crate::theme::{InterfaceConfig, ThemeConfig};

const VERSION: u32 = 10;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub version: u32,
    pub last_directory: Option<PathBuf>,
    pub volume: f64,
    pub sort_key: SortKey,
    pub sort_direction: SortDirection,
    pub keys: BTreeMap<String, Vec<String>>,
    pub theme: ThemeConfig,
    pub interface: InterfaceConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: VERSION,
            last_directory: None,
            volume: 100.0,
            sort_key: SortKey::Path,
            sort_direction: SortDirection::Ascending,
            keys: BTreeMap::new(),
            theme: ThemeConfig::default(),
            interface: InterfaceConfig::default(),
        }
    }
}

impl Config {
    pub fn normalize(&mut self) {
        if !self.volume.is_finite() {
            self.volume = 100.0;
        }
        self.volume = self.volume.clamp(0.0, 100.0);
        self.version = VERSION;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct FileIdentity {
    device: u64,
    inode: u64,
    length: u64,
    modified_seconds: i64,
    modified_nanoseconds: i64,
}

impl FileIdentity {
    pub fn from_path(path: &Path) -> Option<Self> {
        let metadata = fs::metadata(path).ok()?;
        Some(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            length: metadata.len(),
            modified_seconds: metadata.mtime(),
            modified_nanoseconds: metadata.mtime_nsec(),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DirectoryIdentity {
    device: u64,
    inode: u64,
}

impl DirectoryIdentity {
    pub fn from_path(path: &Path) -> Option<Self> {
        let metadata = fs::metadata(path).ok()?;
        metadata.is_dir().then_some(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TrackRef {
    pub relative_path: PathBuf,
    pub identity: Option<FileIdentity>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DirectoryRef {
    #[serde(rename = "root", alias = "all_music")]
    Root,
    Directory {
        relative_path: PathBuf,
        identity: Option<DirectoryIdentity>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QueueState {
    pub tracks: Vec<TrackRef>,
    pub item_ids: Vec<QueueItemId>,
    pub current: usize,
    pub current_id: Option<QueueItemId>,
    pub finished: bool,
    pub selected: usize,
    pub repeat: RepeatMode,
    pub shuffle: bool,
    pub history: Vec<QueueItemId>,
    pub history_cursor: Option<usize>,
    pub shuffle_remaining: Vec<QueueItemId>,
    pub next_id: u64,
    pub position_seconds: Option<f64>,
}

impl Default for QueueState {
    fn default() -> Self {
        Self {
            tracks: Vec::new(),
            item_ids: Vec::new(),
            current: usize::MAX,
            current_id: None,
            finished: false,
            selected: 0,
            repeat: RepeatMode::Off,
            shuffle: false,
            history: Vec::new(),
            history_cursor: None,
            shuffle_remaining: Vec::new(),
            next_id: 0,
            position_seconds: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SinglePlayback {
    pub track: TrackRef,
    pub position: Option<f64>,
    #[serde(default)]
    pub stopped: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RootState {
    pub root: PathBuf,
    #[serde(alias = "active_library")]
    pub active_directory: DirectoryRef,
    #[serde(alias = "library_cursor")]
    pub directory_cursor: DirectoryRef,
    pub track_cursor: Option<TrackRef>,
    pub track_cursor_index: usize,
    pub focus: Focus,
    pub queue: Option<QueueState>,
    #[serde(default)]
    pub playlist_binding: Option<crate::playlist_store::Binding>,
    #[serde(default)]
    pub single_playback: Option<SinglePlayback>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct StateFile {
    version: u32,
    roots: Vec<RootState>,
}

#[derive(Clone, Debug)]
pub struct Paths {
    pub config_directory: PathBuf,
    pub config: PathBuf,
    pub state: PathBuf,
    pub cache: PathBuf,
    pub playlists: PathBuf,
    pub legacy_collections: PathBuf,
}

impl Paths {
    pub fn discover() -> Result<Self, String> {
        Self::from_values(
            env::var_os("HOME").map(PathBuf::from),
            env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
            env::var_os("XDG_STATE_HOME").map(PathBuf::from),
            env::var_os("XDG_CACHE_HOME").map(PathBuf::from),
        )
    }

    fn from_values(
        home: Option<PathBuf>,
        config_home: Option<PathBuf>,
        state_home: Option<PathBuf>,
        cache_home: Option<PathBuf>,
    ) -> Result<Self, String> {
        let config_base =
            absolute_xdg(config_home).or_else(|| home.as_ref().map(|p| p.join(".config")));
        let state_base =
            absolute_xdg(state_home).or_else(|| home.as_ref().map(|p| p.join(".local/state")));
        let cache_base =
            absolute_xdg(cache_home).or_else(|| home.as_ref().map(|p| p.join(".cache")));
        let config_base = config_base.ok_or_else(|| {
            "cannot locate config directory: HOME and XDG_CONFIG_HOME are unavailable".to_owned()
        })?;
        let state_base = state_base.ok_or_else(|| {
            "cannot locate state directory: HOME and XDG_STATE_HOME are unavailable".to_owned()
        })?;
        let cache_base = cache_base.ok_or_else(|| {
            "cannot locate cache directory: HOME and XDG_CACHE_HOME are unavailable".to_owned()
        })?;
        let config_directory = config_base.join("ormancy-deck");
        Ok(Self {
            config: config_directory.join("config.toml"),
            state: state_base.join("ormancy-deck/state.toml"),
            playlists: config_directory.join("playlists"),
            legacy_collections: config_directory.join("collections"),
            cache: cache_base.join("ormancy-deck/metadata.sqlite3"),
            config_directory,
        })
    }
}

fn absolute_xdg(path: Option<PathBuf>) -> Option<PathBuf> {
    path.filter(|path| path.is_absolute())
}

pub struct Persistence {
    paths: Option<Paths>,
    pub config: Config,
    states: StateFile,
    warnings: Vec<String>,
}

impl Persistence {
    #[cfg(test)]
    pub(crate) fn isolated() -> Self {
        Self {
            paths: None,
            config: Config::default(),
            states: StateFile::default(),
            warnings: Vec::new(),
        }
    }
    pub fn paths(&self) -> Option<&Paths> {
        self.paths.as_ref()
    }
    pub fn load() -> Self {
        let paths = match Paths::discover() {
            Ok(paths) => Some(paths),
            Err(error) => {
                return Self {
                    paths: None,
                    config: Config::default(),
                    states: StateFile::default(),
                    warnings: vec![error],
                };
            }
        };
        let mut warnings = Vec::new();
        let mut config: Config = load_toml(
            paths.as_ref().unwrap().config.as_path(),
            "config",
            &mut warnings,
        )
        .unwrap_or_default();
        config.normalize();
        let mut states: StateFile = load_toml(
            paths.as_ref().unwrap().state.as_path(),
            "state",
            &mut warnings,
        )
        .unwrap_or_default();
        states.version = VERSION;
        Self {
            paths,
            config,
            states,
            warnings,
        }
    }

    pub fn take_warnings(&mut self) -> Vec<String> {
        std::mem::take(&mut self.warnings)
    }

    pub fn root_state(&self, root: &Path) -> Option<&RootState> {
        self.states.roots.iter().find(|state| state.root == root)
    }

    pub fn save_config(&mut self) -> Result<(), String> {
        self.config.normalize();
        let Some(paths) = &self.paths else {
            return Err("persistence directories are unavailable".to_owned());
        };
        write_toml(&paths.config, &self.config)
    }

    pub fn save_root_state(&mut self, state: RootState) -> Result<(), String> {
        if let Some(existing) = self
            .states
            .roots
            .iter_mut()
            .find(|existing| existing.root == state.root)
        {
            *existing = state;
        } else {
            self.states.roots.push(state);
        }
        self.states.version = VERSION;
        let Some(paths) = &self.paths else {
            return Err("persistence directories are unavailable".to_owned());
        };
        write_toml(&paths.state, &self.states)
    }
}

fn load_toml<T: for<'de> Deserialize<'de>>(
    path: &Path,
    label: &str,
    warnings: &mut Vec<String>,
) -> Option<T> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            warnings.push(format!(
                "could not read {label} {}: {error}",
                path.display()
            ));
            return None;
        }
    };
    match toml::from_str(&contents) {
        Ok(value) => Some(value),
        Err(error) => {
            warnings.push(format!(
                "could not parse {label} {}: {error}",
                path.display()
            ));
            None
        }
    }
}

fn write_toml<T: Serialize + serde::de::DeserializeOwned>(
    path: &Path,
    value: &T,
) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("invalid persistence path: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    let original = match fs::read(path) {
        Ok(contents) => Some(contents),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(format!(
                "cannot preserve original {}: {error}",
                path.display()
            ));
        }
    };
    if let Some(contents) = original
        && std::str::from_utf8(&contents)
            .ok()
            .and_then(|s| toml::from_str::<T>(s).ok())
            .is_none()
    {
        let mut backup = tempfile::Builder::new()
            .prefix("ormancy-recovery-")
            .suffix(".toml")
            .tempfile_in(parent)
            .map_err(|e| format!("cannot back up {}: {e}", path.display()))?;
        backup
            .write_all(&contents)
            .and_then(|()| backup.as_file().sync_all())
            .map_err(|e| format!("cannot back up {}: {e}", path.display()))?;
        backup
            .keep()
            .map_err(|e| format!("cannot keep backup: {e}"))?;
    }
    let contents = toml::to_string_pretty(value)
        .map_err(|error| format!("could not serialize {}: {error}", path.display()))?;
    let mut temporary = NamedTempFile::new_in(parent)
        .map_err(|error| format!("could not create temporary state file: {error}"))?;
    temporary
        .write_all(contents.as_bytes())
        .and_then(|()| temporary.flush())
        .and_then(|()| temporary.as_file().sync_all())
        .map_err(|error| format!("could not write {}: {error}", path.display()))?;
    temporary
        .persist(path)
        .map_err(|error| format!("could not replace {}: {}", path.display(), error.error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_xdg_paths_and_ignores_relative_overrides() {
        let paths = Paths::from_values(
            Some("/home/test".into()),
            Some("/config".into()),
            Some("relative".into()),
            Some("/cache".into()),
        )
        .unwrap();
        assert_eq!(
            paths.config,
            PathBuf::from("/config/ormancy-deck/config.toml")
        );
        assert_eq!(
            paths.state,
            PathBuf::from("/home/test/.local/state/ormancy-deck/state.toml")
        );
        assert_eq!(
            paths.cache,
            PathBuf::from("/cache/ormancy-deck/metadata.sqlite3")
        );
    }

    #[test]
    fn atomically_round_trips_config() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested/config.toml");
        let config = Config {
            volume: 42.5,
            last_directory: Some("/music".into()),
            ..Config::default()
        };
        write_toml(&path, &config).unwrap();
        let mut warnings = Vec::new();
        let loaded: Config = load_toml(&path, "config", &mut warnings).unwrap();
        assert_eq!(loaded.volume, 42.5);
        assert_eq!(loaded.last_directory, Some(PathBuf::from("/music")));
        assert!(warnings.is_empty());
    }

    #[test]
    fn malformed_toml_is_non_fatal() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.toml");
        fs::write(&path, "not = [valid").unwrap();
        let mut warnings = Vec::new();
        assert!(load_toml::<StateFile>(&path, "state", &mut warnings).is_none());
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn reads_legacy_library_and_facet_state_as_root_folder_state() {
        let state: RootState = serde_json::from_str(
            r#"{
                "root":"/music",
                "active_library":{"kind":"all_music"},
                "library_cursor":{"kind":"all_music"},
                "track_cursor":null,
                "track_cursor_index":0,
                "focus":"libraries",
                "facet":"artists",
                "queue":null
            }"#,
        )
        .unwrap();
        assert_eq!(state.active_directory, DirectoryRef::Root);
        assert_eq!(state.directory_cursor, DirectoryRef::Root);
        assert_eq!(state.focus, Focus::Folders);
    }

    #[test]
    fn round_trips_independent_root_sessions() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.toml");
        let state = |root: &str| RootState {
            playlist_binding: None,
            single_playback: None,
            root: root.into(),
            active_directory: DirectoryRef::Root,
            directory_cursor: DirectoryRef::Root,
            track_cursor: None,
            track_cursor_index: 0,
            focus: Focus::Tracks,
            queue: Some(QueueState {
                tracks: vec![TrackRef {
                    relative_path: "song.flac".into(),
                    identity: None,
                }],
                item_ids: vec![QueueItemId(7)],
                current: 0,
                current_id: Some(QueueItemId(7)),
                selected: 0,
                next_id: 8,
                ..QueueState::default()
            }),
        };
        let file = StateFile {
            version: VERSION,
            roots: vec![state("/music/one"), state("/music/two")],
        };
        write_toml(&path, &file).unwrap();
        let mut warnings = Vec::new();
        let loaded: StateFile = load_toml(&path, "state", &mut warnings).unwrap();
        assert_eq!(loaded.roots.len(), 2);
        assert_eq!(loaded.roots[1].root, PathBuf::from("/music/two"));
        assert_eq!(
            loaded.roots[0].queue.as_ref().unwrap().current_id,
            Some(QueueItemId(7))
        );
        assert!(warnings.is_empty());
    }
    #[test]
    fn replacing_malformed_config_keeps_original_bytes_in_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let bad = b"volume = 'wrong type'";
        fs::write(&path, bad).unwrap();
        write_toml(&path, &Config::default()).unwrap();
        let backups: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p != &path)
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read(&backups[0]).unwrap(), bad);
    }
    #[test]
    fn unreadable_original_is_not_replaced_with_defaults() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, b"unreadable original").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o0)).unwrap();
        let result = write_toml(&path, &Config::default());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"unreadable original");
    }
}
