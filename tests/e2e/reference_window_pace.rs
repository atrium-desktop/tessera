//! Drive the same shm binary used on VT2, one presentation at a time.
//! The oracle reads pixels from the compositor and does not use client logs.
use crate::action::Action;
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

fn start(work: &Path, count: usize, replace_at: Option<usize>) -> (Server, Probe, PathBuf) {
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
    let mut command = Command::new(env!("CARGO_BIN_EXE_tessera-window-pace"));
    if let Some(index) = replace_at {
        command.args(["--replace-at", &index.to_string()]);
    }
    let child = Probe(
        command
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
        drive_numbered_pixels(Path::new(&work), COUNT, None);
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
    verify_wayland_trace(&trace, &work.path().join("client.jsonl"), COUNT, 120_000);
}

fn parse_kv_fields(text: &str) -> std::collections::HashMap<&str, &str> {
    text.split_whitespace()
        .filter_map(|token| token.split_once('='))
        .collect()
}

struct AppFrameEvent<'a> {
    mono_ns: u64,
    window: u64,
    app: &'a str,
    surface: u64,
    generation: u64,
    event: &'a str,
    detail: &'a str,
}

fn parse_app_frame(msg: &str) -> Option<AppFrameEvent<'_>> {
    let rest = msg.strip_prefix("mono_ns=")?;
    let (mono_str, rest) = rest.split_once(" window=")?;
    let (win_str, rest) = rest.split_once(" app=\"")?;
    let (app, rest) = rest.split_once("\" surface=")?;
    let (surf_str, rest) = rest.split_once(" generation=")?;
    let (gen_str, rest) = rest.split_once(" event=")?;
    let (event, detail) = rest.split_once(' ').unwrap_or((rest, ""));
    Some(AppFrameEvent {
        mono_ns: mono_str.parse().ok()?,
        window: win_str.parse().ok()?,
        app,
        surface: surf_str.parse().ok()?,
        generation: gen_str.parse().ok()?,
        event,
        detail,
    })
}

fn verify_wayland_trace(
    log_path: &Path,
    client_path: &Path,
    expected_frames: usize,
    refresh_mhz: u64,
) {
    use std::collections::{HashMap, HashSet};

    let client_rows = records(client_path);
    let header = &client_rows[0];
    let samples = &client_rows[1..];
    assert_eq!(header["format"], "tessera-window-pace-v1");
    assert_eq!(header["app_id"], "org.tessera.WindowPace");
    assert_eq!(header["clock_id"], 1);
    assert_eq!(header["frames"].as_u64(), Some(expected_frames as u64));
    assert_eq!(header["submitted"].as_u64(), Some(expected_frames as u64));
    assert_eq!(header["completed"].as_u64(), Some(expected_frames as u64));
    assert!(header["stall_at"].is_null());
    assert_eq!(samples.len(), expected_frames);
    let surface = header["surface"].as_u64().unwrap();
    let app_id = header["app_id"].as_str().unwrap();

    for (idx, sample) in samples.iter().enumerate() {
        let serial = (idx + 1) as u64;
        assert_eq!(sample["serial"].as_u64(), Some(serial));
        let trigger = sample["trigger_ns"].as_u64().unwrap();
        let commit = sample["commit_ns"].as_u64().unwrap();
        let feedback = sample["feedback_ns"].as_u64().unwrap();
        let received = sample["received_ns"].as_u64().unwrap();
        let refresh_ns = sample["refresh_ns"].as_u64().unwrap();
        assert!(0 < trigger && trigger <= commit && commit <= feedback && feedback <= received);
        assert!(
            (u128::from(refresh_ns) * u128::from(refresh_mhz)).abs_diff(1_000_000_000_000)
                <= 10_000_000_000,
            "frame {serial} refresh mismatch"
        );
    }

    let log_text = fs::read_to_string(log_path).unwrap();
    let messages: Vec<String> = log_text
        .lines()
        .filter(|line| line.starts_with('{'))
        .filter_map(|line| {
            let record: Value = serde_json::from_str(line).unwrap();
            (record["target"] == "tessera::app_frame" && record["level"] == "TRACE")
                .then(|| record["message"].as_str().unwrap().to_string())
        })
        .collect();

    let first_key = (
        samples[0]["feedback_ns"].as_u64().unwrap(),
        samples[0]["sequence"].as_u64().unwrap(),
        samples[0]["feedback"].as_u64().unwrap(),
    );
    let mut windows = HashSet::new();
    for msg in &messages {
        let Some(ev) = parse_app_frame(msg) else {
            continue;
        };
        if ev.app != app_id || ev.surface != surface || ev.event != "feedback" {
            continue;
        }
        let kv = parse_kv_fields(ev.detail);
        let key = (
            ev.mono_ns,
            kv["sequence"].parse::<u64>().unwrap(),
            kv["feedback"].parse::<u64>().unwrap(),
        );
        if key == first_key {
            windows.insert(ev.window);
        }
    }
    assert_eq!(
        windows.len(),
        1,
        "expected unique reference window in trace"
    );
    let window = *windows.iter().next().unwrap();

    let mut pending: HashMap<u64, (u64, u64, String)> = HashMap::new();
    let mut rows = Vec::new();
    let mut grants = Vec::new();
    for msg in &messages {
        let Some(ev) = parse_app_frame(msg) else {
            continue;
        };
        if ev.window != window || ev.surface != surface {
            continue;
        }
        let kv = parse_kv_fields(ev.detail);
        match ev.event {
            "commit" => {
                if let Some((_, after)) = ev.detail.split_once("feedback_ids=[")
                    && let Some((ids, _)) = after.split_once(']')
                {
                    for raw in ids.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        let id: u64 = raw.parse().unwrap();
                        assert!(
                            pending
                                .insert(
                                    id,
                                    (ev.mono_ns, ev.generation, kv["attachment"].to_string())
                                )
                                .is_none(),
                            "duplicate open commit for feedback {id}"
                        );
                    }
                }
            }
            "feedback" | "discard" => {
                let id: u64 = kv["feedback"].parse().unwrap();
                let (surface_commit_ns, commit_generation, attachment) =
                    pending.remove(&id).expect("missing commit for feedback");
                let sequence = kv.get("sequence").and_then(|v| v.parse::<u64>().ok());
                rows.push((
                    ev.event.to_string(),
                    attachment,
                    surface_commit_ns,
                    commit_generation,
                    ev.mono_ns,
                    sequence,
                    id,
                    ev.generation,
                ));
            }
            "callback" => {
                assert_eq!(kv.get("visible").copied(), Some("true"));
                assert_eq!(kv.get("count").copied(), Some("1"));
                grants.push((ev.mono_ns, ev.generation));
            }
            _ => {}
        }
    }

    assert_eq!(
        rows.len(),
        samples.len(),
        "server/client terminal event count mismatch"
    );
    for (idx, (sample, row)) in samples.iter().zip(&rows).enumerate() {
        let (
            outcome,
            attachment,
            surface_commit_ns,
            commit_generation,
            feedback_ns,
            sequence,
            feedback,
            generation,
        ) = row;
        assert_eq!(outcome, "feedback");
        assert_eq!(attachment, "buffer");
        assert_eq!(
            (*feedback_ns, sequence.unwrap(), *feedback),
            (
                sample["feedback_ns"].as_u64().unwrap(),
                sample["sequence"].as_u64().unwrap(),
                sample["feedback"].as_u64().unwrap(),
            )
        );
        assert!(
            sample["commit_ns"].as_u64().unwrap() <= *surface_commit_ns
                && *surface_commit_ns <= *feedback_ns
        );
        assert_eq!(*generation, commit_generation.wrapping_add(1));
        if idx > 0 {
            assert_eq!(*commit_generation, rows[idx - 1].7);
        }
    }
    assert_eq!(
        grants.len(),
        rows.len() - 1,
        "visible callback count mismatch"
    );
    for ((row, next_sample), (grant_ns, grant_gen)) in rows.iter().zip(&samples[1..]).zip(&grants) {
        assert_eq!(*grant_gen, row.7);
        assert!(row.2 <= *grant_ns && *grant_ns <= next_sample["trigger_ns"].as_u64().unwrap());
    }
}

#[test]
fn replacement_delivers_numbered_pixels_on_a_new_surface() {
    let work = tempfile::tempdir().unwrap();
    drive_numbered_pixels(work.path(), 24, Some(12));
}

fn drive_numbered_pixels(work: &Path, count: usize, replace_at: Option<usize>) {
    let (mut server, mut child, _) = start(work, count, replace_at);
    let start_ms = server.monotonic_ms();
    let mut previous = None;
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
                sampled.is_some_and(|(id, g, _)| Some((id, g)) != previous)
            }),
            "missing frame {expected}"
        );
        let (surface, next_generation, number) = sampled.unwrap();
        assert_eq!(number, expected);
        if let Some((last, _)) = previous {
            assert_eq!(last != surface, Some(expected) == replace_at);
        }
        previous = Some((surface, next_generation));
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
    let (mut server, mut child, trace) = start(work.path(), 8, None);
    assert!(wait_until(Duration::from_secs(3), || {
        server.dispatch();
        picture(&server).is_some_and(|(_, _, n)| n == 1)
    }));
    // Simulates an abrupt compositor disconnect on timeout. No callback or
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

    fn query(server: &mut Server, stream: &mut UnixStream, cmd: Action) -> u64 {
        stream.write_all(&[cmd as u8]).unwrap();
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
        u64::from_be_bytes(ack)
    }

    fn step(server: &mut Server, stream: &mut UnixStream, cmd: Action, count: u64) {
        assert_eq!(query(server, stream, cmd), count);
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
    step(&mut server, &mut pattern, Action::Frame, 1);
    let (back, id) = {
        let f = &server.toplevel_frames()[0];
        (f.id, f.window.unwrap())
    };
    server.set_window_geometry(id, Rect::new(0, 0, 320, 200));
    let (_front, mut cover) = client(&mut server, work.path(), "Cover", "256", "160");
    step(&mut server, &mut cover, Action::Frame, 1);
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
    step(&mut server, &mut pattern, Action::Frame, 2);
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
    step(&mut server, &mut pattern, Action::Serial, 2);
    step(&mut server, &mut pattern, Action::Pause, 2);
    let stable = server
        .toplevel_frames()
        .iter()
        .find(|f| f.id == back)
        .unwrap()
        .generation;
    for n in 2..=6 {
        server.acknowledge_presented_surface_damage([&back, &front], false);
        step(&mut server, &mut cover, Action::Patch, n);
        let frames = server.toplevel_frames();
        let f = frames.iter().find(|f| f.id == front).unwrap();
        assert!(f.format_opaque);
        for (index, pixel) in f.pixels.chunks_exact(4).enumerate() {
            let inside = (112..144).contains(&(index % 256)) && (64..96).contains(&(index / 256));
            let expected = if inside { 32 + n as u8 } else { 33 };
            assert_eq!(&pixel[..3], &[expected; 3], "pixel {index}");
        }
        assert_eq!(f.damage, [Rect::new(112, 64, 32, 32)]);
        assert!(!f.damage_full);
        let v = frames.iter().find(|f| f.id == back).unwrap();
        assert_eq!(v.generation, stable);
        assert!(v.damage.is_empty() && !v.damage_full);
    }
    server.acknowledge_presented_surface_damage([&back, &front], false);
    step(&mut server, &mut cover, Action::Frame, 7);
    let frames = server.toplevel_frames();
    let f = frames.iter().find(|f| f.id == front).unwrap();
    assert!(f.pixels.chunks_exact(4).all(|p| p[..3] == [39; 3]));
    assert!(f.damage_full || f.damage == [Rect::new(0, 0, 256, 160)]);
    // Check a timed frame after the initial command. A marker-only stream
    // would leave the rest of the window at its previous color.
    server.acknowledge_presented_surface_damage([&back, &front], false);
    step(&mut server, &mut cover, Action::Play, 8);
    // A counter read must leave streaming enabled. The next timed commit
    // can race the query, so use the acknowledged count as the baseline.
    let baseline = query(&mut server, &mut cover, Action::Serial);
    assert!(baseline >= 8);
    assert!(wait_until(Duration::from_secs(3), || {
        server.dispatch();
        let frames = server.toplevel_frames();
        let f = frames.iter().find(|f| f.id == front).unwrap();
        if f.pixels[0] == 32 + (baseline % 192) as u8 {
            return false;
        }
        assert!(f.pixels.chunks_exact(4).all(|p| p[..3] == [f.pixels[0]; 3]));
        assert!(f.damage_full || f.damage == [Rect::new(0, 0, 256, 160)]);
        true
    }));
    cover.write_all(b"q").unwrap();
    assert!(wait_until(Duration::from_secs(3), || {
        server.dispatch();
        server.client_surface_frame_order() == [back]
    }));
    let frames = server.toplevel_frames();
    assert_eq!(frames[0].generation, stable);
    assert_eq!(frames[0].pixels[(80 * 320 + 100) * 4], 34);
}
