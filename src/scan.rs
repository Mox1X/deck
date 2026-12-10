use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use crate::library::{self, ScanResult};

const PROGRESS_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScanTarget {
    All,
    Branch(PathBuf),
}

pub enum ScanMessage {
    Progress(usize),
    Finished(Result<ScanResult, String>),
}

pub struct ScanOutcome {
    pub target: ScanTarget,
    pub result: Result<ScanResult, String>,
}

#[derive(Default)]
pub struct ScanBatch {
    pub progress: Option<usize>,
    pub outcome: Option<ScanOutcome>,
}

#[derive(Default)]
pub struct ScanOrchestrator {
    active: Option<ScanTarget>,
}

impl ScanOrchestrator {
    pub fn begin(&mut self, target: ScanTarget) -> Option<ScanTarget> {
        if self.active.is_some() {
            return None;
        }
        self.active = Some(target.clone());
        Some(target)
    }

    pub fn consume(
        &mut self,
        messages: impl IntoIterator<Item = ScanMessage>,
        disconnected: bool,
    ) -> ScanBatch {
        let mut batch = ScanBatch::default();
        let mut finished = None;
        for message in messages {
            match message {
                ScanMessage::Progress(found) => batch.progress = Some(found),
                ScanMessage::Finished(result) => finished = Some(result),
            }
        }

        if let Some(result) = finished {
            if let Some(target) = self.active.take() {
                batch.outcome = Some(ScanOutcome { target, result });
            }
        } else if disconnected && let Some(target) = self.active.take() {
            batch.outcome = Some(ScanOutcome {
                target,
                result: Err("scan worker stopped unexpectedly".to_owned()),
            });
        }
        batch
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }
}

pub fn spawn(root: PathBuf, target: ScanTarget) -> Receiver<ScanMessage> {
    spawn_with_cache(root, target, None)
}

pub fn spawn_cached(
    root: PathBuf,
    target: ScanTarget,
    cache_path: PathBuf,
) -> Receiver<ScanMessage> {
    spawn_with_cache(root, target, Some(cache_path))
}

fn spawn_with_cache(
    root: PathBuf,
    target: ScanTarget,
    cache_path: Option<PathBuf>,
) -> Receiver<ScanMessage> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut last_sent_at = Instant::now();
        let mut latest_found = 0;
        let result = {
            let progress_sender = sender.clone();
            let mut report = |found, _path: &std::path::Path| {
                latest_found = found;
                if last_sent_at.elapsed() >= PROGRESS_INTERVAL {
                    let _ = progress_sender.send(ScanMessage::Progress(found));
                    last_sent_at = Instant::now();
                }
            };
            match &target {
                ScanTarget::All => match cache_path.as_deref() {
                    Some(path) => library::scan_cached_with_progress(&root, path, &mut report),
                    None => library::scan_with_progress(&root, &mut report),
                },
                ScanTarget::Branch(directory) => {
                    library::scan_branch_with_progress(&root, directory, &mut report)
                }
            }
        };
        // Finished is always preceded by the definitive value, even when the
        // throttled stream already happened to send the same count.
        let _ = sender.send(ScanMessage::Progress(latest_found));
        let _ = sender.send(ScanMessage::Finished(result));
    });
    receiver
}

pub fn collect_available(receiver: &Receiver<ScanMessage>) -> (Vec<ScanMessage>, bool) {
    let mut messages = Vec::new();
    loop {
        match receiver.try_recv() {
            Ok(message) => messages.push(message),
            Err(TryRecvError::Empty) => return (messages, false),
            Err(TryRecvError::Disconnected) => return (messages, true),
        }
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn refuses_a_second_scan_until_the_first_finishes() {
        let mut scans = ScanOrchestrator::default();
        assert_eq!(scans.begin(ScanTarget::All), Some(ScanTarget::All));
        assert_eq!(scans.begin(ScanTarget::Branch("A".into())), None);

        let batch = scans.consume([ScanMessage::Finished(Err("failed".into()))], false);
        assert!(batch.outcome.is_some());
        assert!(!scans.is_active());
        assert_eq!(
            scans.begin(ScanTarget::Branch("A".into())),
            Some(ScanTarget::Branch("A".into()))
        );
    }

    #[test]
    fn coalesces_progress_before_processing_finished() {
        let mut scans = ScanOrchestrator::default();
        scans.begin(ScanTarget::All);
        let batch = scans.consume(
            [
                ScanMessage::Progress(1),
                ScanMessage::Progress(50),
                ScanMessage::Finished(Err("initial scan failed".into())),
            ],
            false,
        );

        assert_eq!(batch.progress, Some(50));
        let outcome = batch.outcome.unwrap();
        assert_eq!(outcome.target, ScanTarget::All);
        assert_eq!(outcome.result.unwrap_err(), "initial scan failed");
        assert!(!scans.is_active());
    }

    #[test]
    fn disconnect_finishes_the_scan_without_timing() {
        let mut scans = ScanOrchestrator::default();
        scans.begin(ScanTarget::All);
        let batch = scans.consume([], true);

        assert_eq!(
            batch.outcome.unwrap().result.unwrap_err(),
            "scan worker stopped unexpectedly"
        );
        assert!(!scans.is_active());
    }

    #[test]
    fn worker_sends_definitive_progress_immediately_before_finished() {
        let directory = tempdir().unwrap();
        let receiver = spawn(directory.path().to_path_buf(), ScanTarget::All);
        let mut messages = Vec::new();
        for message in receiver {
            let finished = matches!(message, ScanMessage::Finished(_));
            messages.push(message);
            if finished {
                break;
            }
        }

        assert!(matches!(
            messages.last(),
            Some(ScanMessage::Finished(Ok(_)))
        ));
        assert!(matches!(
            messages.get(messages.len().saturating_sub(2)),
            Some(ScanMessage::Progress(0))
        ));
    }
}
