//! PipeWire resources are created and destroyed on their own loop thread.
use crossbeam_queue::ArrayQueue;
use pipewire::{self as pw, properties::properties, spa};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

pub(super) struct Capture {
    pub samples: Arc<ArrayQueue<[u8; 4]>>,
    pub overflow: Arc<AtomicBool>,
    pub state: Arc<AtomicU8>, // 0 waiting, 1 PCM arriving, 2 error, 3 unsupported format
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl Capture {
    pub fn new(name: String) -> Self {
        let samples = Arc::new(ArrayQueue::new(8192));
        let overflow = Arc::new(AtomicBool::new(false));
        let state = Arc::new(AtomicU8::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (q, o, s, t) = (
            samples.clone(),
            overflow.clone(),
            state.clone(),
            stop.clone(),
        );
        let thread = std::thread::spawn(move || {
            if run(name, q, o, s.clone(), t).is_err() {
                s.store(2, Ordering::Release);
            }
        });
        Self {
            samples,
            overflow,
            state,
            stop,
            thread: Some(thread),
        }
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
struct Data {
    valid: bool,
    samples: Arc<ArrayQueue<[u8; 4]>>,
    overflow: Arc<AtomicBool>,
    state: Arc<AtomicU8>,
}
fn run(
    name: String,
    samples: Arc<ArrayQueue<[u8; 4]>>,
    overflow: Arc<AtomicBool>,
    state: Arc<AtomicU8>,
    stop: Arc<AtomicBool>,
) -> Result<(), Box<dyn std::error::Error>> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;
    let failed = Rc::new(Cell::new(false));
    let f = failed.clone();
    let _core_listener = core
        .add_listener_local()
        .error(move |_, _, _, _| f.set(true))
        .register();
    let registry = core.get_registry_rc()?;
    let target = Rc::new(std::cell::RefCell::new(None::<(u32, String)>));
    let lost = Rc::new(Cell::new(false));
    let (found, removed, gone) = (target.clone(), target.clone(), lost.clone());
    let _registry_listener = registry
        .add_listener_local()
        .global(move |obj| {
            if obj.type_ != pw::types::ObjectType::Node {
                return;
            }
            if let Some(props) = obj.props.as_ref()
                && props.get("node.name") == Some(name.as_str())
                && props.get("media.class") == Some("Stream/Output/Audio")
                && let Some(serial) = props.get("object.serial")
            {
                *found.borrow_mut() = Some((obj.id, serial.to_owned()));
            }
        })
        .global_remove(move |id| {
            if removed.borrow().as_ref().is_some_and(|t| t.0 == id) {
                gone.set(true);
            }
        })
        .register();
    while target.borrow().is_none() && !stop.load(Ordering::Acquire) && !failed.get() {
        mainloop
            .loop_()
            .iterate(pw::loop_::Timeout::Finite(Duration::from_millis(100)));
    }
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let serial = target
        .borrow()
        .as_ref()
        .ok_or("PipeWire disconnected")?
        .1
        .clone();
    let stream = pw::stream::StreamBox::new(
        &core,
        "ormancy-spectrum",
        properties! {
            "media.type"=>"Audio", "media.category"=>"Capture", "media.role"=>"Music",
            "target.object"=>serial, "node.passive"=>"true", "node.dont-reconnect"=>"true",
            "stream.dont-remix"=>"false",
        },
    )?;
    let data = Data {
        valid: false,
        samples,
        overflow,
        state: state.clone(),
    };
    let _listener = stream
        .add_local_listener_with_user_data(data)
        .state_changed(|_, d, _, s| {
            if matches!(s, pw::stream::StreamState::Error(_)) {
                d.state.store(2, Ordering::Release);
            }
        })
        .param_changed(|_, d, id, param| {
            if id != spa::param::ParamType::Format.as_raw() {
                return;
            }
            d.valid = false;
            if let Some(param) = param {
                let mut info = spa::param::audio::AudioInfoRaw::new();
                if info.parse(param).is_ok() {
                    d.valid = info.format() == spa::param::audio::AudioFormat::S16LE
                        && info.rate() == 48000
                        && info.channels() == 2;
                }
            }
            if !d.valid {
                d.state.store(3, Ordering::Release);
            }
        })
        .process(|stream, d| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            if !d.valid {
                return;
            }
            let Some(data) = buffer.datas_mut().first_mut() else {
                return;
            };
            let offset = data.chunk().offset() as usize;
            let size = data.chunk().size() as usize;
            if let Some(bytes) = data.data()
                && let Some(bytes) = bytes.get(offset..offset.saturating_add(size))
            {
                for frame in bytes.as_chunks::<4>().0 {
                    if d.samples.force_push(*frame).is_some() {
                        d.overflow.store(true, Ordering::Release);
                    }
                }
                if size > 0 {
                    d.state.store(1, Ordering::Release);
                }
            }
        })
        .register()?;
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::S16LE);
    info.set_rate(48000);
    info.set_channels(2);
    let obj = spa::pod::Object {
        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: spa::param::ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    };
    let values = spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(obj),
    )?
    .0
    .into_inner();
    let mut params = [spa::pod::Pod::from_bytes(&values).ok_or("invalid PCM format pod")?];
    stream.connect(
        spa::utils::Direction::Input,
        None,
        pw::stream::StreamFlags::AUTOCONNECT
            | pw::stream::StreamFlags::MAP_BUFFERS
            | pw::stream::StreamFlags::RT_PROCESS,
        &mut params,
    )?;
    while !stop.load(Ordering::Acquire)
        && !failed.get()
        && !lost.get()
        && state.load(Ordering::Acquire) < 2
    {
        mainloop
            .loop_()
            .iterate(pw::loop_::Timeout::Finite(Duration::from_millis(100)));
    }
    if !stop.load(Ordering::Acquire) {
        state.store(2, Ordering::Release);
    }
    Ok(())
}
