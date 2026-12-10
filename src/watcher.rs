use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecursiveMode, Watcher};

#[derive(Debug)]
pub struct WatchBatch {
    pub paths: Vec<PathBuf>,
    pub playlists_changed: bool,
    pub full_reconcile: bool,
    pub warnings: Vec<String>,
}

pub fn spawn(
    root: &Path,
    config_directory: &Path,
    excluded: Vec<PathBuf>,
) -> Result<Receiver<WatchBatch>, String> {
    let root = root.to_path_buf();
    let config_directory = config_directory.to_path_buf();
    let _ = std::fs::create_dir_all(&config_directory);
    let (raw_tx, raw_rx) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
        if event.as_ref().map_or(true, is_relevant_event) {
            let _ = raw_tx.send(event);
        }
    })
    .map_err(|error| error.to_string())?;
    watcher
        .watch(&root, RecursiveMode::Recursive)
        .map_err(|error| error.to_string())?;
    if let Err(error) = watcher.watch(&config_directory, RecursiveMode::Recursive) {
        let _ = tx.send(WatchBatch {
            paths: vec![],
            playlists_changed: false,
            full_reconcile: false,
            warnings: vec![format!("config watcher unavailable: {error}")],
        });
    }
    std::thread::spawn(move || {
        let _watcher = watcher;
        while let Ok(first) = raw_rx.recv() {
            let started = Instant::now();
            let mut last = started;
            let mut paths = Vec::new();
            let mut full = false;
            match first {
                Ok(event) => paths.extend(event.paths),
                Err(_) => full = true,
            }
            loop {
                let quiet = Duration::from_millis(500).saturating_sub(last.elapsed());
                let maximum = Duration::from_secs(2).saturating_sub(started.elapsed());
                let timeout = quiet.min(maximum);
                if timeout.is_zero() {
                    break;
                }
                match raw_rx.recv_timeout(timeout) {
                    Ok(Ok(event)) => {
                        paths.extend(event.paths);
                        last = Instant::now();
                    }
                    Ok(Err(_)) => {
                        full = true;
                        last = Instant::now();
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
            paths.sort();
            paths.dedup();
            let playlists_changed = paths.iter().any(|path| {
                path.starts_with(config_directory.join("playlists"))
                    || path.starts_with(config_directory.join("collections"))
            });
            paths.retain(|path| {
                path.starts_with(&root)
                    && !excluded.iter().any(|excluded| path.starts_with(excluded))
                    && (path.is_dir()
                        || !path.exists()
                        || path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                            matches!(
                                e.to_ascii_lowercase().as_str(),
                                "mp3" | "flac" | "ogg" | "opus" | "m4a" | "aac" | "wav"
                            )
                        }))
            });
            if paths.is_empty() && !playlists_changed && !full {
                continue;
            }
            if tx
                .send(WatchBatch {
                    paths,
                    playlists_changed,
                    full_reconcile: full,
                    warnings: if full {
                        vec!["watcher reported an error; reconciling catalog".into()]
                    } else {
                        vec![]
                    },
                })
                .is_err()
            {
                break;
            }
        }
    });
    Ok(rx)
}

fn is_relevant_event(event: &Event) -> bool {
    !matches!(event.kind, EventKind::Access(_))
}

#[cfg(test)]
mod tests {
    use notify::event::{AccessKind, AccessMode, CreateKind, ModifyKind};

    use super::*;

    #[test]
    fn ignores_file_access_events() {
        let opened = Event::new(EventKind::Access(AccessKind::Open(AccessMode::Read)));
        let read = Event::new(EventKind::Access(AccessKind::Read));

        assert!(!is_relevant_event(&opened));
        assert!(!is_relevant_event(&read));
    }

    #[test]
    fn accepts_catalog_mutation_events() {
        let created = Event::new(EventKind::Create(CreateKind::File));
        let modified = Event::new(EventKind::Modify(ModifyKind::Any));

        assert!(is_relevant_event(&created));
        assert!(is_relevant_event(&modified));
    }
    #[test]
    fn fresh_config_is_watched_and_own_files_do_not_rescan_music() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let config = root.join("config/ormancy-deck");
        let service = root.join("state");
        std::fs::create_dir_all(&service).unwrap();
        let rx = spawn(root, &config, vec![root.join("config"), service.clone()]).unwrap();
        std::fs::write(service.join("state.toml"), "state").unwrap();
        std::fs::create_dir_all(config.join("playlists")).unwrap();
        std::fs::write(config.join("playlists/new.json"), "{}").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let batch = rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            assert!(batch.paths.is_empty());
            if batch.playlists_changed {
                break;
            }
        }
        std::fs::write(root.join("song.wav"), "audio").unwrap();
        let batch = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(batch.paths.iter().any(|p| p.ends_with("song.wav")));
    }
}
