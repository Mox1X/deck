mod capture;
mod socket;
use crate::playback::VisualizerSource;
use serde::Serialize;
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
const BARS: usize = 128;
#[derive(Clone, Serialize)]
pub struct SpectrumFrame {
    version: u8,
    #[serde(rename = "type")]
    kind: &'static str,
    pub sequence: u64,
    generation: u64,
    timestamp_us: u64,
    pub state: &'static str,
    pub levels: Vec<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}
impl Default for SpectrumFrame {
    fn default() -> Self {
        Self {
            version: 1,
            kind: "spectrum",
            sequence: 0,
            generation: 0,
            timestamp_us: 0,
            state: "idle",
            levels: vec![0; BARS],
            message: None,
        }
    }
}
#[derive(Clone)]
pub struct SpectrumReader(Arc<Mutex<SpectrumFrame>>);
impl SpectrumReader {
    pub fn latest(&self) -> SpectrumFrame {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}
#[derive(Clone, PartialEq)]
struct Demand {
    visible: bool,
    playing: bool,
    source: VisualizerSource,
}
pub struct SpectrumService {
    reader: SpectrumReader,
    demand: Arc<Mutex<Demand>>,
    clients: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    socket: Option<socket::Server>,
}
impl Default for SpectrumService {
    fn default() -> Self {
        let reader = SpectrumReader(Arc::new(Mutex::new(SpectrumFrame::default())));
        let demand = Arc::new(Mutex::new(Demand {
            visible: false,
            playing: false,
            source: VisualizerSource::Waiting,
        }));
        let clients = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (r, d, c, s) = (
            reader.clone(),
            demand.clone(),
            clients.clone(),
            stop.clone(),
        );
        let worker = Some(thread::spawn(move || run(r, d, c, s)));
        Self {
            reader,
            demand,
            clients,
            stop,
            worker,
            socket: None,
        }
    }
}
impl SpectrumService {
    pub fn update(&self, visible: bool, playing: bool, source: VisualizerSource) {
        let next = Demand {
            visible,
            playing,
            source,
        };
        let mut demand = self.demand.lock().unwrap();
        if *demand != next {
            *demand = next;
            if let Some(worker) = &self.worker {
                worker.thread().unpark();
            }
        }
    }
    pub fn reader(&self) -> SpectrumReader {
        self.reader.clone()
    }
    pub fn bind_socket(&mut self, path: &Path) -> Result<(), String> {
        let reader = self.reader.clone();
        self.socket = Some(socket::Server::bind(
            path,
            move || {
                let frame = reader.latest();
                (frame.sequence, frame)
            },
            self.clients.clone(),
        )?);
        Ok(())
    }
}
impl Drop for SpectrumService {
    fn drop(&mut self) {
        self.socket.take();
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.worker.take() {
            t.thread().unpark();
            let _ = t.join();
        }
    }
}
fn run(
    reader: SpectrumReader,
    demand: Arc<Mutex<Demand>>,
    clients: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
) {
    let started = Instant::now();
    let mut frame = SpectrumFrame::default();
    let mut capture = None::<capture::Capture>;
    let mut dsp = None::<Dsp>;
    let mut selected = None::<String>;
    let mut retry = Instant::now();
    let mut pcm = [0.0; 1600];
    while !stop.load(Ordering::Acquire) {
        let demand = demand.lock().unwrap().clone();
        let needed = demand.visible || clients.load(Ordering::Acquire) > 0;
        let name = match &demand.source {
            VisualizerSource::PipeWire(n) => Some(n.clone()),
            _ => None,
        };
        if selected != name {
            capture = None;
            dsp = None;
            frame.generation += 1;
            frame.levels.fill(0);
            selected = name.clone();
            retry = Instant::now();
        }
        frame.message = None;
        if !needed {
            capture = None;
            dsp = None;
            frame.state = "idle";
            frame.levels.fill(0);
        } else if let VisualizerSource::Unsupported(output) = &demand.source {
            capture = None;
            dsp = None;
            frame.state = "unavailable";
            frame.levels.fill(0);
            frame.message = Some(format!("Spectrum requires PipeWire; mpv is using {output}"));
        } else if name.is_none() {
            capture = None;
            dsp = None;
            frame.state = "waiting";
            frame.levels.fill(0);
            frame.message = Some("Waiting for PipeWire playback".into());
        } else if !demand.playing {
            frame.state = "paused";
            for v in &mut frame.levels {
                *v = (*v as f64 * 0.75_f64.powf(2.0 / 3.0)) as u16;
            }
            if frame.levels.iter().all(|v| *v == 0) {
                capture = None;
                dsp = None;
            }
        } else if let Some(name) = name {
            if capture.is_none() && Instant::now() >= retry {
                frame.generation += 1;
                frame.levels.fill(0);
                capture = Some(capture::Capture::new(name));
            }
            frame.state = "waiting";
            if let Some(c) = capture.as_ref() {
                match c.state.load(Ordering::Acquire) {
                    2 | 3 => {
                        frame.state = "unavailable";
                        frame.message = Some(
                            if c.state.load(Ordering::Acquire) == 3 {
                                "Unsupported PipeWire PCM format"
                            } else {
                                "PipeWire capture disconnected"
                            }
                            .into(),
                        );
                        capture = None;
                        dsp = None;
                        retry = Instant::now() + Duration::from_millis(1500);
                        frame.levels.fill(0);
                    }
                    1 => {
                        if c.overflow.swap(false, Ordering::AcqRel) {
                            dsp = None;
                            frame.generation += 1;
                            frame.levels.fill(0);
                        }
                        // Retain only recent PCM; latency must never grow with worker delays.
                        while c.samples.len() > pcm.len() {
                            c.samples.pop();
                        }
                        let mut count = 0;
                        while count < pcm.len() {
                            let Some(v) = c.samples.pop() else {
                                break;
                            };
                            pcm[count] = downmix(v);
                            count += 1;
                        }
                        if dsp.is_none() {
                            dsp = Dsp::new().ok();
                        }
                        if let Some(dsp) = dsp.as_mut() {
                            frame.levels = dsp.process(&mut pcm[..count]);
                            frame.state = "running";
                        } else {
                            frame.state = "unavailable";
                            frame.message = Some("Cannot initialize cavacore".into());
                        }
                    }
                    _ => {}
                }
            } else if Instant::now() < retry {
                frame.state = "unavailable";
                frame.message = Some("Waiting to retry PipeWire capture".into());
            }
        }
        frame.sequence += 1;
        frame.timestamp_us = started.elapsed().as_micros() as u64;
        *reader.0.lock().unwrap() = frame.clone();
        thread::park_timeout(if needed {
            Duration::from_secs_f64(1.0 / 30.0)
        } else {
            Duration::from_millis(250)
        });
    }
}
fn downmix(frame: [u8; 4]) -> f64 {
    let l = i16::from_le_bytes([frame[0], frame[1]]);
    let r = i16::from_le_bytes([frame[2], frame[3]]);
    (f64::from(l) + f64::from(r)) / 2.0
}

unsafe extern "C" {
    fn deck_dsp_new() -> *mut std::ffi::c_void;
    fn deck_dsp_process(p: *mut std::ffi::c_void, input: *mut f64, count: i32, output: *mut f64);
    fn deck_dsp_free(p: *mut std::ffi::c_void);
}
// FFTW's planner/destructor must be serialized across services and parallel tests.
static PLANNER: Mutex<()> = Mutex::new(());
struct Dsp(std::ptr::NonNull<std::ffi::c_void>);
impl Dsp {
    fn new() -> Result<Self, String> {
        let _guard = PLANNER.lock().unwrap(); // SAFETY: fixed parameters are valid and the returned plan has one owner.
        std::ptr::NonNull::new(unsafe { deck_dsp_new() })
            .map(Self)
            .ok_or("cavacore initialization failed".into())
    }
    fn process(&mut self, pcm: &mut [f64]) -> Vec<u16> {
        let mut out = [0.0; BARS];
        assert!(pcm.len() <= 1600);
        // SAFETY: live, exclusively owned plan; buffers satisfy the shim sizes.
        unsafe {
            deck_dsp_process(
                self.0.as_ptr(),
                pcm.as_mut_ptr(),
                pcm.len() as i32,
                out.as_mut_ptr(),
            );
        }
        out.map(|v| {
            if v.is_finite() {
                (v.clamp(0.0, 1.0) * 1000.0) as u16
            } else {
                0
            }
        })
        .to_vec()
    }
}
impl Drop for Dsp {
    fn drop(&mut self) {
        let _guard = PLANNER.lock().unwrap(); // SAFETY: exclusively owned plan, freed exactly once.
        unsafe {
            deck_dsp_free(self.0.as_ptr());
        }
    }
}

#[cfg(test)]
mod tests;
