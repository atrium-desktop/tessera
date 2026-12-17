//! A burst shares one default-route stream. Release it after the tail so
//! a quiet desktop cannot keep the device awake.
use super::*;
use pipewire as pw;
use pw::{properties::properties, spa};
use spa::pod::{Object, Pod, Value, serialize::PodSerializer};
use std::{cell::RefCell, rc::Rc};

pub(super) fn run(
    initial: Mixer,
    rx: &mpsc::Receiver<()>,
    pending: &Pending,
    epoch: &Arc<AtomicU64>,
) -> Result<(), Box<dyn std::error::Error>> {
    let main = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main, None)?;
    let core = context.connect_rc(None)?;
    let stream = pw::stream::StreamBox::new(
        &core,
        "Tessera Feedback",
        properties! {
            *pw::keys::MEDIA_TYPE => "Audio",
            *pw::keys::MEDIA_CATEGORY => "Playback",
            *pw::keys::MEDIA_ROLE => "Event",
            *pw::keys::NODE_LATENCY => "480/48000",
        },
    )?;
    let mixer = Rc::new(RefCell::new(initial));
    let shared = mixer.clone();
    let current = epoch.clone();
    // No RT_PROCESS flag. Callbacks run on this worker's main loop.
    let _listener = stream
        .add_local_listener::<()>()
        .process(move |stream, _| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let requested = buffer.requested() as usize;
            let Some(data) = buffer.datas_mut().first_mut() else {
                return;
            };
            let size = if let Some(bytes) = data.data() {
                let capacity = bytes.len() / 2;
                let frames = if requested == 0 {
                    capacity
                } else {
                    requested.min(capacity)
                };
                let latency = if shared
                    .borrow()
                    .voices
                    .iter()
                    .flatten()
                    .any(|v| v.cancelled.is_some() && v.offset == 0)
                {
                    output_latency(stream).unwrap_or_default()
                } else {
                    Duration::ZERO
                };
                shared.borrow_mut().render(
                    &mut bytes[..frames * 2],
                    Instant::now(),
                    current.load(Ordering::Acquire),
                    latency,
                );
                frames * 2
            } else {
                0
            };
            let chunk = data.chunk_mut();
            *chunk.offset_mut() = 0;
            *chunk.stride_mut() = 2;
            *chunk.size_mut() = size as u32;
        })
        .register()?;

    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::S16LE);
    info.set_rate(RATE as u32);
    info.set_channels(1);
    let mut positions = [0; spa::param::audio::MAX_CHANNELS];
    positions[0] = spa::sys::SPA_AUDIO_CHANNEL_MONO;
    info.set_position(positions);
    let format = Value::Object(Object {
        type_: spa::sys::SPA_TYPE_OBJECT_Format,
        id: spa::sys::SPA_PARAM_EnumFormat,
        properties: info.into(),
    });
    let bytes = PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &format)
        .map_err(|_| "cannot serialize audio format")?
        .0
        .into_inner();
    use pw::stream::{StreamFlags, StreamState};
    stream.connect(
        spa::utils::Direction::Output,
        None,
        StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
        &mut [Pod::from_bytes(&bytes).ok_or("invalid audio format")?],
    )?;

    let mut last = Instant::now();
    while last.elapsed() < Duration::from_millis(600) {
        if main
            .loop_()
            .iterate(pw::loop_::Timeout::Finite(Duration::from_millis(10)))
            < 0
            || matches!(
                stream.state(),
                StreamState::Error(_) | StreamState::Unconnected
            )
        {
            return Err("playback stream disconnected".into());
        }
        let now = Instant::now();
        let mut mix = mixer.borrow_mut();
        for slot in &mut mix.voices {
            if slot
                .as_ref()
                .is_some_and(|v| !v.valid(now, epoch.load(Ordering::Acquire)))
            {
                *slot = None;
            }
        }
        match rx.try_recv() {
            Ok(()) => pending.drain(&mut mix, now, epoch),
            Err(mpsc::TryRecvError::Empty) => (),
            Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
        }
        if mix.voices.iter().any(Option::is_some) {
            last = now;
        }
    }
    Ok(())
}

// PipeWire graph ticks and stream frames can have different rates.
// Subtract time elapsed since the graph sample (CLOCK_MONOTONIC).
fn output_latency(stream: &pw::stream::Stream) -> Option<Duration> {
    use rustix::time::{ClockId, clock_gettime};
    let time = stream.time().ok()?;
    let rate = time.rate();
    if rate.denom == 0 || rate.num == 0 || time.now() <= 0 {
        return None;
    }
    let now = clock_gettime(ClockId::Monotonic);
    let elapsed = (now.tv_sec * 1_000_000_000 + now.tv_nsec)
        .saturating_sub(time.now())
        .max(0);
    let graph =
        i128::from(time.delay()) * i128::from(rate.num) * 1_000_000_000 / i128::from(rate.denom);
    let frames = i128::from(time.queued()) + i128::from(time.buffered());
    let ns = graph + frames * 1_000_000_000 / RATE as i128 - i128::from(elapsed);
    Some(Duration::from_nanos(ns.clamp(0, 1_000_000_000) as u64))
}
