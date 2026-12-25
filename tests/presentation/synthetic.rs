//! The synthetic adapter owns surface actions and the expectations for its tree.
use super::{
    action::Action,
    common::{binary, driver::ManagedChild},
    control::Picture,
    pixels::Reference,
    *,
};
use serde_json::json;
use std::{
    io::{Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::Stdio,
};
use tessera_telemetry::DiagnosisReport;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Mapped,
    Clear,
    Opaque,
    Alpha,
    Restored,
    Removed,
    Remapped,
}
const TIMELINE: [(Phase, Action); 4] = [
    (Phase::Clear, Action::Hide),
    (Phase::Opaque, Action::Opaque),
    (Phase::Alpha, Action::Alpha),
    (Phase::Restored, Action::Hide),
];

struct Producer {
    child: ManagedChild,
    channel: UnixStream,
}
impl Producer {
    fn start(session: &Session, picture: &Picture) -> Result<Self> {
        let (channel, peer) = UnixStream::pair()?;
        channel.set_read_timeout(Some(Duration::from_secs(8)))?;
        channel.set_write_timeout(Some(Duration::from_secs(2)))?;
        let child = ManagedChild::spawn(
            session
                .client(binary("tessera-window-pace"))
                .arg("--presentation")
                .arg(serde_json::to_string(picture)?)
                .stdin(Stdio::from(OwnedFd::from(peer)))
                .stdout(Stdio::null()),
        )?;
        Ok(Self { child, channel })
    }
    fn send(&mut self, action: Action) -> Result<u64> {
        self.channel.write_all(&[action as u8])?;
        let mut bytes = [0; 8];
        self.channel
            .read_exact(&mut bytes)
            .map_err(|e| format!("fixture did not acknowledge {action:?}: {e}"))?;
        Ok(u64::from_be_bytes(bytes))
    }
    fn finish(mut self) -> Result<()> {
        self.channel.write_all(&[Action::Quit as u8])?;
        if !self.child.wait_exit(Duration::from_secs(4))?.success() {
            return Err("fixture failed".into());
        }
        Ok(())
    }
}

fn verify(report: &DiagnosisReport, scene: Scene, id: u64, path: Option<&str>) -> Result<()> {
    if report.frames_submitted == 0
        || path.is_some_and(|p| report.submitted_by_path.get(p) != Some(&report.frames_submitted))
    {
        return Err(format!(
            "expected active {path:?}, observed {:?}",
            report.submitted_by_path
        )
        .into());
    }
    let inputs = &report.dmabuf_inputs;
    if scene.format == Format::Shm {
        if !inputs.is_empty() {
            return Err("unexpected DMA-BUF on SHM scene".into());
        }
    } else {
        let role = if scene.layout == Layout::Root {
            "root"
        } else {
            "child"
        };
        let format = serde_json::to_value(scene.format)?;
        let suffix = format!(
            " {} {} modifier=0x0",
            role,
            format.as_str().ok_or("invalid format")?
        );
        if inputs.is_empty()
            || !inputs
                .keys()
                .all(|s| s.starts_with(&format!("window={id} ")) && s.ends_with(&suffix))
        {
            return Err(format!("unexpected inputs {inputs:?}").into());
        }
    }
    Ok(())
}

pub fn run(session: &mut Session, options: &Options, scene: Scene, repetition: u32) -> Result<()> {
    let logical = session.geometry.logical_size();
    let size = if scene.fullscreen {
        (logical.w, logical.h)
    } else {
        (480, 300)
    };
    let mut client = Producer::start(
        session,
        &Picture {
            scene,
            card: options.card.clone(),
            size,
        },
    )
    .map_err(|e| format!("start presentation producer: {e}"))?;
    if client.send(Action::Frame)? != 1 {
        return Err("missing first commit".into());
    }
    let window = session.wait_window(|w| {
        w.state.fullscreen == scene.fullscreen
            && (w.size.w, w.size.h) == size
            && w.app_id.as_deref() == Some("org.tessera.Presentation")
    })?;
    let reference = Reference {
        window,
        geometry: session.geometry,
        layout: scene.layout,
    };
    let capture = |session: &mut Session, phase, serial| -> Result<()> {
        if options.mode == Mode::Test {
            reference.capture(session, phase, serial)?;
        }
        Ok(())
    };
    capture(session, Phase::Mapped, 1)?;
    // The first presentation acknowledges mapping, not the end of Shell motion.
    // Keep that work visible with a stationary producer before timing playback.
    if options.mode == Mode::Bench {
        let (sample, start, end) =
            observe::sample(session, 1, &[], || client.send(Action::Serial))?;
        if (start, end) != (1, 1) {
            return Err("mapped producer advanced before playback".into());
        }
        sample.emit(
            session,
            options.mode,
            repetition,
            "mapped",
            json!({"scene":scene,"commits":0}),
        );
    }
    for (phase, action) in TIMELINE {
        if options.mode == Mode::Demo {
            eprintln!("{scene:?} {phase:?}");
        }
        if phase != Phase::Clear {
            client.send(action)?;
        }
        client.send(Action::Play)?;
        let (sample, start, end) = observe::sample(session, options.seconds, &[], || {
            client.send(Action::Serial)
        })?;
        if end <= start {
            return Err("producer stalled".into());
        }
        if options.mode == Mode::Test || phase == Phase::Restored {
            let serial = client.send(Action::Pause)?;
            capture(session, phase, serial)?;
            if options.mode == Mode::Test && client.send(Action::Serial)? != serial {
                return Err("pause changed serial".into());
            }
        }
        let path = if matches!(options.desktop, super::Desktop::Headless(_)) {
            Some("composited")
        } else if matches!(phase, Phase::Clear | Phase::Restored) {
            options.clear.as_deref()
        } else {
            options.covered.as_deref()
        };
        verify(&sample.report, scene, reference.window.id.0, path)?;
        if options.mode == Mode::Demo {
            eprintln!(
                "{:?} in {} ms",
                sample.report.submitted_by_path, sample.report.duration_ms
            );
        }
        sample.emit(
            session,
            options.mode,
            repetition,
            &format!("{phase:?}").to_lowercase(),
            json!({"scene":scene,"commits":end-start}),
        );
    }
    if scene.layout != Layout::Root {
        capture(session, Phase::Removed, client.send(Action::Remove)?)?;
        if options.mode == Mode::Demo {
            sleep(Duration::from_millis(400));
        }
        capture(session, Phase::Remapped, client.send(Action::Frame)?)?;
        if options.mode == Mode::Demo {
            sleep(Duration::from_millis(400));
        }
    }
    client.finish()
}

#[test]
fn input_identity_is_independent_of_submission_counts() {
    use tessera_telemetry::{DiagnosticProfile, FlightEvent, diagnose_snapshot};
    let profile = DiagnosticProfile::DirectScanout;
    let scene = Scene {
        format: Format::Nv12,
        layout: Layout::Child,
        fps: 30,
        fullscreen: false,
    };
    let mut snap = observe::test_snapshot();
    assert!(verify(&diagnose_snapshot(profile, &snap), scene, 7, None).is_err());
    let input = FlightEvent::dmabuf_input(2, 7, 0, 1, u32::from_le_bytes(*b"NV12"), false);
    snap.events.extend([input, input]);
    let report = diagnose_snapshot(profile, &snap);
    assert!(verify(&report, scene, 7, Some("composited")).is_ok());
    assert!(verify(&report, scene, 7, Some("overlay")).is_err());
    assert!(verify(&report, scene, 70, None).is_err());
    assert!(
        verify(
            &report,
            Scene {
                layout: Layout::Root,
                ..scene
            },
            7,
            None
        )
        .is_err()
    );
    assert!(
        verify(
            &report,
            Scene {
                format: Format::Shm,
                ..scene
            },
            7,
            None
        )
        .is_err()
    );
}
