//! Durable playlist documents. The metadata cache is deliberately not involved.
use crate::{library::Track, persistence::FileIdentity};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: String,
    pub path: PathBuf,
    pub identity: Option<FileIdentity>,
    pub sha256: Option<String>,
    pub size: Option<u64>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    pub version: u32,
    pub id: String,
    pub name: String,
    pub root: PathBuf,
    pub entries: Vec<Entry>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    pub path: PathBuf,
    pub revision: Vec<u8>,
    pub document: Document,
    pub mapping: Vec<(u64, String)>,
    pub dirty: bool,
    #[serde(default)]
    pub saved_order: Option<Vec<String>>,
}
pub fn entry(root: &Path, path: PathBuf) -> Entry {
    let absolute = root.join(&path);
    Entry {
        id: uuid::Uuid::new_v4().to_string(),
        identity: FileIdentity::from_path(&absolute),
        size: fs::metadata(absolute).ok().map(|m| m.len()),
        path,
        sha256: None,
    }
}
impl Document {
    pub fn new(root: &Path, name: &str, paths: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            version: 2,
            id: uuid::Uuid::new_v4().to_string(),
            name: name.into(),
            root: root.into(),
            entries: paths.into_iter().map(|p| entry(root, p)).collect(),
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.version != 2
            || uuid::Uuid::parse_str(&self.id).is_err()
            || self.name.trim().is_empty()
            || !self.root.is_absolute()
        {
            return Err("invalid playlist version, ID, name or root".into());
        }
        let mut ids = std::collections::HashSet::new();
        for e in &self.entries {
            if uuid::Uuid::parse_str(&e.id).is_err()
                || !ids.insert(&e.id)
                || !crate::playlists::valid_relative(&e.path)
                || e.sha256
                    .as_ref()
                    .is_some_and(|h| h.len() != 64 || !h.bytes().all(|c| c.is_ascii_hexdigit()))
            {
                return Err("invalid playlist entry".into());
            }
        }
        Ok(())
    }
}
/// Compare-and-replace under an advisory lock shared by all player instances.
pub fn save(path: &Path, expected: Option<&[u8]>, document: &Document) -> Result<Vec<u8>, String> {
    document.validate()?;
    let parent = path.parent().ok_or("playlist has no parent")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(parent.join(".write.lock"))
        .map_err(|e| e.to_string())?;
    lock.try_lock()
        .map_err(|e| format!("Playlist writer busy: {e}"))?;
    let actual = match fs::read(path) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    if actual.as_deref() != expected {
        return Err(
            "Playlist changed externally; reload it or save Queue as a new playlist".into(),
        );
    }
    let bytes = serde_json::to_vec_pretty(document).map_err(|e| e.to_string())?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    tmp.write_all(&bytes)
        .and_then(|()| tmp.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    tmp.persist(path).map_err(|e| e.to_string())?;
    File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}
/// Preserve missing entries, anchored to the next surviving entry.
pub fn merge(binding: &mut Binding, root: &Path, queue: &[(u64, PathBuf)]) {
    if binding.saved_order.is_none() {
        binding.saved_order = serde_json::from_slice::<Document>(&binding.revision)
            .ok()
            .map(|d| d.entries.into_iter().map(|e| e.id).collect())
            .or_else(|| {
                (!binding.dirty).then(|| {
                    binding
                        .document
                        .entries
                        .iter()
                        .map(|e| e.id.clone())
                        .collect()
                })
            });
    }
    let old = &binding.document.entries;
    let by_entry: std::collections::HashMap<_, _> = old.iter().map(|e| (&e.id, e)).collect();
    let mapped: std::collections::HashMap<_, _> =
        binding.mapping.iter().map(|(q, e)| (*q, e)).collect();
    let available: Vec<_> = queue
        .iter()
        .map(|(id, path)| {
            mapped
                .get(id)
                .and_then(|eid| by_entry.get(eid))
                .map(|e| (*e).clone())
                .unwrap_or_else(|| entry(root, path.clone()))
        })
        .collect();
    let surviving: std::collections::HashSet<_> = available.iter().map(|e| e.id.as_str()).collect();
    let originally_mapped: std::collections::HashSet<_> =
        binding.mapping.iter().map(|(_, id)| id.as_str()).collect();
    let mut anchored: std::collections::HashMap<Option<&str>, Vec<Entry>> =
        std::collections::HashMap::new();
    let mut next = None;
    for e in old.iter().rev() {
        if surviving.contains(e.id.as_str()) {
            next = Some(e.id.as_str());
        } else if !originally_mapped.contains(e.id.as_str()) {
            anchored.entry(next).or_default().push(e.clone());
        }
    }
    let mut merged = Vec::new();
    for e in &available {
        if let Some(missing) = anchored.remove(&Some(e.id.as_str())) {
            merged.extend(missing.into_iter().rev());
        }
        merged.push(e.clone());
    }
    if let Some(missing) = anchored.remove(&None) {
        merged.extend(missing.into_iter().rev());
    }
    binding.mapping = queue
        .iter()
        .zip(available)
        .map(|((id, _), e)| (*id, e.id))
        .collect();
    if binding.document.entries != merged {
        binding.document.entries = merged;
        binding.dirty = true;
    }
    if let Some(saved) = &binding.saved_order {
        binding.dirty = *saved
            != binding
                .document
                .entries
                .iter()
                .map(|e| e.id.clone())
                .collect::<Vec<_>>();
    }
}

pub struct Resolver {
    cancel: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    pub results: mpsc::Receiver<Document>,
}
impl Resolver {
    pub fn start(mut document: Document, tracks: Vec<Track>) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let stopped = cancel.clone();
        let (tx, results) = mpsc::channel();
        let thread = thread::spawn(move || {
            let mut hashes = std::collections::HashMap::new();
            let mut by_path = std::collections::HashMap::new();
            let mut by_identity = std::collections::HashMap::new();
            let mut by_size: std::collections::HashMap<u64, Vec<&Track>> =
                std::collections::HashMap::new();
            for t in &tracks {
                if stopped.load(Ordering::Relaxed) {
                    return;
                }
                let identity = FileIdentity::from_path(&t.absolute_path);
                by_path.insert(t.relative_path.clone(), (t, identity));
                if let Some(id) = identity {
                    by_identity.insert(id, t);
                }
                if let Ok(m) = fs::metadata(&t.absolute_path) {
                    by_size.entry(m.len()).or_default().push(t);
                }
            }
            for e in &mut document.entries {
                if stopped.load(Ordering::Relaxed) {
                    return;
                }
                let direct = by_path
                    .get(&e.path)
                    .filter(|(_, id)| {
                        (e.identity.is_none() && e.sha256.is_none())
                            || (e.identity.is_some() && *id == e.identity)
                    })
                    .map(|(t, _)| *t);
                let same =
                    direct.or_else(|| e.identity.and_then(|id| by_identity.get(&id).copied()));
                let candidates: Vec<_> = if let Some(t) = same {
                    vec![t]
                } else if e.sha256.is_some() {
                    e.size
                        .and_then(|size| by_size.get(&size))
                        .cloned()
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                let mut matched = Vec::new();
                for t in candidates {
                    if stopped.load(Ordering::Relaxed) {
                        return;
                    }
                    let hash = hashes
                        .entry(t.absolute_path.clone())
                        .or_insert_with(|| hash(&t.absolute_path, &stopped));
                    if let Some(h) = hash
                        && (same.is_some() || e.sha256.as_ref() == Some(h))
                    {
                        matched.push((t, h.clone()));
                    }
                }
                if matched.len() == 1 {
                    let (t, h) = &matched[0];
                    e.path = t.relative_path.clone();
                    e.identity = FileIdentity::from_path(&t.absolute_path);
                    e.size = fs::metadata(&t.absolute_path).ok().map(|m| m.len());
                    e.sha256 = Some(h.clone());
                }
            }
            let _ = tx.send(document);
        });
        Self {
            cancel,
            thread: Some(thread),
            results,
        }
    }
}
impl Drop for Resolver {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
fn hash(path: &Path, cancel: &AtomicBool) -> Option<String> {
    let before = FileIdentity::from_path(path)?;
    let mut file = File::open(path).ok()?;
    let mut digest = Sha256::new();
    let mut buf = [0; 65536];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
    }
    (FileIdentity::from_path(path) == Some(before)).then(|| format!("{:x}", digest.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    fn track(root: &Path, name: &str) -> Track {
        Track {
            absolute_path: root.join(name),
            relative_path: name.into(),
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
    fn save_rejects_external_changes_and_preserves_original() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("p.json");
        let mut doc = Document::new(tmp.path(), "Music", []);
        let original = save(&path, None, &doc).unwrap();
        doc.name = "Renamed".into();
        let changed = save(&path, Some(&original), &doc).unwrap();
        assert!(save(&path, Some(&original), &doc).is_err());
        assert_eq!(fs::read(&path).unwrap(), changed);
        fs::remove_file(&path).unwrap();
        assert!(save(&path, Some(&changed), &doc).is_err());
    }
    #[test]
    fn merge_preserves_missing_entries_duplicates_and_manual_order() {
        let tmp = tempfile::tempdir().unwrap();
        let doc = Document::new(
            tmp.path(),
            "Music",
            ["a", "missing", "b", "a"].map(PathBuf::from),
        );
        let ids: Vec<_> = doc.entries.iter().map(|e| e.id.clone()).collect();
        let mut b = Binding {
            path: tmp.path().join("p.json"),
            revision: vec![],
            document: doc,
            mapping: vec![
                (1, ids[0].clone()),
                (2, ids[2].clone()),
                (3, ids[3].clone()),
            ],
            dirty: false,
            saved_order: None,
        };
        merge(&mut b, tmp.path(), &[(3, "a".into()), (2, "b".into())]);
        assert_eq!(
            b.document
                .entries
                .iter()
                .map(|e| e.id.clone())
                .collect::<Vec<_>>(),
            vec![ids[3].clone(), ids[1].clone(), ids[2].clone()]
        );
        merge(&mut b, tmp.path(), &[]);
        assert_eq!(b.document.entries.len(), 1);
        assert_eq!(b.document.entries[0].path, Path::new("missing"));
    }
    #[test]
    fn resolver_recovers_copy_without_cache_and_does_not_choose_ambiguous_copy() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("old"), b"audio").unwrap();
        let doc = Document::new(tmp.path(), "Music", ["old".into()]);
        let first = Resolver::start(doc, vec![track(tmp.path(), "old")]);
        let mut doc = first.results.recv_timeout(Duration::from_secs(3)).unwrap();
        drop(first);
        assert!(doc.entries[0].sha256.is_some());
        fs::copy(tmp.path().join("old"), tmp.path().join("new")).unwrap();
        fs::remove_file(tmp.path().join("old")).unwrap();
        let r = Resolver::start(doc.clone(), vec![track(tmp.path(), "new")]);
        let found = r.results.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(found.entries[0].path, Path::new("new"));
        drop(r);
        fs::copy(tmp.path().join("new"), tmp.path().join("another")).unwrap();
        doc.entries[0].identity = None;
        let r = Resolver::start(
            doc,
            vec![track(tmp.path(), "new"), track(tmp.path(), "another")],
        );
        assert_eq!(
            r.results
                .recv_timeout(Duration::from_secs(3))
                .unwrap()
                .entries[0]
                .path,
            Path::new("old")
        );
    }
    #[test]
    fn resolver_rejects_replacement_at_original_path() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("song");
        fs::write(&path, b"original").unwrap();
        let doc = Document::new(tmp.path(), "Music", ["song".into()]);
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"different bytes").unwrap();
        let r = Resolver::start(doc, vec![track(tmp.path(), "song")]);
        let resolved = r.results.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(resolved.entries[0].sha256.is_none());
    }
    #[test]
    fn invalid_paths_and_duplicate_ids_are_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let mut d = Document::new(tmp.path(), "name", ["../escape".into()]);
        assert!(d.validate().is_err());
        d.entries[0].path = "song".into();
        d.entries.push(d.entries[0].clone());
        assert!(d.validate().is_err());
    }
}

#[cfg(test)]
mod load_tests {
    use super::*;
    #[test]
    fn ten_thousand_entries_merge_without_losing_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let doc = Document::new(
            tmp.path(),
            "Large",
            (0..10_000).map(|i| PathBuf::from(format!("{i}.flac"))),
        );
        let mapping = doc
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| (i as u64, e.id.clone()))
            .collect();
        let queue: Vec<_> = doc
            .entries
            .iter()
            .enumerate()
            .rev()
            .map(|(i, e)| (i as u64, e.path.clone()))
            .collect();
        let mut b = Binding {
            path: tmp.path().join("large.json"),
            revision: vec![],
            document: doc,
            mapping,
            dirty: false,
            saved_order: None,
        };
        let start = std::time::Instant::now();
        merge(&mut b, tmp.path(), &queue);
        eprintln!("10k merge: {:?}", start.elapsed());
        assert_eq!(b.document.entries.len(), 10_000);
        assert_eq!(b.document.entries[0].path, Path::new("9999.flac"));
        let bytes = save(&b.path, None, &b.document).unwrap();
        assert_eq!(
            serde_json::from_slice::<Document>(&bytes).unwrap(),
            b.document
        );
    }
    #[test]
    fn busy_writer_fails_without_waiting_or_modifying_document() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("p.json");
        let doc = Document::new(tmp.path(), "Music", []);
        let original = save(&path, None, &doc).unwrap();
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .open(tmp.path().join(".write.lock"))
            .unwrap();
        lock.lock().unwrap();
        assert!(
            save(&path, Some(&original), &doc)
                .unwrap_err()
                .contains("busy")
        );
        assert_eq!(fs::read(path).unwrap(), original);
    }
    #[test]
    fn large_hash_job_cancels_on_drop() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("large.wav");
        File::create(&path)
            .unwrap()
            .set_len(512 * 1024 * 1024)
            .unwrap();
        let doc = Document::new(tmp.path(), "Music", ["large.wav".into()]);
        let t = Track {
            absolute_path: path,
            relative_path: "large.wav".into(),
            artist: None,
            title: "Large".into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: None,
        };
        let job = Resolver::start(doc, vec![t]);
        std::thread::sleep(std::time::Duration::from_millis(5));
        let start = std::time::Instant::now();
        drop(job);
        assert!(start.elapsed() < std::time::Duration::from_secs(3));
    }
}

#[cfg(test)]
mod dirty_tests {
    use super::*;
    #[test]
    fn undoing_queue_reorder_restores_saved_state() {
        let tmp = tempfile::tempdir().unwrap();
        let document = Document::new(tmp.path(), "Saved", ["a".into(), "b".into()]);
        let revision = serde_json::to_vec(&document).unwrap();
        let ids = document
            .entries
            .iter()
            .map(|e| e.id.clone())
            .collect::<Vec<_>>();
        let mut binding = Binding {
            path: tmp.path().join("p.json"),
            revision,
            document,
            mapping: vec![(1, ids[0].clone()), (2, ids[1].clone())],
            dirty: false,
            saved_order: None,
        };
        merge(
            &mut binding,
            tmp.path(),
            &[(2, "b".into()), (1, "a".into())],
        );
        assert!(binding.dirty);
        merge(
            &mut binding,
            tmp.path(),
            &[(1, "a".into()), (2, "b".into())],
        );
        assert!(!binding.dirty);
    }
}
