use super::*;
use std::{
    io::{BufRead, BufReader},
    os::unix::net::UnixStream,
};
#[test]
fn dsp_silence_and_tone_are_finite_and_frequency_ordered() {
    fn peak(hz: f64) -> usize {
        let mut dsp = Dsp::new().unwrap();
        let mut levels = vec![];
        for block in 0..20 {
            let mut pcm: Vec<_> = (0..1600)
                .map(|i| {
                    ((block * 1600 + i) as f64 * hz * std::f64::consts::TAU / 48000.0).sin()
                        * 10000.0
                })
                .collect();
            levels = dsp.process(&mut pcm);
        }
        assert!(levels.iter().all(|v| *v <= 1000));
        assert!(levels.iter().any(|v| *v > 0));
        levels.iter().enumerate().max_by_key(|(_, v)| *v).unwrap().0
    }
    let mut dsp = Dsp::new().unwrap();
    assert!(dsp.process(&mut [0.0; 1600]).iter().all(|v| *v == 0));
    drop(dsp);
    assert!(peak(200.0) < peak(4000.0));
}
#[test]
fn socket_frames_permissions_demand_and_cleanup() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("spectrum.sock");
    let mut service = SpectrumService::default();
    service.bind_socket(&path).unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let mut second = SpectrumService::default();
    assert!(second.bind_socket(&path).is_err());
    drop(second);
    service.update(false, true, VisualizerSource::Unsupported("null".into()));
    let stream = UnixStream::connect(&path).unwrap();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut input = BufReader::new(stream);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let mut line = String::new();
        input.read_line(&mut line).unwrap();
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["version"], 1);
        assert_eq!(v["levels"].as_array().unwrap().len(), 128);
        if v["state"] == "unavailable" {
            break;
        }
        assert!(Instant::now() < deadline);
    }
    assert_eq!(service.clients.load(Ordering::Acquire), 1);
    drop(input);
    let deadline = Instant::now() + Duration::from_secs(3);
    while service.reader.latest().state != "idle" {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    drop(service);
    assert!(!path.exists());
}
#[test]
fn socket_cleanup_does_not_remove_replaced_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("spectrum.sock");
    let mut s = SpectrumService::default();
    s.bind_socket(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, "replacement").unwrap();
    drop(s);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "replacement");
}

#[test]
#[ignore = "requires a running PipeWire server and real mpv output"]
fn real_pipewire_isolation_recreation_and_subscriber_only_capture() {
    use crate::playback::{MpvPlayback, PlaybackBackend};
    use std::io::Write;
    fn wav(path: &Path, tone: bool) {
        let samples = 48000u32 * 30;
        let mut f = std::fs::File::create(path).unwrap();
        f.write_all(b"RIFF").unwrap();
        f.write_all(&(36 + samples * 2).to_le_bytes()).unwrap();
        f.write_all(b"WAVEfmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap();
        f.write_all(&48000u32.to_le_bytes()).unwrap();
        f.write_all(&96000u32.to_le_bytes()).unwrap();
        f.write_all(&2u16.to_le_bytes()).unwrap();
        f.write_all(&16u16.to_le_bytes()).unwrap();
        f.write_all(b"data").unwrap();
        f.write_all(&(samples * 2).to_le_bytes()).unwrap();
        for i in 0..samples {
            let v = if tone {
                ((i as f64 * 1000.0 * std::f64::consts::TAU / 48000.0).sin() * 500.0) as i16
            } else {
                0
            };
            f.write_all(&v.to_le_bytes()).unwrap();
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let silent = dir.path().join("silent.wav");
    let tone = dir.path().join("tone.wav");
    wav(&silent, false);
    wav(&tone, true);
    let mut other = MpvPlayback::with_output(Some("pipewire")).unwrap();
    other.load(&tone).unwrap();
    let mut own = MpvPlayback::with_output(Some("pipewire")).unwrap();
    own.load(&silent).unwrap();
    let mut service = SpectrumService::default();
    let path = dir.path().join("s.sock");
    service.bind_socket(&path).unwrap();
    let _client = UnixStream::connect(path).unwrap();
    fn pump(
        own: &mut MpvPlayback,
        other: &mut MpvPlayback,
        service: &SpectrumService,
        ready: impl Fn(&SpectrumFrame) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            own.poll_events();
            other.poll_events();
            service.update(false, true, own.visualizer_source());
            let frame = service.reader.latest();
            if ready(&frame) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{} {:?} max {:?}",
                frame.state,
                frame.message,
                frame.levels.iter().max()
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
    pump(&mut own, &mut other, &service, |f| f.state == "running");
    for _ in 0..30 {
        own.poll_events();
        other.poll_events();
        service.update(false, true, own.visualizer_source());
        thread::sleep(Duration::from_millis(33));
        assert!(
            service.reader.latest().levels.iter().all(|v| *v == 0),
            "other application's audio leaked"
        );
    }
    own.load(&tone).unwrap();
    pump(&mut own, &mut other, &service, |f| {
        f.levels.iter().any(|v| *v > 0)
    });
    own.set_paused(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        own.poll_events();
        service.update(false, false, own.visualizer_source());
        let frame = service.reader.latest();
        if frame.state == "paused" && frame.levels.iter().all(|v| *v == 0) {
            break;
        }
        assert!(Instant::now() < deadline, "pause did not fade to zero");
        thread::sleep(Duration::from_millis(20));
    }
    own.set_paused(false).unwrap();
    pump(&mut own, &mut other, &service, |f| {
        f.state == "running" && f.levels.iter().any(|v| *v > 0)
    });
    let generation = service.reader.latest().generation;
    own.stop().unwrap();
    own.poll_events();
    own.load(&tone).unwrap();
    pump(&mut own, &mut other, &service, |f| {
        f.generation > generation && f.levels.iter().any(|v| *v > 0)
    });
    own.stop().unwrap();
    service.update(false, false, VisualizerSource::Waiting);
    thread::sleep(Duration::from_millis(200));
    assert!(service.reader.latest().levels.iter().all(|v| *v == 0));
}

#[test]
fn subscriber_limit_and_stalled_client_do_not_block_service() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let mut s = SpectrumService::default();
    s.bind_socket(&path).unwrap();
    let mut clients = Vec::new();
    for _ in 0..16 {
        clients.push(UnixStream::connect(&path).unwrap());
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while s.clients.load(Ordering::Acquire) != 16 {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    let mut extra = UnixStream::connect(&path).unwrap();
    extra
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    use std::io::Read;
    assert_eq!(extra.read(&mut [0]).unwrap(), 0);
    let sequence = s.reader.latest().sequence;
    let deadline = Instant::now() + Duration::from_secs(12);
    while s.clients.load(Ordering::Acquire) != 0 {
        assert!(Instant::now() < deadline, "stalled clients not removed");
        thread::sleep(Duration::from_millis(50));
    }
    assert!(s.reader.latest().sequence > sequence);
    drop(clients);
}
