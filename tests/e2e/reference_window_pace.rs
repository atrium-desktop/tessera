//! Drive the same shm binary used on VT2, one presentation at a time.
//! The oracle reads pixels from the compositor and does not use client logs.
use std::fs;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::common::poll::wait_until;
use serde_json::Value;
use tessera_desktop::output::{OutputGeometry, OutputMode};
use tessera_wayland::{PresentedSurfaces, Server};

use super::pace_client::Probe;

fn picture(server: &Server) -> Option<(usize, u64, usize)> {
    let frames = server.toplevel_frames();
    let [f] = frames.as_slice() else { return None };
    assert_eq!((f.width, f.height), (256, 128));
    let mut number = 0;
    for bit in 0..20 {
        let pixel = 4 * (60 * f.width as usize + 18 + 10 * bit);
        match f.pixels[pixel..pixel + 3] {
            [255, 255, 255] => number |= 1 << bit,
            [0, 0, 0] => (),
            ref rgb => panic!("invalid frame marker at bit {bit}: {rgb:?}"),
        }
    }
    Some((f.id, f.generation, number))
}

fn start(work: &Path, count: usize) -> (Server, Probe, PathBuf) {
    let trace = work.join("client.jsonl");
    let mut server = Server::new_without_listener().unwrap();
    server.set_output_geometry(OutputGeometry {
        mode: OutputMode {
            width: 640,
            height: 480,
            refresh_mhz: 120_000,
        },
        ..Default::default()
    });
    let socket = OwnedFd::from(server.connect_client().unwrap());
    let child = Probe(
        Command::new(env!("CARGO_BIN_EXE_tessera-window-pace"))
            .args(["--frames", &count.to_string()])
            .env("WAYLAND_SOCKET", "0")
            .env_remove("WAYLAND_DISPLAY")
            .env("XDG_RUNTIME_DIR", work)
            .stdin(Stdio::from(socket))
            .stdout(fs::File::create(&trace).unwrap())
            .stderr(fs::File::create(work.join("client.stderr")).unwrap())
            .spawn()
            .unwrap(),
    );
    (server, child, trace)
}

fn records(trace: &Path) -> Vec<Value> {
    fs::read_to_string(trace)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}

#[test]
fn numbered_pixels_follow_visible_callbacks_through_final_feedback() {
    const COUNT: usize = 18; // Cross four bit boundaries and reuse the buffer pool.
    // Run the production logger in a private process. Setting its global
    // filter or redirecting stderr in the suite would race unrelated tests.
    const WORK: &str = "TESSERA_TEST_WINDOW_PACE_DIR";
    if let Some(work) = std::env::var_os(WORK) {
        tessera_env::init("warn");
        drive_numbered_pixels(Path::new(&work), COUNT);
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let trace = work.path().join("compositor.log");
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "reference_window_pace::numbered_pixels_follow_visible_callbacks_through_final_feedback", "--nocapture"])
        .env(WORK, work.path())
        .env("RUST_LOG", "warn,tessera::app_frame=trace,tessera::scanout=trace")
        .env("TESSERA_LOG_FORMAT", "json")
        .stderr(fs::File::create(&trace).unwrap())
        .output().unwrap();
    assert!(
        child.status.success(),
        "{}",
        fs::read_to_string(&trace).unwrap()
    );
    let result = Command::new("python3")
        .arg("-B")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/analyze-window-pace.py"))
        .arg(trace)
        .arg("--reference")
        .arg(work.path().join("client.jsonl"))
        .args(["--wayland-only", "--refresh-mhz", "120000"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let summary: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(summary["scope"], "wayland");
    assert_eq!(summary["frames"], COUNT);
}

fn drive_numbered_pixels(work: &Path, count: usize) {
    let (mut server, mut child, _) = start(work, count);
    let start_ms = server.monotonic_ms();
    let mut generation = None;
    for expected in 1..=count {
        let mut sampled = None;
        assert!(
            wait_until(Duration::from_secs(3), || {
                server.dispatch();
                assert!(
                    child.0.try_wait().unwrap().is_none(),
                    "client exited before frame {expected}: {}",
                    fs::read_to_string(work.join("client.stderr")).unwrap()
                );
                sampled = picture(&server);
                sampled.is_some_and(|(_, g, _)| Some(g) != generation)
            }),
            "missing frame {expected}"
        );
        let (surface, next_generation, number) = sampled.unwrap();
        assert_eq!(number, expected);
        generation = Some(next_generation);
        if expected == 5 {
            // Dispatch the socket while withholding feedback and callback.
            // The previous pixels and generation must persist across polls.
            for _ in 0..3 {
                std::thread::sleep(Duration::from_millis(1));
                server.dispatch();
                assert_eq!(picture(&server), sampled);
            }
        }
        server.acknowledge_presented_surface_damage([&surface], false);
        let callbacks = server.send_frame_callbacks(
            start_ms.wrapping_add((expected * 1000 / 120) as u32),
            PresentedSurfaces::Sampled {
                ids: &[surface],
                drew_preview_sources: false,
            },
        );
        assert_eq!(callbacks, usize::from(expected < count));
        server.release_retired_buffers_on_outputs(None, &[]);
    }
    assert!(
        wait_until(Duration::from_secs(3), || {
            server.dispatch();
            child.0.try_wait().unwrap().is_some_and(|s| {
                assert!(s.success());
                true
            })
        }),
        "client did not finish after its final presentation"
    );
}

#[test]
fn a_disconnect_preserves_the_outstanding_commit() {
    let work = tempfile::tempdir().unwrap();
    let (mut server, mut child, trace) = start(work.path(), 8);
    assert!(wait_until(Duration::from_secs(3), || {
        server.dispatch();
        picture(&server).is_some_and(|(_, _, n)| n == 1)
    }));
    // The same interruption used by the VT runner on timeout. No callback or
    // feedback has been delivered for the outstanding first picture.
    drop(server);
    assert!(wait_until(Duration::from_secs(3), || child
        .0
        .try_wait()
        .unwrap()
        .is_some()));
    assert!(!child.0.wait().unwrap().success());
    let rows = records(&trace);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["frames"], 8);
    assert_eq!(rows[0]["submitted"], 1);
    assert_eq!(rows[0]["completed"], 0);
    assert_eq!(rows[1]["serial"], 1);
    assert!(rows[1]["commit_ns"].is_u64());
    assert!(rows[1]["received_ns"].is_null());
}

/// The same two processes as the live benchmark, driven one commit at a time.
/// No renderer, seat, compositor daemon, terminal or media decoder is involved.
#[test]
fn controlled_overlap_preserves_hidden_updates_and_partial_damage() {
    use std::io::{ErrorKind, Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use tessera_primitives::Rect;

    fn client(
        server: &mut Server,
        work: &Path,
        role: &str,
        width: &str,
        height: &str,
    ) -> (Probe, UnixStream) {
        let path = work.join(role);
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let socket = OwnedFd::from(server.connect_client().unwrap());
        let mut child = Probe(
            Command::new(env!("CARGO_BIN_EXE_tessera-window-pace"))
                .args(["--scene", role, width, height])
                .arg(path)
                .env("WAYLAND_SOCKET", "0")
                .env_remove("WAYLAND_DISPLAY")
                .env("XDG_RUNTIME_DIR", work)
                .stdin(Stdio::from(socket))
                .spawn()
                .unwrap(),
        );
        let mut connection = None;
        assert!(wait_until(Duration::from_secs(3), || {
            assert!(child.0.try_wait().unwrap().is_none());
            connection = listener.accept().ok();
            connection.is_some()
        }));
        let stream = connection.unwrap().0;
        stream.set_nonblocking(true).unwrap();
        (child, stream)
    }

    fn step(server: &mut Server, stream: &mut UnixStream, cmd: u8, count: u64) {
        stream.write_all(&[cmd]).unwrap();
        let mut ack = [0; 8];
        let mut n = 0;
        assert!(wait_until(Duration::from_secs(3), || {
            server.dispatch();
            match stream.read(&mut ack[n..]) {
                Ok(0) => panic!("scene client exited before acknowledgement"),
                Ok(len) => n += len,
                Err(e) if e.kind() == ErrorKind::WouldBlock => (),
                Err(e) => panic!("{e}"),
            }
            n == 8
        }));
        assert_eq!(u64::from_be_bytes(ack), count);
    }

    let work = tempfile::tempdir().unwrap();
    let mut server = Server::new_without_listener().unwrap();
    server.set_output_geometry(OutputGeometry {
        mode: OutputMode {
            width: 640,
            height: 480,
            refresh_mhz: 60000,
        },
        ..Default::default()
    });
    server.set_reduced_motion(true);
    let (_back, mut pattern) = client(&mut server, work.path(), "Pattern", "320", "200");
    step(&mut server, &mut pattern, b'F', 1);
    let (back, id) = {
        let f = &server.toplevel_frames()[0];
        (f.id, f.window.unwrap())
    };
    server.set_window_geometry(id, Rect::new(0, 0, 320, 200));
    let (_front, mut cover) = client(&mut server, work.path(), "Cover", "256", "160");
    step(&mut server, &mut cover, b'F', 1);
    let (front, id) = {
        let frames = server.toplevel_frames();
        let f = frames.iter().find(|f| f.id != back).unwrap();
        (f.id, f.window.unwrap())
    };
    server.set_window_geometry(id, Rect::new(24, 16, 256, 160));
    server.focus_surface_by_id(id);
    assert_eq!(server.client_surface_frame_order(), [back, front]);
    #[cfg(feature = "native")]
    let mut assess = {
        use tessera_composite::presentation::{
            ClientDamageTracker, DesktopOcclusion, SurfaceDamageFrame,
        };
        let mut tracker = ClientDamageTracker::default();
        let mut assess = move |server: &Server| {
            let frames = server.toplevel_frames();
            let stack =
                DesktopOcclusion::from_stack(&server.client_surface_frame_order(), &frames, &[]);
            tracker
                .assess_scene(
                    frames.iter().map(|f| f as &dyn SurfaceDamageFrame),
                    &[],
                    &stack,
                )
                .total
        };
        assess(&server);
        assess
    };
    server.acknowledge_presented_surface_damage([&back, &front], false);
    step(&mut server, &mut pattern, b'F', 2);
    #[cfg(feature = "native")]
    {
        // The real tracker must clip exactly the opaque interior, including
        // the one-pixel guard on each edge, even across protocol round trips.
        let tessera_composite::presentation::ClientDamage::Area(rects) = assess(&server) else {
            panic!("missing visible strips");
        };
        for y in 0..200 {
            for x in 0..320 {
                let covered = (25..279).contains(&x) && (17..175).contains(&y);
                let hits = rects
                    .iter()
                    .filter(|r| {
                        x >= r.origin.x
                            && x < r.origin.x + r.size.w
                            && y >= r.origin.y
                            && y < r.origin.y + r.size.h
                    })
                    .count();
                assert_eq!(hits, usize::from(!covered), "at ({x}, {y}) {rects:?}");
            }
        }
    }
    step(&mut server, &mut pattern, b'i', 2);
    let stable = server
        .toplevel_frames()
        .iter()
        .find(|f| f.id == back)
        .unwrap()
        .generation;
    for n in 2..=6 {
        server.acknowledge_presented_surface_damage([&back, &front], false);
        step(&mut server, &mut cover, b'C', n);
        let frames = server.toplevel_frames();
        let f = frames.iter().find(|f| f.id == front).unwrap();
        assert!(f.format_opaque);
        assert_eq!(f.pixels[0], 32 + n as u8);
        assert_eq!(f.pixels[64 * 4], 33);
        assert_eq!(f.damage, [Rect::new(0, 0, 64, 16)]);
        assert!(!f.damage_full);
        let v = frames.iter().find(|f| f.id == back).unwrap();
        assert_eq!(v.generation, stable);
        assert!(v.damage.is_empty() && !v.damage_full);
    }
    server.acknowledge_presented_surface_damage([&back, &front], false);
    step(&mut server, &mut cover, b'F', 7);
    let frames = server.toplevel_frames();
    let f = frames.iter().find(|f| f.id == front).unwrap();
    assert_eq!(f.pixels[64 * 4], 39);
    assert!(f.damage_full || f.damage == [Rect::new(0, 0, 256, 160)]);
    cover.write_all(b"q").unwrap();
    assert!(wait_until(Duration::from_secs(3), || {
        server.dispatch();
        server.client_surface_frame_order() == [back]
    }));
    let frames = server.toplevel_frames();
    assert_eq!(frames[0].generation, stable);
    assert_eq!(frames[0].pixels[(80 * 320 + 100) * 4], 34);
}
