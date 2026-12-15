//! Read numbered Optics frames back from a listener-free Tessera display.
//! The regression grants callbacks one at a time. The timing run samples the
//! same client at independent deadlines, including slots with no new buffer.

use std::fs;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::pace_client::Probe;
use tessera_desktop::keybind::Keymap;
use tessera_desktop::output::{OutputGeometry, OutputMode};
use tessera_primitives::input::{ButtonState, InputEvent, SyntheticInputAction};
use tessera_primitives::{Point, WindowId};
use tessera_wayland::{PresentedSurfaces, Server};

fn build_probe(work: &Path) -> PathBuf {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/window-pace");
    let build = work.join("build");
    let mut setup = Command::new("meson");
    setup.arg("setup").arg(&build).arg(source);
    if std::env::var_os("CC").is_none() {
        setup.env("CC", "clang");
    }
    if let Some(dir) = std::env::var_os("OPTICS_BUILD_DIR") {
        let uninstalled = PathBuf::from(dir).join("meson-uninstalled");
        assert!(
            uninstalled.join("optics-app-uninstalled.pc").is_file(),
            "missing optics-app in {}",
            uninstalled.display()
        );
        let pkg_path = std::env::var_os("PKG_CONFIG_PATH").unwrap_or_default();
        let dirs = std::iter::once(uninstalled).chain(std::env::split_paths(&pkg_path));
        setup.env("PKG_CONFIG_PATH", std::env::join_paths(dirs).unwrap());
    }
    for cmd in [
        &mut setup,
        Command::new("meson").arg("compile").arg("-C").arg(&build),
    ] {
        let result = cmd.output().expect("run Meson for the Optics test client");
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }
    build.join("window-pace")
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
struct Buffer {
    surface: usize,
    window: WindowId,
    generation: u64,
    number: u8,
}

fn buffer(server: &Server) -> Option<Buffer> {
    let frames = server.toplevel_frames();
    let [surface] = frames.as_slice() else {
        return None;
    };
    if surface.width < 62 || surface.height < 16 {
        return None;
    }
    let mut number = 0;
    for bit in 0..9 {
        let offset = 4 * (12 * surface.width as usize + 11 + 6 * bit);
        let rgb = &surface.pixels[offset..offset + 3];
        let white = rgb.iter().all(|&v| v >= 240);
        if bit == 8 {
            if !white {
                return None;
            }
        } else if white {
            number |= 1 << bit;
        } else if rgb.iter().any(|&v| v > 15) {
            return None;
        }
    }
    Some(Buffer {
        surface: surface.id,
        window: surface.window?,
        generation: surface.generation,
        number,
    })
}

struct Replay {
    server: Server,
    probe: Probe,
    log: PathBuf,
    start_ms: u32,
    tick: u32,
}

impl Replay {
    fn start(binary: &Path, work: &Path, trace: Option<&Path>, delay_frame_120: bool) -> Self {
        let manifests = Path::new("/usr/share/vulkan/icd.d");
        let lavapipe = [
            format!("lvp_icd.{}.json", std::env::consts::ARCH),
            "lvp_icd.json".into(),
        ]
        .map(|name| manifests.join(name))
        .into_iter()
        .find(|path| path.is_file())
        .expect("the native pacing suite requires Mesa lavapipe");
        let mut server = Server::new_without_listener().unwrap();
        server.set_output_geometry(OutputGeometry {
            mode: OutputMode {
                width: 320,
                height: 240,
                refresh_mhz: 120_000,
            },
            ..Default::default()
        });
        let endpoint = OwnedFd::from(server.connect_client().unwrap());
        let log = work.join("client.log");
        let mut command = Command::new(binary);
        if delay_frame_120 {
            command.arg("--delay-frame-120");
        }
        command
            .env("XDG_RUNTIME_DIR", work)
            .env("XDG_CACHE_HOME", work)
            .env("XDG_CONFIG_HOME", work)
            .env("XDG_STATE_HOME", work)
            .env("HOME", work)
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/dev/null")
            .env_remove("WAYLAND_DISPLAY")
            .env("WAYLAND_SOCKET", "0")
            .stdin(Stdio::from(endpoint))
            .env_remove("DISPLAY")
            .env("VK_DRIVER_FILES", lavapipe)
            .env_remove("OPTICS_TRACE_PACE")
            .env_remove("OPTICS_TRACE_PACE_FD")
            .env_remove("OPTICS_TRACE_PACE_FILE")
            .stdout(Stdio::null())
            .stderr(fs::File::create(&log).unwrap());
        if let Some(path) = trace {
            assert!(
                !path.exists(),
                "Optics needs a new trace file: {}",
                path.display()
            );
            command
                .env("OPTICS_TRACE_PACE", "1")
                .env("OPTICS_TRACE_PACE_FILE", path);
        }
        let probe = Probe(command.spawn().unwrap());
        let start_ms = server.monotonic_ms();
        Self {
            server,
            probe,
            log,
            start_ms,
            tick: 0,
        }
    }

    fn pending(&mut self, accept: impl Fn(Buffer) -> bool) -> Buffer {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.server.dispatch();
            if self.server.frame_callbacks_pending()
                && let Some(frame) = buffer(&self.server)
                && accept(frame)
            {
                return frame;
            }
            let exited = self.probe.0.try_wait().unwrap();
            assert!(
                exited.is_none() && Instant::now() < deadline,
                "no marked buffer and callback at tick {}, exit {exited:?}, buffer {:?}\n{}",
                self.tick,
                buffer(&self.server),
                fs::read_to_string(&self.log).unwrap()
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn present(&mut self, previous: Buffer, time_ms: u32) -> usize {
        self.server
            .acknowledge_presented_surface_damage([&previous.surface], false);
        let sent = self.server.send_frame_callbacks(
            time_ms,
            PresentedSurfaces::Sampled {
                ids: &[previous.surface],
                drew_preview_sources: false,
            },
        );
        self.server.release_retired_buffers_on_outputs(None, &[]);
        sent
    }

    fn advance(&mut self, previous: Buffer) -> Buffer {
        self.tick += 1;
        let sent = self.present(previous, self.start_ms.wrapping_add(self.tick * 1000 / 120));
        assert!(sent > 0, "missing callback at tick {}", self.tick);
        self.pending(|_| true)
    }

    fn start_motion(&mut self, window: WindowId, key: u32) {
        self.server.focus_surface_by_id(window);
        self.server.forward_input(
            &[
                InputEvent::Key {
                    code: key,
                    state: ButtonState::Pressed,
                },
                InputEvent::Key {
                    code: key,
                    state: ButtonState::Released,
                },
            ],
            &Keymap::default(),
        );
    }

    fn assert_idle(&mut self, previous: Buffer) {
        for _ in 0..8 {
            assert_eq!(
                self.advance(previous),
                previous,
                "idle tick {} submitted pixels",
                self.tick
            );
        }
    }

    fn move_pointer(&mut self, window: WindowId) {
        let actions: Vec<_> = (32..48)
            .map(|x| SyntheticInputAction::PointerMove {
                position: Point { x, y: 29 },
            })
            .collect();
        let events = self
            .server
            .prepare_synthetic_input(window, &actions)
            .expect("motion inside the probe");
        self.server.forward_input(&events, &Keymap::default());
    }

    fn close(&mut self, window: WindowId) {
        self.server.close_toplevel(window);
        let mut status = None;
        assert!(
            crate::common::poll::wait_until(Duration::from_secs(5), || {
                self.server.dispatch();
                status = self.probe.0.try_wait().unwrap();
                status.is_some()
            }),
            "Optics client did not close"
        );
        assert!(
            status.unwrap().success(),
            "{}",
            fs::read_to_string(&self.log).unwrap()
        );
    }
}

#[test]
fn optics_motion_onset_delivers_each_numbered_buffer() {
    let work = tempfile::tempdir().unwrap();
    let binary = build_probe(work.path());
    let mut replay = Replay::start(&binary, work.path(), None, false);
    let mut last = replay.pending(|_| true);
    assert_eq!(last.number, 0);
    replay.assert_idle(last);
    replay.move_pointer(last.window);
    replay.assert_idle(last);
    assert!(
        fs::read_to_string(&replay.log)
            .unwrap()
            .lines()
            .any(|line| line == "pointer burst received"),
        "Optics did not receive the pointer motion"
    );

    for (key, frames, expected_misses) in [(30, 240, vec![]), (48, 8, vec![(4, 3)])] {
        replay.start_motion(last.window, key); // Linux KEY_A and KEY_B.
        let mut misses = Vec::new();
        for expected in 1..=frames {
            if expected == 60 {
                replay.move_pointer(last.window);
            }
            let next = replay.advance(last);
            assert_eq!(
                next.generation,
                last.generation + 1,
                "motion frame {expected}"
            );
            if next.number != expected {
                misses.push((expected, next.number));
            }
            last = next;
        }
        assert_eq!(misses, expected_misses);
        replay.assert_idle(last);
    }
    // Hold the outstanding bufferless callback. A posted main-loop task
    // reports the decision made in response to KEY_C before we give any
    // further grant. An expired timer cannot turn a failed decision into a pass.
    replay.start_motion(last.window, 46);
    let mut decision = None;
    assert!(
        crate::common::poll::wait_until(Duration::from_secs(5), || {
            replay.server.dispatch();
            decision = fs::read_to_string(&replay.log)
                .unwrap()
                .lines()
                .find_map(|line| line.strip_prefix("motion decision: ").map(str::to_owned));
            decision.is_some()
        }),
        "probe did not report its first motion decision"
    );
    assert_eq!(
        decision.as_deref(),
        Some("recorded=1"),
        "first real update waited for a callback on retained content"
    );
    let first = replay.pending(|frame| frame.generation != last.generation);
    assert_eq!((first.number, first.generation), (1, last.generation + 1));
    replay.close(first.window);
}

// Flush the previous grant, then wake on Wayland traffic or the absolute
// sampling deadline. Never drain newly queued requests after a late wakeup.
fn dispatch_until(server: &mut Server, due: u64) -> (u64, u64) {
    let mut fd = libc::pollfd {
        fd: server.event_loop_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let mut flushed = 0;
    let mut last = 0;
    let mut dispatch = true;
    loop {
        if tessera_wayland::monotonic_ns() >= due {
            break;
        }
        if dispatch {
            server.dispatch();
            last = tessera_wayland::monotonic_ns();
            if flushed == 0 {
                flushed = last;
            }
        }
        let remaining = due.saturating_sub(tessera_wayland::monotonic_ns());
        if remaining == 0 {
            break;
        }
        let timeout = libc::timespec {
            tv_sec: 0,
            tv_nsec: remaining as _,
        };
        // SAFETY: one live pollfd borrowed from the server, a valid timeout
        // shorter than one refresh period and no signal mask replacement.
        let ready = unsafe { libc::ppoll(&mut fd, 1, &timeout, std::ptr::null()) };
        if ready < 0 {
            let error = std::io::Error::last_os_error();
            assert_eq!(error.kind(), std::io::ErrorKind::Interrupted, "{error}");
        } else {
            assert_eq!(
                fd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL),
                0
            );
        }
        dispatch = ready > 0;
    }
    (flushed, last)
}

// Optional per-slot counters supplement perf switches. A switch out without
// preemption does not say when the task became runnable again. Keep procfs
// discovery, parsing allocations and serialization out of the measured loop.
struct TaskWait {
    id: String,
    counter: fs::File,
    samples: Vec<Option<u64>>,
}

impl TaskWait {
    fn open_all(pid: u32, samples: usize) -> Vec<Self> {
        let mut tasks = vec![("observer".to_owned(), PathBuf::from("/proc/thread-self"))];
        if let Ok(entries) = fs::read_dir(format!("/proc/{pid}/task")) {
            tasks.extend(entries.flatten().map(|entry| {
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    entry.path(),
                )
            }));
        }
        tasks
            .into_iter()
            .filter_map(|(id, path)| {
                Some(Self {
                    id,
                    counter: fs::File::open(path.join("schedstat")).ok()?,
                    samples: Vec::with_capacity(samples),
                })
            })
            .collect()
    }

    fn total_us(&self) -> Option<u64> {
        let first = self.samples.first().copied().flatten()?;
        let last = self.samples.last().copied().flatten()?;
        Some(last.checked_sub(first)? / 1000)
    }

    fn sample(&mut self) {
        use std::os::unix::fs::FileExt;
        let mut buf = [0; 128];
        let wait = self.counter.read_at(&mut buf, 0).ok().and_then(|n| {
            std::str::from_utf8(&buf[..n])
                .ok()?
                .split_ascii_whitespace()
                .nth(1)?
                .parse()
                .ok()
        });
        self.samples.push(wait);
    }
}

/// Two seconds at 120 Hz, with each deadline measured from the original input.
/// If the sampler itself sleeps through a slot, its pixels are unknowable.
#[test]
#[ignore = "wall-clock timing workload; run explicitly on a quiet worker"]
fn live_optics_motion_onset_at_fixed_refresh_deadlines() {
    const HZ: u32 = 120;
    const SLOTS: u32 = HZ * 2;
    let work = tempfile::tempdir().unwrap();
    let binary = build_probe(work.path());
    let trace = (std::env::var("OPTICS_TRACE_PACE").as_deref() == Ok("1")).then(|| {
        std::env::var_os("OPTICS_TRACE_PACE_FILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| tempfile::tempdir().unwrap().keep().join("optics.trace"))
    });
    let delay_frame_120 = std::env::var("TESSERA_PACE_INJECT_DELAY").as_deref() == Ok("1");
    // nice(1) can continue after a rejected request. Verify the effective
    // policy on the observer that will spawn the client and its workers.
    let ui_scheduling = std::env::var_os("TESSERA_PACE_UI_SCHEDULING").is_some();
    if ui_scheduling {
        // SAFETY: both calls query the calling thread, without any pointers.
        let (policy, nice) = unsafe {
            (
                libc::sched_getscheduler(0),
                libc::getpriority(libc::PRIO_PROCESS, 0),
            )
        };
        assert_eq!((policy, nice), (libc::SCHED_OTHER, -5));
        let sched = fs::read_to_string("/proc/thread-self/sched").unwrap();
        assert!(
            sched.lines().any(|line| line.starts_with("se.slice ")
                && line.split_ascii_whitespace().last() == Some("250000")),
            "UI slice was not applied"
        );
    }
    let mut replay = Replay::start(&binary, work.path(), trace.as_deref(), delay_frame_120);
    let mut frame = replay.pending(|_| true);
    assert_eq!(frame.number, 0);
    replay.assert_idle(frame);
    let mut unobserved = Vec::new();
    let mut max_late_ns = 0;
    let start_ms = replay.server.monotonic_ms();
    let mut samples = Vec::with_capacity(SLOTS as usize + 1);
    let mut observations = Vec::with_capacity(SLOTS as usize);
    let client_pid = replay.probe.0.id();
    // SAFETY: gettid has no arguments or pointer preconditions.
    let observer_tid = unsafe { libc::gettid() };
    let per_slot = std::env::var_os("TESSERA_PACE_SWITCH_TRACE").is_some();
    let mut counters =
        TaskWait::open_all(client_pid, if per_slot { SLOTS as usize + 1 } else { 2 });
    for task in &mut counters {
        task.sample();
    }
    let origin = tessera_wayland::monotonic_ns();
    let deadline = |slot: u32| origin + u64::from(slot) * 1_000_000_000 / u64::from(HZ);
    samples.push((0, origin, frame, None));
    // An idle callback is already outstanding. Input arrives just after the
    // previous opportunity; the first grant after input is at deadline(1).
    replay.start_motion(frame.window, 30);

    for slot in 1..=SLOTS {
        let due = deadline(slot);
        let (flushed, last) = dispatch_until(&mut replay.server, due);
        let sample = buffer(&replay.server).expect("marked Optics window disappeared");
        let now = tessera_wayland::monotonic_ns();
        max_late_ns = max_late_ns.max(now - due);
        observations.push((slot, flushed, last, now, sample.number));
        if per_slot {
            for task in &mut counters {
                task.sample();
            }
        }
        // A dispatch spanning the deadline cannot prove when the new
        // pixels became visible. Never credit that slot as on time.
        if now >= deadline(slot + 1) || flushed == 0 || last > due {
            unobserved.push(slot);
            continue;
        }
        frame = sample;
        let callbacks = replay.present(frame, start_ms.wrapping_add(slot * 1000 / HZ));
        samples.push((slot, now, frame, Some(callbacks)));
    }
    if !per_slot {
        for task in &mut counters {
            task.sample();
        }
    }
    replay.close(frame.window);
    let observer_wait = counters
        .iter()
        .find(|task| task.id == "observer")
        .and_then(TaskWait::total_us);
    let client_waits: Vec<_> = counters
        .iter()
        .filter(|task| task.id != "observer")
        .filter_map(TaskWait::total_us)
        .collect();

    let mut changed_at = vec![0_u32];
    let mut repeated = Vec::new();
    let mut skipped_content = Vec::new();
    for (&(_, prev_ns, prev, prev_callbacks), &(slot, now, next, callbacks)) in
        samples.iter().zip(samples.iter().skip(1))
    {
        if next.number == prev.number {
            repeated.push(serde_json::json!({
                "slot": slot, "visible_frame": next.number, "new_buffer": next.generation != prev.generation,
                "previous_sample_ns": prev_ns, "sample_ns": now, "deadline_ns": deadline(slot),
                "previous_callbacks": prev_callbacks, "callbacks": callbacks,
            }));
        } else {
            if next.number != prev.number.checked_add(1).unwrap() {
                skipped_content.push((slot, prev.number, next.number));
            }
            changed_at.push(slot);
        }
    }

    let mut gaps: Vec<_> = changed_at
        .windows(2)
        .map(|pair| pair[1] - pair[0])
        .collect();
    gaps.sort_unstable();
    let tail = SLOTS - changed_at.last().unwrap();
    let percentile = |per_mille: usize| {
        let rank = (gaps.len() * per_mille).div_ceil(1000);
        rank.checked_sub(1).map(|i| gaps[i])
    };
    let (p99, p999) = (percentile(990), percentile(999));
    let max_gap = gaps.last().copied().unwrap_or_default().max(tail);
    let interval_budget_met = matches!(p99, Some(1)) && matches!(p999, Some(1 | 2)) && max_gap <= 6;
    let all_slots_changed = gaps.len() == SLOTS as usize && skipped_content.is_empty();
    let versions = fs::read_to_string(&replay.log).unwrap();
    let libraries = versions
        .lines()
        .find_map(|line| line.strip_prefix("pacing libraries: "))
        .expect("probe must identify the loaded Optics libraries");
    // Serialize only after sampling so diagnostics do not consume frame time.
    let observations: Vec<_> = observations
        .into_iter()
        .map(|(slot, flushed, last, now, number)| {
            serde_json::json!({
                "slot": slot, "deadline_ns": deadline(slot), "sample_ns": now,
                "visible_frame": number,
                "first_flush_ns": flushed, "last_dispatch_ns": last,
            })
        })
        .collect();
    let runqueue_ns: std::collections::BTreeMap<_, _> = counters
        .into_iter()
        .filter(|_| per_slot)
        .map(|task| (task.id, task.samples))
        .collect();
    let report = serde_json::json!({
        "runqueue_ns": runqueue_ns,
        "observations": observations,
        "scheduler": {
            "ui_scheduling": ui_scheduling, "client_pid": client_pid, "observer_tid": observer_tid,
            "observer_runqueue_us": observer_wait,
            "client_threads_sampled": client_waits.len(),
            "max_client_thread_runqueue_us": client_waits.iter().max(),
        },
        "phase": "motion-onset", "refresh_hz": HZ, "scheduled_slots": SLOTS,
        "libraries": libraries, "first_changed_slot": changed_at.get(1),
        "input_mono_ns": origin, "optics_trace": trace,
        "injected_12ms_at_frame_120": delay_frame_120,
        "changed_slots": gaps.len(), "repeated_slots": repeated, "unobserved_slots": unobserved,
        "all_slots_changed": all_slots_changed, "interval_budget_met": interval_budget_met,
        "skipped_content": skipped_content, "observer_max_lateness_us": max_late_ns / 1000,
        "p99_slots": p99, "p999_slots": p999, "max_gap_slots": max_gap,
        "trailing_unchanged_slots": tail, "last_visible_frame": frame.number,
    });
    println!("{report}");
    if let Some(path) = std::env::var_os("TESSERA_PACE_JSON") {
        use std::io::Write;
        let mut file = fs::File::create_new(path).unwrap();
        writeln!(file, "{report}").unwrap();
    }
    if let Some(path) = trace {
        let capture = fs::read_to_string(&path).expect("missing requested Optics trace");
        assert!(
            capture.starts_with("# optics Wayland pacing v1 presentation_clock_id=1\n")
                && ["main", "presenter"].iter().all(|writer| capture
                    .lines()
                    .any(|line| line == format!("# {writer} overwritten=0 callback_timeouts=0")))
                && capture.lines().any(|line| {
                    line.starts_with("presenter ")
                        && line.contains(" surface_lock_ns=")
                        && line.contains(" queue_lock_ns=")
                        && line.contains(" wsi_ns=")
                        && line.contains(" thread_cpu_ns=")
                        && line.contains(" result=0")
                }),
            "incomplete Optics trace: {}",
            path.display()
        );
    }
    assert!(
        unobserved.is_empty(),
        "sampler missed deadlines; measurement incomplete"
    );
    assert!(
        skipped_content.is_empty(),
        "pixels advanced by more than one frame"
    );
    assert_eq!(
        changed_at.get(1),
        Some(&1),
        "input missed the first virtual refresh"
    );
    assert!(
        interval_budget_met,
        "virtual window exceeded the project's 1.5T, 2.5T or 50 ms interval budget"
    );
    if std::env::var("TESSERA_PACE_REQUIRE_EVERY_SLOT").as_deref() == Ok("1") {
        assert!(
            all_slots_changed,
            "expected new numbered content at every virtual refresh"
        );
    }
}
