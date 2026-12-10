pub use crate::now_playing::Tags as PlaybackTags;
use std::fmt::Display;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use libmpv2::{Format, Mpv};

#[derive(Clone, Debug, PartialEq)]
pub enum PlaybackEvent {
    Tagged(u64, Box<PlaybackEvent>),
    FileLoaded,
    Seeked(Option<f64>),
    Diagnostic(String),
    PauseChanged(bool),
    PositionChanged(Option<f64>),
    DurationChanged(Option<f64>),
    VolumeChanged(f64),
    EndOfFile,
    Error(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum VisualizerSource {
    Waiting,
    PipeWire(String),
    Unsupported(String),
}

pub trait PlaybackBackend {
    fn load(&mut self, path: &Path) -> Result<(), String>;
    fn generation(&self) -> u64 {
        0
    }
    fn tags(&self) -> PlaybackTags {
        PlaybackTags::default()
    }
    fn timing(&self) -> (Option<f64>, Option<f64>) {
        (None, None)
    }
    fn toggle_pause(&mut self) -> Result<(), String>;
    fn set_paused(&mut self, paused: bool) -> Result<(), String>;
    fn seek_relative(&mut self, seconds: f64) -> Result<(), String>;
    fn seek_absolute(&mut self, seconds: f64) -> Result<(), String>;
    fn change_volume(&mut self, delta: f64) -> Result<(), String>;
    fn set_volume(&mut self, volume: f64) -> Result<(), String>;
    fn stop(&mut self) -> Result<(), String>;
    fn poll_events(&mut self) -> Vec<PlaybackEvent>;
    fn shutdown(&mut self);
    fn visualizer_source(&self) -> VisualizerSource {
        VisualizerSource::Waiting
    }
}

pub struct MpvPlayback {
    mpv: Option<Mpv>,
    audio_client_name: String,
    generation: u64,
    active: Option<u64>,
    pending: Option<std::path::PathBuf>,
    current_path: Option<std::path::PathBuf>,
}

impl MpvPlayback {
    pub fn new() -> Result<Self, String> {
        Self::with_output(None)
    }

    pub(crate) fn with_output(output: Option<&str>) -> Result<Self, String> {
        static NEXT_CLIENT_ID: AtomicU64 = AtomicU64::new(1);
        let audio_client_name = format!(
            "ormancy-deck-{}-{}",
            std::process::id(),
            NEXT_CLIENT_ID.fetch_add(1, Ordering::Relaxed)
        );
        let initializer_client_name = audio_client_name.clone();
        let mpv = Mpv::with_initializer(move |initializer| {
            initializer.set_option("ao", output.unwrap_or("pipewire,"))?;
            initializer.set_option("terminal", false)?;
            initializer.set_option("config", false)?;
            initializer.set_option("load-scripts", false)?;
            initializer.set_option("input-default-bindings", false)?;
            initializer.set_option("audio-display", "no")?;
            initializer.set_option("vid", "no")?;
            initializer.set_option("audio-client-name", initializer_client_name.as_str())?;
            Ok(())
        })
        .map_err(|error| format!("failed to initialize libmpv: {error}"))?;

        // SAFETY: ctx is a live mpv handle and the log level is a static C string.
        unsafe {
            libmpv2_sys::mpv_request_log_messages(mpv.ctx.as_ptr(), c"error".as_ptr());
        }
        mpv.observe_property("pause", Format::Flag, 1)
            .map_err(|error| format!("failed to observe pause: {error}"))?;
        mpv.observe_property("time-pos", Format::Double, 2)
            .map_err(|error| format!("failed to observe time-pos: {error}"))?;
        mpv.observe_property("duration", Format::Double, 3)
            .map_err(|error| format!("failed to observe duration: {error}"))?;
        mpv.observe_property("volume", Format::Double, 4)
            .map_err(|error| format!("failed to observe volume: {error}"))?;
        Ok(Self {
            mpv: Some(mpv),
            audio_client_name,
            generation: 0,
            active: None,
            pending: None,
            current_path: None,
        })
    }

    fn mpv(&self) -> Result<&Mpv, String> {
        self.mpv
            .as_ref()
            .ok_or_else(|| "playback has shut down".to_owned())
    }
}

impl PlaybackBackend for MpvPlayback {
    fn load(&mut self, path: &Path) -> Result<(), String> {
        let path = path
            .to_str()
            .ok_or_else(|| "libmpv cannot load a non-UTF-8 path".to_owned())?;
        self.generation += 1;
        self.pending = Some(path.into());
        if self.active.is_some() {
            self.mpv()?
                .command("stop", &[])
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn generation(&self) -> u64 {
        self.generation
    }

    fn tags(&self) -> PlaybackTags {
        let get = |key: &str| {
            self.mpv()
                .ok()
                .and_then(|m| {
                    m.get_property::<String>(&format!("metadata/by-key/{key}"))
                        .ok()
                        .or_else(|| {
                            m.get_property::<String>(&format!(
                                "metadata/by-key/{}",
                                key.to_uppercase()
                            ))
                            .ok()
                        })
                })
                .filter(|s| !s.trim().is_empty())
        };
        PlaybackTags {
            title: get("title"),
            artist: get("artist"),
            album: get("album"),
        }
    }
    fn timing(&self) -> (Option<f64>, Option<f64>) {
        let get = |key| {
            self.mpv()
                .ok()
                .and_then(|m| m.get_property::<f64>(key).ok())
        };
        (get("time-pos"), get("duration"))
    }
    fn toggle_pause(&mut self) -> Result<(), String> {
        let paused: bool = self
            .mpv()?
            .get_property("pause")
            .map_err(|error| format!("failed to read pause state: {error}"))?;
        self.mpv()?
            .set_property("pause", !paused)
            .map_err(|error| format!("failed to change pause state: {error}"))
    }

    fn set_paused(&mut self, paused: bool) -> Result<(), String> {
        self.mpv()?
            .set_property("pause", paused)
            .map_err(|error| format!("failed to change pause state: {error}"))
    }

    fn seek_relative(&mut self, seconds: f64) -> Result<(), String> {
        let seconds = seconds.to_string();
        self.mpv()?
            .command("seek", &[&seconds, "relative"])
            .map_err(|error| format!("failed to seek: {error}"))
    }

    fn seek_absolute(&mut self, seconds: f64) -> Result<(), String> {
        let seconds = seconds.max(0.0).to_string();
        self.mpv()?
            .command("seek", &[&seconds, "absolute+exact"])
            .map_err(|error| format!("failed to restore playback position: {error}"))
    }

    fn change_volume(&mut self, delta: f64) -> Result<(), String> {
        let mpv = self.mpv()?;
        adjust_volume(
            || mpv.get_property("volume"),
            |volume| mpv.set_property("volume", volume),
            delta,
        )
    }

    fn set_volume(&mut self, volume: f64) -> Result<(), String> {
        self.mpv()?
            .set_property("volume", volume.clamp(0.0, 100.0))
            .map_err(|error| format!("failed to set volume: {error}"))
    }

    fn stop(&mut self) -> Result<(), String> {
        self.generation += 1;
        self.pending = None;
        self.mpv()?
            .command("stop", &[])
            .map_err(|error| format!("failed to stop playback: {error}"))
    }

    fn poll_events(&mut self) -> Vec<PlaybackEvent> {
        use libmpv2::events::Event;

        if self.active.is_none()
            && let Some(path) = self.pending.take()
        {
            self.current_path = Some(path.clone());
            self.active = Some(self.generation);
            if let Err(error) = self.mpv().and_then(|mpv| {
                mpv.command("loadfile", &[path.to_str().unwrap(), "replace"])
                    .map_err(|e| e.to_string())
            }) {
                self.active = None;
                return vec![PlaybackEvent::Tagged(
                    self.generation,
                    Box::new(PlaybackEvent::Error(error)),
                )];
            }
        }
        let Some(mpv) = self.mpv.as_ref() else {
            return Vec::new();
        };
        let generation = self.active.unwrap_or(self.generation);
        let mut events = Vec::new();
        while let Some(event) = mpv.wait_event(0.0) {
            match event {
                Ok(Event::PropertyChange { name, change, .. }) => {
                    if let Some(event) = property_event(name, change) {
                        events.push(event);
                    }
                }
                Ok(Event::LogMessage { prefix, text, .. }) => {
                    events.push(PlaybackEvent::Diagnostic(format!(
                        "{prefix}: {}",
                        text.chars()
                            .filter(|c| !c.is_control())
                            .take(500)
                            .collect::<String>()
                    )))
                }
                Ok(Event::FileLoaded) => events.push(PlaybackEvent::FileLoaded),
                Ok(Event::PlaybackRestart) => events.push(PlaybackEvent::Seeked(
                    mpv.get_property::<f64>("time-pos").ok(),
                )),
                Ok(Event::EndFile(reason)) => {
                    self.active = None;
                    if let Some(event) = end_file_event(reason) {
                        events.push(event);
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    self.active = None;
                    events.push(PlaybackEvent::Error(format!(
                        "Cannot play {}: {error}",
                        self.current_path
                            .as_deref()
                            .unwrap_or(Path::new("<unknown>"))
                            .display(),
                        error = describe_error(&error)
                    )));
                }
            }
        }
        events
            .into_iter()
            .map(|e| {
                if matches!(e, PlaybackEvent::VolumeChanged(_)) {
                    e
                } else {
                    PlaybackEvent::Tagged(generation, Box::new(e))
                }
            })
            .collect()
    }

    fn shutdown(&mut self) {
        if let Some(mpv) = self.mpv.take() {
            let _ = mpv.command("stop", &[]);
            drop(mpv);
        }
    }

    fn visualizer_source(&self) -> VisualizerSource {
        let Some(mpv) = self.mpv.as_ref() else {
            return VisualizerSource::Waiting;
        };
        classify_audio_output(
            mpv.get_property::<String>("current-ao").ok().as_deref(),
            &self.audio_client_name,
        )
    }
}

fn classify_audio_output(current_ao: Option<&str>, client_name: &str) -> VisualizerSource {
    match current_ao {
        Some("pipewire") => VisualizerSource::PipeWire(client_name.to_owned()),
        Some(value) => VisualizerSource::Unsupported(value.to_owned()),
        None => VisualizerSource::Waiting,
    }
}

fn adjust_volume<ReadError: Display, WriteError: Display>(
    read: impl FnOnce() -> Result<f64, ReadError>,
    write: impl FnOnce(f64) -> Result<(), WriteError>,
    delta: f64,
) -> Result<(), String> {
    let current = read().map_err(|error| format!("failed to read volume: {error}"))?;
    write((current + delta).clamp(0.0, 100.0))
        .map_err(|error| format!("failed to change volume: {error}"))
}

fn property_event(name: &str, change: libmpv2::events::PropertyData<'_>) -> Option<PlaybackEvent> {
    use libmpv2::events::PropertyData;

    match (name, change) {
        ("pause", PropertyData::Flag(value)) => Some(PlaybackEvent::PauseChanged(value)),
        ("time-pos", PropertyData::Double(value)) => {
            Some(PlaybackEvent::PositionChanged(Some(value)))
        }
        ("duration", PropertyData::Double(value)) => {
            Some(PlaybackEvent::DurationChanged(Some(value)))
        }
        ("volume", PropertyData::Double(value)) => Some(PlaybackEvent::VolumeChanged(value)),
        _ => None,
    }
}

impl Drop for MpvPlayback {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn end_file_event(reason: libmpv2::EndFileReason) -> Option<PlaybackEvent> {
    match reason {
        libmpv2::mpv_end_file_reason::Eof => Some(PlaybackEvent::EndOfFile),
        libmpv2::mpv_end_file_reason::Error => Some(PlaybackEvent::Error(
            "mpv could not decode or read the current track".to_owned(),
        )),
        // Stop is emitted when loadfile replaces the current item. Quit and redirect
        // likewise must not advance the application-owned queue.
        _ => None,
    }
}

fn describe_error(error: &libmpv2::Error) -> String {
    if let libmpv2::Error::Raw(code) = error {
        // SAFETY: mpv_error_string accepts every error code and returns a static C string.
        let value = unsafe { libmpv2_sys::mpv_error_string(*code) };
        if !value.is_null() {
            return unsafe { std::ffi::CStr::from_ptr(value) }
                .to_string_lossy()
                .into_owned();
        }
    }
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_failed_end_file_to_visible_playback_error() {
        assert!(matches!(
            end_file_event(libmpv2::mpv_end_file_reason::Error),
            Some(PlaybackEvent::Error(_))
        ));
        assert_eq!(
            end_file_event(libmpv2::mpv_end_file_reason::Eof),
            Some(PlaybackEvent::EndOfFile)
        );
        assert_eq!(end_file_event(libmpv2::mpv_end_file_reason::Stop), None);
    }

    #[test]
    fn volume_adjustment_clamps_and_distinguishes_errors() {
        let mut written = None;
        adjust_volume(
            || Ok::<_, &str>(98.0),
            |value| {
                written = Some(value);
                Ok::<_, &str>(())
            },
            5.0,
        )
        .unwrap();
        assert_eq!(written, Some(100.0));

        let mut written = None;
        adjust_volume(
            || Ok::<_, &str>(2.0),
            |value| {
                written = Some(value);
                Ok::<_, &str>(())
            },
            -5.0,
        )
        .unwrap();
        assert_eq!(written, Some(0.0));

        assert_eq!(
            adjust_volume(|| Err::<f64, _>("read error"), |_| Ok::<_, &str>(()), 5.0),
            Err("failed to read volume: read error".to_owned())
        );
        assert_eq!(
            adjust_volume(|| Ok::<_, &str>(50.0), |_| Err::<(), _>("write error"), 5.0),
            Err("failed to change volume: write error".to_owned())
        );
    }

    #[test]
    fn maps_observed_volume_changes() {
        assert_eq!(
            property_event("volume", libmpv2::events::PropertyData::Double(72.5)),
            Some(PlaybackEvent::VolumeChanged(72.5))
        );
    }

    #[test]
    fn classifies_visualizer_source_from_current_audio_output() {
        assert_eq!(
            classify_audio_output(Some("pipewire"), "ormancy-deck-1"),
            VisualizerSource::PipeWire("ormancy-deck-1".into())
        );
        assert_eq!(
            classify_audio_output(Some("pulse"), "ormancy-deck-1"),
            VisualizerSource::Unsupported("pulse".into())
        );
        assert_eq!(
            classify_audio_output(None, "ormancy-deck-1"),
            VisualizerSource::Waiting
        );
    }
}
