use serde::Serialize;
use std::os::fd::AsRawFd;
use std::{
    io::{ErrorKind, Write},
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
struct Client {
    stream: UnixStream,
    pending: Vec<u8>,
    offset: usize,
    sequence: Option<u64>,
    progress: Instant,
}
pub(crate) struct Server {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    path: PathBuf,
    inode: u64,
    device: u64,
}
impl Server {
    pub fn bind<T: Serialize + Send + 'static>(
        path: &Path,
        latest: impl Fn() -> (u64, T) + Send + 'static,
        count: Arc<AtomicUsize>,
    ) -> Result<Self, String> {
        let listener = UnixListener::bind(path)
            .map_err(|e| format!("cannot bind JSON socket {}: {e}", path.display()))?;
        let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        let mut server = Self {
            stop: Arc::new(AtomicBool::new(false)),
            worker: None,
            path: path.to_path_buf(),
            inode: metadata.ino(),
            device: metadata.dev(),
        };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let stop = server.stop.clone();
        server.worker = Some(thread::spawn(move || {
            let mut clients = Vec::<Client>::new();
            while !stop.load(Ordering::Acquire) {
                // Bound accept work even when clients continuously reconnect.
                for _ in 0..16 {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            // Bound kernel buffering as well as the application pending frame.
                            let size: libc::c_int = 8192;
                            // SAFETY: live socket and correctly sized, initialized option value.
                            let configured = unsafe {
                                libc::setsockopt(
                                    stream.as_raw_fd(),
                                    libc::SOL_SOCKET,
                                    libc::SO_SNDBUF,
                                    (&size as *const libc::c_int).cast(),
                                    std::mem::size_of_val(&size) as libc::socklen_t,
                                )
                            } == 0;
                            if clients.len() < 16
                                && configured
                                && stream.set_nonblocking(true).is_ok()
                            {
                                clients.push(Client {
                                    stream,
                                    pending: vec![],
                                    offset: 0,
                                    sequence: None,
                                    progress: Instant::now(),
                                });
                            }
                        }
                        Err(_) => break,
                    }
                }
                count.store(clients.len(), Ordering::Release);
                let (revision, frame) = latest();
                let mut encoded = None;
                clients.retain_mut(|c| {
                    // POLLHUP detects a fully closed peer without treating a
                    // subscriber's shutdown(Write) as disconnection.
                    let mut fd = libc::pollfd {
                        fd: c.stream.as_raw_fd(),
                        events: 0,
                        revents: 0,
                    };
                    // SAFETY: one initialized pollfd for a live socket; no blocking.
                    if unsafe { libc::poll(&mut fd, 1, 0) } > 0
                        && fd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0
                    {
                        return false;
                    }

                    // A read-only subscriber may shut down its write half. Detect
                    // disconnects through write errors, not EOF on the unused input.
                    if c.offset == c.pending.len() && c.sequence != Some(revision) {
                        let bytes = encoded.get_or_insert_with(|| {
                            serde_json::to_vec(&frame).ok().map(|mut b| {
                                b.push(b'\n');
                                b
                            })
                        });
                        let Some(bytes) = bytes else {
                            return true;
                        };
                        c.pending.clone_from(bytes);
                        c.offset = 0;
                        c.sequence = Some(revision);
                        c.progress = Instant::now();
                    }
                    if c.offset < c.pending.len() {
                        match c.stream.write(&c.pending[c.offset..]) {
                            Ok(0) => return false,
                            Ok(n) => {
                                c.offset += n;
                                c.progress = Instant::now();
                            }
                            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                            Err(_) => return false,
                        }
                    }
                    c.offset == c.pending.len() || c.progress.elapsed() < Duration::from_secs(5)
                });
                count.store(clients.len(), Ordering::Release);
                thread::sleep(Duration::from_millis(10));
            }
            count.store(0, Ordering::Release);
        }));
        Ok(server)
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.worker.take() {
            let _ = t.join();
        }
        if std::fs::symlink_metadata(&self.path)
            .is_ok_and(|m| m.ino() == self.inode && m.dev() == self.device)
        {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}
