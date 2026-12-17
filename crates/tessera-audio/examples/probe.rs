//! Exercise recovery, cold and warm scheduling, and cancellation on a private sink.
use std::{sync::Arc, time::Duration};
use tessera_audio::{Playback, Priority, RATE};

struct ProbeLog;

impl log::Log for ProbeLog {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.target() == "tessera_audio"
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!("{}", record.args());
        }
    }

    fn flush(&self) {}
}

fn main() -> std::io::Result<()> {
    let runtime = std::env::var_os("PIPEWIRE_RUNTIME_DIR").map(std::path::PathBuf::from);
    if !runtime.is_some_and(|dir| dir.join("control").exists() && !dir.join("pipewire-0").exists())
        || std::env::var_os("PIPEWIRE_REMOTE").is_some()
    {
        return Err(std::io::Error::other(
            "run via tests/playback.sh with an isolated runtime",
        ));
    }
    log::set_logger(&ProbeLog).map_err(|_| std::io::Error::other("logger unavailable"))?;
    log::set_max_level(log::LevelFilter::Debug);
    let p = Playback::start(|| {})?;
    let samples: Arc<[i16]> = (0..RATE / 10)
        .map(|i| ((i as f32 * std::f32::consts::TAU / 80.).sin() * 4000.) as i16)
        .collect();
    // Exercise a missing server first, then wait for the isolated sink.
    p.submit(samples.clone(), Priority::Interaction, 50);
    let mut ready = String::new();
    std::io::stdin().read_line(&mut ready)?;
    if ready.trim() != "ready" {
        return Err(std::io::Error::other("missing sink readiness signal"));
    }
    p.submit(samples.clone(), Priority::Interaction, 50);
    std::thread::sleep(Duration::from_millis(1200));
    let target = std::time::Instant::now() + Duration::from_millis(150);
    let _cue = p
        .schedule(target, samples.clone(), 50)
        .ok_or_else(|| std::io::Error::other("cue rejected"))?;
    std::thread::sleep(Duration::from_millis(400));
    let _warm = p
        .schedule(target + Duration::from_millis(400), samples.clone(), 50)
        .ok_or_else(|| std::io::Error::other("warm cue rejected"))?;
    std::thread::sleep(Duration::from_millis(400));
    let cancelled = p
        .schedule(
            std::time::Instant::now() + Duration::from_millis(100),
            samples,
            50,
        )
        .ok_or_else(|| std::io::Error::other("cancellation probe rejected"))?;
    drop(cancelled);
    std::thread::sleep(Duration::from_millis(400));
    Ok(())
}
