use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::AtomicUsize},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
}
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Track {
    pub path: PathBuf,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
}
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Frame {
    pub version: u8,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub state: &'static str,
    pub playback_id: Option<u64>,
    pub track: Option<Track>,
    pub position_ms: Option<u64>,
    pub duration_ms: Option<u64>,
}
impl Default for Frame {
    fn default() -> Self {
        Self {
            version: 1,
            kind: "now_playing",
            state: "stopped",
            playback_id: None,
            track: None,
            position_ms: None,
            duration_ms: None,
        }
    }
}
#[derive(Clone)]
pub struct Reader(Arc<Mutex<(u64, Frame)>>);
impl Reader {
    pub fn latest(&self) -> (u64, Frame) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}
pub struct Publisher {
    frame: Frame,
    next_id: u64,
    reader: Reader,
    last_position: Instant,
    server: Option<crate::json_socket::Server>,
}
impl Default for Publisher {
    fn default() -> Self {
        Self {
            frame: Frame::default(),
            next_id: 0,
            reader: Reader(Arc::new(Mutex::new((0, Frame::default())))),
            last_position: Instant::now(),
            server: None,
        }
    }
}
impl Publisher {
    pub fn bind(&mut self, path: &Path) -> Result<(), String> {
        if self.server.is_some() {
            return Err("now-playing socket is already bound".into());
        }
        let reader = self.reader.clone();
        self.server = Some(crate::json_socket::Server::bind(
            path,
            move || reader.latest(),
            Arc::new(AtomicUsize::new(0)),
        )?);
        Ok(())
    }
    #[cfg(test)]
    pub fn reader(&self) -> Reader {
        self.reader.clone()
    }
    fn publish(&mut self) {
        let mut latest = self.reader.0.lock().unwrap_or_else(|e| e.into_inner());
        if latest.1 != self.frame {
            latest.0 = latest.0.wrapping_add(1);
            latest.1 = self.frame.clone();
            self.last_position = Instant::now();
        }
    }
    pub fn begin(&mut self, path: &Path) {
        self.next_id = self.next_id.saturating_add(1);
        if !path.is_absolute() || path.to_str().is_none() {
            self.stop();
            return;
        }
        self.frame = Frame {
            state: "loading",
            playback_id: Some(self.next_id),
            track: Some(Track {
                path: path.into(),
                title: None,
                artist: None,
                album: None,
            }),
            ..Frame::default()
        };
        self.publish();
    }
    pub fn loaded(
        &mut self,
        tags: Tags,
        paused: bool,
        position: Option<f64>,
        duration: Option<f64>,
    ) {
        if self.frame.state != "loading" {
            return;
        }
        if let Some(track) = &mut self.frame.track {
            track.title = tags.title;
            track.artist = tags.artist;
            track.album = tags.album;
        }
        self.frame.state = if paused { "paused" } else { "playing" };
        self.frame.position_ms = milliseconds(position);
        self.frame.duration_ms = milliseconds(duration);
        self.publish();
    }
    pub fn pause(&mut self, paused: bool) {
        if matches!(self.frame.state, "playing" | "paused") {
            self.frame.state = if paused { "paused" } else { "playing" };
            self.publish();
        }
    }
    pub fn position(&mut self, value: Option<f64>, force: bool) {
        if matches!(self.frame.state, "playing" | "paused") {
            self.frame.position_ms = milliseconds(value);
            if force
                || self.frame.state == "paused"
                || self.last_position.elapsed() >= Duration::from_millis(100)
            {
                self.publish();
            }
        }
    }
    pub fn duration(&mut self, value: Option<f64>) {
        if matches!(self.frame.state, "playing" | "paused") {
            self.frame.duration_ms = milliseconds(value);
            self.publish();
        }
    }
    pub fn tick(&mut self) {
        if self.frame.state == "playing"
            && self.last_position.elapsed() >= Duration::from_millis(100)
        {
            self.publish();
        }
    }
    pub fn stop(&mut self) {
        self.frame = Frame::default();
        self.publish();
    }
}
fn milliseconds(value: Option<f64>) -> Option<u64> {
    value
        .filter(|v| v.is_finite() && *v >= 0.0 && *v < u64::MAX as f64 / 1000.0)
        .map(|v| (v * 1000.0).floor() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        net::Shutdown,
        os::unix::{fs::PermissionsExt, net::UnixStream},
    };
    fn receive(stream: &UnixStream) -> serde_json::Value {
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }
    #[test]
    fn schema_loading_id_pause_seek_and_stopped_nulls() {
        let mut p = Publisher::default();
        let reader = p.reader();
        let initial = serde_json::to_value(reader.latest().1).unwrap();
        assert_eq!(initial.as_object().unwrap().len(), 7);
        assert_eq!(initial["type"], "now_playing");
        assert!(initial["track"].is_null());
        p.begin(Path::new("/music/song.flac"));
        let loading = reader.latest().1;
        let id = loading.playback_id;
        assert_eq!(loading.state, "loading");
        assert!(loading.position_ms.is_none());
        p.position(Some(9.0), true);
        assert!(reader.latest().1.position_ms.is_none());
        p.loaded(Tags::default(), false, Some(0.0), Some(213.0009));
        assert_eq!(reader.latest().1.duration_ms, Some(213000));
        p.position(Some(12.4509), true);
        p.pause(true);
        let paused = reader.latest().1;
        assert_eq!(paused.playback_id, id);
        assert_eq!(paused.position_ms, Some(12450));
        assert!(paused.track.unwrap().title.is_none());
        p.pause(false);
        p.begin(Path::new("/music/song.flac"));
        assert_ne!(reader.latest().1.playback_id, id);
        p.stop();
        let stopped = serde_json::to_value(reader.latest().1).unwrap();
        for field in ["track", "playback_id", "position_ms", "duration_ms"] {
            assert!(stopped[field].is_null());
        }
    }
    #[test]
    fn milliseconds_invalid_values_and_position_throttling() {
        for value in [f64::NAN, f64::INFINITY, -0.01, u64::MAX as f64] {
            assert_eq!(milliseconds(Some(value)), None);
        }
        assert_eq!(milliseconds(Some(1.9999)), Some(1999));
        let mut p = Publisher::default();
        p.begin(Path::new("/song"));
        p.loaded(Tags::default(), false, Some(0.0), None);
        let rev = p.reader().latest().0;
        p.position(Some(0.05), false);
        assert_eq!(p.reader().latest().0, rev);
        std::thread::sleep(Duration::from_millis(105));
        p.tick();
        assert_eq!(p.reader().latest().1.position_ms, Some(50));
        p.pause(true);
        let rev = p.reader().latest().0;
        p.tick();
        assert_eq!(p.reader().latest().0, rev);
    }
    #[test]
    fn socket_initial_reconnect_permissions_half_close_and_idle_disconnects() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("np.sock");
        let mut p = Publisher::default();
        p.bind(&path).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let stream = UnixStream::connect(&path).unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        assert_eq!(receive(&stream)["state"], "stopped");
        p.begin(Path::new("/music/x.flac"));
        assert_eq!(receive(&stream)["state"], "loading");
        drop(stream);
        for _ in 0..25 {
            let stream = UnixStream::connect(&path).unwrap();
            assert_eq!(receive(&stream)["state"], "loading");
            drop(stream);
            std::thread::sleep(Duration::from_millis(12));
        }
        let mut second = Publisher::default();
        assert!(second.bind(&path).is_err());
        drop(second);
        assert!(path.exists());
        drop(p);
        assert!(!path.exists());
    }
}
