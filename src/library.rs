use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use lofty::config::ParseOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey};
use walkdir::WalkDir;

use crate::cache::{CachedMetadata, FileStamp, MetadataCache};

const AUDIO_EXTENSIONS: &[&str] = &["mp3", "flac", "ogg", "opus", "m4a", "aac", "wav"];

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Track {
    pub absolute_path: PathBuf,
    pub relative_path: PathBuf,
    pub artist: Option<String>,
    pub title: String,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub compilation: bool,
    pub disc_number: Option<u32>,
    pub track_number: Option<u32>,
    pub duration: Option<Duration>,
}

#[derive(Debug, Default)]
pub struct ScanResult {
    pub partial: bool,
    pub root: PathBuf,
    pub tracks: Vec<Track>,
    pub warnings: Vec<String>,
}

#[cfg(test)]
pub fn scan(root: &Path) -> Result<ScanResult, String> {
    scan_with_progress(root, |_, _| {})
}

pub fn scan_with_progress(
    root: &Path,
    progress: impl FnMut(usize, &Path),
) -> Result<ScanResult, String> {
    let root = validate_root(root)?;

    scan_from(&root, &root, None, progress)
}

pub fn scan_cached_with_progress(
    root: &Path,
    cache_path: &Path,
    progress: impl FnMut(usize, &Path),
) -> Result<ScanResult, String> {
    let root = validate_root(root)?;
    match MetadataCache::open(cache_path, &root) {
        Ok(cache) => scan_from(&root, &root, Some(cache), progress),
        Err(error) => {
            let mut result = scan_from(&root, &root, None, progress)?;
            result
                .warnings
                .push(format!("metadata cache unavailable: {error}"));
            Ok(result)
        }
    }
}

#[cfg(test)]
pub fn scan_branch(root: &Path, directory: &Path) -> Result<ScanResult, String> {
    scan_branch_with_progress(root, directory, |_, _| {})
}

pub fn scan_branch_with_progress(
    root: &Path,
    directory: &Path,
    progress: impl FnMut(usize, &Path),
) -> Result<ScanResult, String> {
    let root = validate_root(root)?;
    let branch = root.join(directory);
    if matches!(std::fs::metadata(&branch), Err(ref e) if e.kind() == std::io::ErrorKind::NotFound)
    {
        return Ok(ScanResult {
            root,
            ..ScanResult::default()
        });
    }
    if !branch.is_dir() {
        return Err(format!("{} is not a directory", branch.display()));
    }

    scan_from(&root, &branch, None, progress)
}

fn validate_root(root: &Path) -> Result<PathBuf, String> {
    let root = root
        .canonicalize()
        .map_err(|error| format!("cannot access {}: {error}", root.display()))?;
    if !root.is_dir() {
        return Err(format!("{} is not a directory", root.display()));
    }
    Ok(root)
}

fn scan_from(
    root: &Path,
    scan_root: &Path,
    mut cache: Option<MetadataCache>,
    mut progress: impl FnMut(usize, &Path),
) -> Result<ScanResult, String> {
    let mut result = ScanResult {
        root: root.to_path_buf(),
        ..ScanResult::default()
    };
    for entry in WalkDir::new(scan_root).follow_links(false).into_iter() {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                result.partial = true;
                result.warnings.push(error.to_string());
                continue;
            }
        };

        if !entry.file_type().is_file() || !is_audio(entry.path()) {
            continue;
        }

        let Ok(relative_path) = entry.path().strip_prefix(root) else {
            continue;
        };
        if entry.path().to_str().is_none() || relative_path.to_str().is_none() {
            result
                .warnings
                .push(format!("skipped non-UTF-8 path: {:?}", relative_path));
            continue;
        }

        let fallback_title = entry
            .path()
            .file_stem()
            .and_then(OsStr::to_str)
            .unwrap_or_default()
            .to_owned();
        let stamp = entry
            .metadata()
            .ok()
            .map(|value| FileStamp::from_metadata(&value));
        let cached = match (&mut cache, stamp) {
            (Some(cache), Some(stamp)) => cache.lookup(relative_path, stamp).unwrap_or(None),
            _ => None,
        };
        let mut cache_metadata = false;
        let metadata = match cached.map(TrackMetadata::from) {
            Some(metadata) => metadata,
            None => match read_metadata(entry.path(), &fallback_title) {
                Ok(metadata) => {
                    cache_metadata = true;
                    metadata
                }
                Err(error) => {
                    result.warnings.push(format!(
                        "could not read metadata for {}: {error}",
                        relative_path.display()
                    ));
                    TrackMetadata::fallback(fallback_title)
                }
            },
        };
        if cache_metadata
            && let (Some(cache), Some(stamp)) = (&mut cache, stamp)
            && let Err(error) = cache.store(relative_path, stamp, &CachedMetadata::from(&metadata))
        {
            result
                .warnings
                .push(format!("metadata cache write failed: {error}"));
        }
        result.tracks.push(Track {
            absolute_path: entry.path().to_path_buf(),
            relative_path: relative_path.to_path_buf(),
            artist: metadata.artist,
            title: metadata.title,
            album: metadata.album,
            album_artist: metadata.album_artist,
            compilation: metadata.compilation,
            disc_number: metadata.disc_number,
            track_number: metadata.track_number,
            duration: metadata.duration,
        });
        progress(result.tracks.len(), relative_path);
    }

    result
        .tracks
        .sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    if let Some(cache) = cache
        && let Err(error) = cache.finish()
    {
        result
            .warnings
            .push(format!("metadata cache cleanup failed: {error}"));
    }
    Ok(result)
}

#[derive(Clone)]
struct TrackMetadata {
    artist: Option<String>,
    title: String,
    album: Option<String>,
    album_artist: Option<String>,
    compilation: bool,
    disc_number: Option<u32>,
    track_number: Option<u32>,
    duration: Option<Duration>,
}

impl TrackMetadata {
    fn fallback(title: String) -> Self {
        Self {
            artist: None,
            title,
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: None,
        }
    }
}

impl From<CachedMetadata> for TrackMetadata {
    fn from(value: CachedMetadata) -> Self {
        Self {
            artist: value.artist,
            title: value.title,
            album: value.album,
            album_artist: value.album_artist,
            compilation: value.compilation,
            disc_number: value.disc_number,
            track_number: value.track_number,
            duration: value.duration,
        }
    }
}

impl From<&TrackMetadata> for CachedMetadata {
    fn from(value: &TrackMetadata) -> Self {
        Self {
            artist: value.artist.clone(),
            title: value.title.clone(),
            album: value.album.clone(),
            album_artist: value.album_artist.clone(),
            compilation: value.compilation,
            disc_number: value.disc_number,
            track_number: value.track_number,
            duration: value.duration,
        }
    }
}

fn read_metadata(path: &Path, fallback_title: &str) -> Result<TrackMetadata, String> {
    let options = ParseOptions::new().read_cover_art(false);
    let tagged_file = Probe::open(path)
        .and_then(|probe| probe.options(options).read())
        .map_err(|error| error.to_string())?;
    let tag = tagged_file
        .primary_tag()
        .or_else(|| tagged_file.first_tag());
    let artist = tag.and_then(|tag| non_empty(tag.artist().as_deref()));
    let title = tag
        .and_then(|tag| non_empty(tag.title().as_deref()))
        .unwrap_or_else(|| fallback_title.to_owned());
    let album = tag.and_then(|tag| non_empty(tag.album().as_deref()));
    let album_artist = tag.and_then(|tag| non_empty(tag.get_string(ItemKey::AlbumArtist)));
    let compilation = tag
        .and_then(|tag| tag.get_string(ItemKey::FlagCompilation))
        .is_some_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes"
            )
        });
    let disc_number = tag.and_then(Accessor::disk);
    let track_number = tag.and_then(Accessor::track);
    let duration = tagged_file.properties().duration();

    Ok(TrackMetadata {
        artist,
        title,
        album,
        album_artist,
        compilation,
        disc_number,
        track_number,
        duration: (duration > Duration::ZERO).then_some(duration),
    })
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| {
            AUDIO_EXTENSIONS
                .iter()
                .any(|candidate| extension.eq_ignore_ascii_case(candidate))
        })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn recursively_finds_audio_and_sorts_by_relative_path() {
        let dir = tempdir().unwrap();
        fs::create_dir(dir.path().join("Vibe")).unwrap();
        fs::create_dir(dir.path().join("Work")).unwrap();
        fs::write(dir.path().join("Work/b.FLAC"), []).unwrap();
        fs::write(dir.path().join("Vibe/a.mp3"), []).unwrap();
        fs::write(dir.path().join("cover.jpg"), []).unwrap();

        let result = scan(dir.path()).unwrap();
        let paths: Vec<_> = result
            .tracks
            .iter()
            .map(|track| track.relative_path.to_string_lossy().into_owned())
            .collect();
        assert_eq!(paths, ["Vibe/a.mp3", "Work/b.FLAC"]);
        assert_eq!(result.tracks[0].title, "a");
        assert_eq!(result.tracks[0].artist, None);
        assert_eq!(result.tracks[0].album, None);
        assert_eq!(result.tracks[0].duration, None);
    }

    #[test]
    fn scans_only_the_requested_top_level_branch() {
        let dir = tempdir().unwrap();
        fs::create_dir_all(dir.path().join("A/nested")).unwrap();
        fs::create_dir(dir.path().join("B")).unwrap();
        fs::write(dir.path().join("A/nested/a.mp3"), []).unwrap();
        fs::write(dir.path().join("B/b.mp3"), []).unwrap();

        let result = scan_branch(dir.path(), Path::new("A")).unwrap();
        assert_eq!(result.tracks.len(), 1);
        assert_eq!(
            result.tracks[0].relative_path,
            PathBuf::from("A/nested/a.mp3")
        );

        fs::remove_dir_all(dir.path().join("A")).unwrap();
        let missing = scan_branch(dir.path(), Path::new("A")).unwrap();
        assert!(missing.tracks.is_empty());
    }

    #[test]
    fn reads_duration_without_requiring_tags() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("silence.wav");
        fs::write(&path, silent_wav(8_000, 1)).unwrap();

        let result = scan(dir.path()).unwrap();
        assert_eq!(result.tracks.len(), 1);
        assert_eq!(result.tracks[0].title, "silence");
        assert_eq!(result.tracks[0].duration, Some(Duration::from_secs(1)));
        assert!(result.warnings.is_empty());
    }

    #[test]
    fn reads_artist_title_and_album_tags() {
        use lofty::config::WriteOptions;
        use lofty::tag::{Tag, TagExt, TagType};

        let dir = tempdir().unwrap();
        let path = dir.path().join("fallback.wav");
        fs::write(&path, silent_wav(8_000, 1)).unwrap();
        let mut tag = Tag::new(TagType::RiffInfo);
        tag.set_artist("Test Artist".into());
        tag.set_title("Test Title".into());
        tag.set_album("Test Album".into());
        tag.save_to_path(&path, WriteOptions::default()).unwrap();

        let result = scan(dir.path()).unwrap();
        assert_eq!(result.tracks[0].artist.as_deref(), Some("Test Artist"));
        assert_eq!(result.tracks[0].title, "Test Title");
        assert_eq!(result.tracks[0].album.as_deref(), Some("Test Album"));
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_symlinks() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let outside = tempdir().unwrap();
        fs::write(outside.path().join("outside.mp3"), []).unwrap();
        symlink(outside.path(), dir.path().join("linked")).unwrap();
        symlink(
            outside.path().join("outside.mp3"),
            dir.path().join("linked.mp3"),
        )
        .unwrap();

        assert!(scan(dir.path()).unwrap().tracks.is_empty());
    }

    #[test]
    fn rejects_a_file_as_root() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("song.mp3");
        fs::write(&file, []).unwrap();
        assert!(scan(&file).unwrap_err().contains("not a directory"));
    }

    #[test]
    fn metadata_read_failures_are_not_cached() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("incomplete.mp3"), b"not an mp3").unwrap();
        let cache_path = dir.path().join("metadata.sqlite3");
        let first = scan_cached_with_progress(dir.path(), &cache_path, |_, _| {}).unwrap();
        let second = scan_cached_with_progress(dir.path(), &cache_path, |_, _| {}).unwrap();
        assert!(
            first
                .warnings
                .iter()
                .any(|warning| warning.contains("could not read metadata"))
        );
        assert!(
            second
                .warnings
                .iter()
                .any(|warning| warning.contains("could not read metadata"))
        );
        let connection = rusqlite::Connection::open(cache_path).unwrap();
        let cached: i64 = connection
            .query_row("SELECT COUNT(*) FROM tracks", [], |row| row.get(0))
            .unwrap();
        assert_eq!(cached, 0);
    }

    fn silent_wav(sample_rate: u32, seconds: u32) -> Vec<u8> {
        let samples = sample_rate * seconds;
        let data_size = samples * 2;
        let mut wav = Vec::with_capacity((44 + data_size) as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_size).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        wav.extend_from_slice(&2_u16.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_size.to_le_bytes());
        wav.resize((44 + data_size) as usize, 0);
        wav
    }
    #[test]
    fn cached_scan_rejects_file_root_like_uncached_scan() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("track.wav");
        std::fs::write(&file, silent_wav(8000, 1)).unwrap();
        assert!(
            scan_with_progress(&file, |_, _| {})
                .unwrap_err()
                .contains("not a directory")
        );
        assert!(
            scan_cached_with_progress(&file, &dir.path().join("cache.sqlite"), |_, _| {})
                .unwrap_err()
                .contains("not a directory")
        );
    }
    #[test]
    fn inaccessible_subtree_is_partial_but_bad_metadata_is_not() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("blocked");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(blocked.join("hidden.wav"), silent_wav(8000, 1)).unwrap();
        std::fs::write(dir.path().join("bad.mp3"), b"bad audio").unwrap();
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o0)).unwrap();
        let result = scan(dir.path());
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o700)).unwrap();
        let result = result.unwrap();
        assert!(result.partial);
        assert_eq!(result.tracks.len(), 1);
        let complete = scan(dir.path()).unwrap();
        assert!(!complete.partial);
        assert_eq!(complete.tracks.len(), 2);
        assert!(!complete.warnings.is_empty());
    }
    #[test]
    fn all_scanners_share_root_validation_and_access_contract() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("music");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("a.wav"), silent_wav(8000, 1)).unwrap();
        let link = dir.path().join("link");
        symlink(&root, &link).unwrap();
        for input in [&root, &link] {
            for result in [
                scan_with_progress(input, |_, _| {}),
                scan_cached_with_progress(input, &dir.path().join("cache.sqlite"), |_, _| {}),
                scan_branch_with_progress(input, Path::new(""), |_, _| {}),
            ] {
                let result = result.unwrap();
                assert_eq!(result.root, root);
                assert!(!result.partial);
                assert_eq!(result.tracks.len(), 1);
            }
        }
        for input in [root.join("a.wav"), dir.path().join("missing")] {
            let cache = dir.path().join("invalid-root-cache.sqlite");
            let errors = [
                scan_with_progress(&input, |_, _| {}).unwrap_err(),
                scan_cached_with_progress(&input, &cache, |_, _| {}).unwrap_err(),
                scan_branch_with_progress(&input, Path::new(""), |_, _| {}).unwrap_err(),
            ];
            assert_eq!(errors[0], errors[1]);
            assert_eq!(errors[0], errors[2]);
            assert!(!cache.exists());
        }
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o0)).unwrap();
        let results = [
            scan_with_progress(&root, |_, _| {}),
            scan_cached_with_progress(&root, &dir.path().join("cache.sqlite"), |_, _| {}),
            scan_branch_with_progress(&root, Path::new(""), |_, _| {}),
        ];
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        for result in results {
            assert!(result.unwrap().partial);
        }
    }
}
