//! One controlled SHM workload across disposable compositor backends.
use super::{AutomationBackend, DesktopDriver, DriverConfig, Duration, place_vista_clients};
use crate::action::Action;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::Instant;

fn positions(count: usize) -> Vec<(i32, i32)> {
    match count {
        6 => vec![
            (10, 180),
            (400, 60),
            (830, 170),
            (80, 420),
            (480, 370),
            (850, 420),
        ],
        33 => (0..33)
            .map(|i| (i % 6 * 190, i / 6 * 104 + i % 3 * 21))
            .collect(),
        64 => (0..64)
            .map(|i| (i % 8 * 160, i / 8 * 90 + i % 3 * 12))
            .collect(),
        _ => panic!("profile expects 6, 33 or 64 clients"),
    }
}

fn command(sockets: &mut [UnixStream], cmd: Action) -> Vec<u64> {
    for socket in sockets.iter_mut() {
        socket.write_all(&[cmd as u8]).unwrap();
    }
    sockets
        .iter_mut()
        .map(|stream| {
            let mut ack = [0; 8];
            stream.read_exact(&mut ack).unwrap();
            u64::from_be_bytes(ack)
        })
        .collect()
}

fn map_clients(
    desktop: &mut DesktopDriver,
    count: usize,
    timeout: Duration,
) -> (Vec<crate::common::driver::ManagedChild>, Vec<UnixStream>) {
    let path = desktop.runtime_dir().join("scene.sock");
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let clients: Vec<_> = (0..count)
        .map(|_| {
            desktop
                .spawn_first_party(
                    env!("CARGO_BIN_EXE_tessera-window-pace"),
                    &["--scene", "Pattern", "320", "240", path.to_str().unwrap()],
                )
                .unwrap()
        })
        .collect();
    let mut sockets = Vec::new();
    desktop
        .wait_for(timeout, "scene controls", |_| {
            while sockets.len() < count {
                match listener.accept() {
                    Ok((socket, _)) => {
                        socket.set_read_timeout(Some(timeout))?;
                        socket.set_write_timeout(Some(timeout))?;
                        sockets.push(socket);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) => return Err(e),
                }
            }
            Ok((sockets.len() == count).then_some(()))
        })
        .unwrap();
    // Map in control order to keep mixed loads reproducible.
    for socket in &mut sockets {
        assert_eq!(command(std::slice::from_mut(socket), Action::Frame), [1]);
    }
    (clients, sockets)
}

#[test]
#[ignore = "explicit profile, see docs/dev/guides/verification/vista-pacing.md"]
fn vista_frame_profile() {
    let option = |key: &str, default: usize| {
        std::env::var(key)
            .map(|s| s.parse::<usize>().expect("unsigned client count"))
            .unwrap_or(default)
    };
    let count = option("TESSERA_PROFILE_CLIENTS", 6);
    let active = option("TESSERA_PROFILE_ACTIVE", count);
    assert!(active <= count);
    let seconds = std::env::var("TESSERA_PROFILE_SECONDS")
        .map(|value| value.parse::<u64>().expect("integer profile duration"))
        .unwrap_or(0);
    assert!(seconds <= 3600, "limit the profile to one hour");
    let duration = Duration::from_secs(seconds);
    let positions = positions(count);
    let mode = std::env::var("TESSERA_AUTOMATION_BACKEND").unwrap_or_else(|_| "headless".into());
    let backend = match mode.as_str() {
        "drm" => AutomationBackend::Drm,
        "nested" | "nested-private" => AutomationBackend::Nested,
        "headless" => AutomationBackend::Headless,
        _ => panic!("unknown profile backend {mode}"),
    };
    const MODE: &str = "3072x1920@120@2.0";
    let parent = (mode == "nested-private").then(|| {
        DesktopDriver::spawn(DriverConfig {
            backend: AutomationBackend::Headless,
            output_spec: MODE.into(),
            ..Default::default()
        })
        .unwrap()
    });
    let mut desktop = match &parent {
        Some(host) => host.spawn_nested().unwrap(),
        None => DesktopDriver::spawn(DriverConfig {
            backend,
            output_spec: MODE.into(),
            ..Default::default()
        })
        .unwrap(),
    };
    let outputs = desktop.outputs().unwrap();
    let output = &outputs[0];
    if backend == AutomationBackend::Drm {
        assert_eq!(outputs.len(), 1, "isolate the measured output");
        assert_eq!(
            output.connector,
            std::env::var("TESSERA_PROFILE_CONNECTOR").unwrap()
        );
        assert_eq!(output.geometry.scale.as_f32(), 2.0);
    }

    let timeout = Duration::from_secs(6);
    let (clients, mut sockets) = map_clients(&mut desktop, count, timeout);
    place_vista_clients(&mut desktop, &positions, "org.tessera.Pattern", timeout);
    let streaming = &mut sockets[..active];
    assert_eq!(command(streaming, Action::Play), vec![2; active]);
    let toggle = |d: &mut DesktopDriver| {
        d.toggle_vista().unwrap();
        std::thread::sleep(Duration::from_millis(280));
    };
    std::thread::sleep(Duration::from_millis(400));
    for _ in 0..4 {
        toggle(&mut desktop);
    }
    let initial = command(streaming, Action::Serial);
    let trace_start = desktop.trace_offset().unwrap();
    let start = desktop.frame_stats().unwrap();
    let mut end = start.clone();
    let started = Instant::now();
    let mut toggles = 0;
    for _ in 0..(32 + seconds * 4) {
        toggle(&mut desktop);
        toggles += 1;
        end = desktop.frame_stats().unwrap();
        if end.total_frames >= start.total_frames + 320 && started.elapsed() >= duration {
            break;
        }
    }
    let elapsed = started.elapsed();
    let commits = command(streaming, Action::Pause);
    let deltas: Vec<_> = initial
        .iter()
        .zip(commits)
        .map(|(a, b)| {
            assert!(b > *a, "stalled full-frame client");
            b - a
        })
        .collect();
    let rates: Vec<_> = deltas
        .iter()
        .map(|n| *n as f64 / elapsed.as_secs_f64())
        .collect();
    eprintln!("vista streaming={active} commits_per_second={rates:.1?}");
    let count = end.total_frames - start.total_frames;
    let missed = end.budget_miss_frames - start.budget_miss_frames;
    eprintln!(
        "stage_avg={:?} stage_max={:?}",
        end.stage_avg, end.stage_max
    );
    eprintln!(
        "vista clients={} backend={} mode={:?} frames={count} missed={missed} budget_us={} rolling={} p50_us={} p95_us={} p99_us={} max_us={}",
        positions.len(),
        mode,
        output.geometry.mode,
        end.refresh_budget_us,
        end.window_frames,
        end.p50_us,
        end.p95_us,
        end.p99_us,
        end.max_us
    );
    assert!(
        end.window_frames > 0 && count >= u64::from(end.window_frames),
        "need a full post-warmup sample"
    );
    assert!(
        elapsed >= duration && count >= 320,
        "incomplete profile run"
    );
    desktop.assert_no_presentation_errors();
    if let Some(host) = &parent {
        host.assert_no_presentation_errors();
    }
    let profile = serde_json::json!({
        "backend": mode,
        "connector": output.connector,
        "mode": output.geometry.mode,
        "scale": output.geometry.scale.as_f32(),
        "clients": positions.len(),
        "active": active,
        "client_commits": deltas,
        "elapsed_us": elapsed.as_micros(),
        "toggles": toggles,
        "frames": count,
        "cpu_budget_misses": missed,
        "budget_us": end.refresh_budget_us,
        "detail": backend == AutomationBackend::Drm && std::env::var_os("TESSERA_PROFILE_DETAIL").is_some(),
        "provenance": collect_provenance(),
    });
    desktop.save_profile_trace(trace_start, &profile).unwrap();
    drop(sockets);
    drop(clients);
    desktop.quit().unwrap();
}

fn git_repo_provenance(dir: &std::path::Path) -> Option<serde_json::Value> {
    let rev_out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    if !rev_out.status.success() {
        return None;
    }
    let rev = String::from_utf8_lossy(&rev_out.stdout).trim().to_owned();
    let status_out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["status", "--porcelain", "--untracked-files=all"])
        .output()
        .ok()
        .filter(|o| o.status.success());
    let status_bytes = status_out
        .as_ref()
        .map(|o| o.stdout.as_slice())
        .unwrap_or_default();
    let dirty_files = String::from_utf8_lossy(status_bytes)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count();
    let worktree_sha256 = (dirty_files > 0)
        .then(|| {
            let diff_bytes = std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["diff", "HEAD"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| o.stdout)
                .unwrap_or_default();
            let mut child = std::process::Command::new("sha256sum")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .ok()?;
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(status_bytes);
                let _ = stdin.write_all(b"\0");
                let _ = stdin.write_all(&diff_bytes);
            }
            let out = child.wait_with_output().ok()?;
            out.status
                .success()
                .then(|| {
                    String::from_utf8_lossy(&out.stdout)
                        .split_whitespace()
                        .next()
                        .map(str::to_owned)
                })
                .flatten()
        })
        .flatten();
    Some(serde_json::json!({
        "rev": rev,
        "dirty": dirty_files > 0,
        "dirty_files": dirty_files,
        "worktree_sha256": worktree_sha256,
    }))
}

fn discover_optics_dir(workspace_root: &std::path::Path) -> Option<std::path::PathBuf> {
    if let Ok(path) = std::env::var("OPTICS_DIR")
        && !path.is_empty()
    {
        return Some(std::path::PathBuf::from(path));
    }
    if let Ok(cfg) = std::fs::read_to_string(workspace_root.join(".cargo/config.toml")) {
        for line in cfg.lines() {
            if line.contains("optics-gfx")
                && let Some((_, rest)) = line.split_once("path")
                && let Some((_, quoted)) = rest.split_once('"')
                && let Some((crate_path, _)) = quoted.split_once('"')
            {
                let resolved = workspace_root.join(crate_path);
                if let Some(repo) = resolved.parent().and_then(|p| p.parent())
                    && repo.exists()
                {
                    return repo
                        .canonicalize()
                        .ok()
                        .or_else(|| Some(repo.to_path_buf()));
                }
            }
        }
    }
    workspace_root
        .parent()
        .map(|p| p.join("optics"))
        .filter(|p| p.exists())
}

fn collect_vulkan_drivers() -> Vec<serde_json::Value> {
    let Ok(out) = std::process::Command::new("vulkaninfo")
        .arg("--summary")
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut devices = Vec::new();
    let mut current: Option<(String, Option<String>, Option<String>)> = None;
    let flush = |cur: Option<(String, Option<String>, Option<String>)>,
                 out: &mut Vec<serde_json::Value>| {
        if let Some((name, driver, info)) = cur {
            out.push(serde_json::json!({
                "device": name,
                "driver": driver,
                "info": info,
            }));
        }
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some((key, val)) = trimmed.split_once('=') {
            let key = key.trim();
            let val = val.trim().to_owned();
            match key {
                "deviceName" => {
                    flush(current.take(), &mut devices);
                    current = Some((val, None, None));
                }
                "driverName" => {
                    if let Some(cur) = current.as_mut() {
                        cur.1 = Some(val);
                    }
                }
                "driverInfo" => {
                    if let Some(cur) = current.as_mut() {
                        cur.2 = Some(val);
                    }
                }
                _ => {}
            }
        }
    }
    flush(current.take(), &mut devices);
    devices
}

fn collect_provenance() -> serde_json::Value {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir.parent().unwrap_or(manifest_dir);
    let tessera = git_repo_provenance(workspace_root);
    let optics_dir = discover_optics_dir(workspace_root);
    let optics = optics_dir.as_deref().and_then(|dir| {
        git_repo_provenance(dir).map(|mut info| {
            if let Some(obj) = info.as_object_mut() {
                obj.insert("path".into(), serde_json::json!(dir.display().to_string()));
            }
            info
        })
    });
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .ok()
        .map(|s| s.trim().to_owned());
    let cpu = std::fs::read_to_string("/proc/cpuinfo").ok().and_then(|s| {
        s.lines()
            .find_map(|line| line.strip_prefix("model name"))
            .and_then(|rest| rest.split_once(':'))
            .map(|(_, val)| val.trim().to_owned())
    });
    let mut gpus = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
        let mut cards: Vec<_> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                (name.starts_with("card") && !name.contains('-')).then_some((name, entry.path()))
            })
            .collect();
        cards.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, path) in cards {
            let dev = path.join("device");
            let vendor = std::fs::read_to_string(dev.join("vendor"))
                .ok()
                .map(|s| s.trim().to_owned());
            let device = std::fs::read_to_string(dev.join("device"))
                .ok()
                .map(|s| s.trim().to_owned());
            let driver = std::fs::read_link(dev.join("driver"))
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
            if vendor.is_some() || device.is_some() || driver.is_some() {
                gpus.push(serde_json::json!({
                    "card": name,
                    "vendor": vendor,
                    "device": device,
                    "driver": driver,
                }));
            }
        }
    }
    serde_json::json!({
        "tessera": tessera,
        "optics": optics,
        "host": {
            "kernel": kernel,
            "cpu": cpu,
            "gpus": gpus,
            "vulkan": collect_vulkan_drivers(),
        }
    })
}

#[derive(Debug, Clone)]
struct ProcSample {
    fds: usize,
    fd_kinds: std::collections::BTreeMap<String, usize>,
    vm_rss_kib: u64,
    rss_anon_kib: u64,
}

fn sample_compositor_proc(pid: u32) -> ProcSample {
    let mut fds = 0usize;
    let mut fd_kinds = std::collections::BTreeMap::new();
    for entry in std::fs::read_dir(format!("/proc/{pid}/fd"))
        .expect("read compositor /proc/<pid>/fd")
        .flatten()
    {
        fds += 1;
        let kind = std::fs::read_link(entry.path())
            .map(|p| {
                let s = p.to_string_lossy().into_owned();
                if let Some((prefix, _)) = s.split_once(":[") {
                    format!("{prefix}:[...]")
                } else {
                    s
                }
            })
            .unwrap_or_else(|_| "<unreadable>".into());
        *fd_kinds.entry(kind).or_insert(0) += 1;
    }
    let status = std::fs::read_to_string(format!("/proc/{pid}/status"))
        .expect("read compositor /proc/<pid>/status");
    let parse_kib = |prefix: &str| -> u64 {
        status
            .lines()
            .find_map(|line| line.strip_prefix(prefix))
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|val| val.parse::<u64>().ok())
            .unwrap_or(0)
    };
    ProcSample {
        fds,
        fd_kinds,
        vm_rss_kib: parse_kib("VmRSS:"),
        rss_anon_kib: parse_kib("RssAnon:"),
    }
}

/// Wait briefly for transient in-flight frame FDs to retire so samples reflect
/// the idle-settled steady state rather than a mid-close race.
fn sample_settled_compositor_proc(pid: u32) -> ProcSample {
    let mut prev = sample_compositor_proc(pid);
    for _ in 0..6 {
        std::thread::sleep(Duration::from_millis(50));
        let next = sample_compositor_proc(pid);
        if next.fds == prev.fds && !next.fd_kinds.contains_key("<unreadable>") {
            return next;
        }
        prev = next;
    }
    prev
}

fn is_transient_frame_fd(kind: &str) -> bool {
    kind == "/dmabuf:" || kind == "anon_inode:sync_file" || kind == "<unreadable>"
}

fn map_paired_clients(
    desktop: &mut DesktopDriver,
    count: usize,
    timeout: Duration,
) -> (Vec<crate::common::driver::ManagedChild>, Vec<UnixStream>) {
    let path = desktop.runtime_dir().join("scene.sock");
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut clients = Vec::with_capacity(count);
    let mut sockets = Vec::with_capacity(count);
    for _ in 0..count {
        let client = desktop
            .spawn_first_party(
                env!("CARGO_BIN_EXE_tessera-window-pace"),
                &["--scene", "Pattern", "320", "240", path.to_str().unwrap()],
            )
            .unwrap();
        let mut socket = desktop
            .wait_for(timeout, "paired scene control", |_| {
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_read_timeout(Some(timeout))?;
                        stream.set_write_timeout(Some(timeout))?;
                        Ok(Some(stream))
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
                    Err(e) => Err(e),
                }
            })
            .unwrap();
        assert_eq!(
            command(std::slice::from_mut(&mut socket), Action::Frame),
            [1]
        );
        clients.push(client);
        sockets.push(socket);
    }
    (clients, sockets)
}

#[test]
fn vista_resource_lifecycle_and_mid_upload_exit_recovery() {
    const MODE: &str = "1200x800@60";
    const CLIENTS: usize = 6;
    const ROUNDS: usize = 5;

    let mut desktop = DesktopDriver::spawn(DriverConfig {
        backend: AutomationBackend::Headless,
        output_spec: MODE.into(),
        ..Default::default()
    })
    .unwrap();
    let pid = desktop.compositor_pid().expect("compositor pid");
    let timeout = Duration::from_secs(6);
    let positions = positions(CLIENTS);

    let run_churn_round = |desktop: &mut DesktopDriver, round: usize| -> ProcSample {
        let (mut clients, mut sockets) = map_paired_clients(desktop, CLIENTS, timeout);
        place_vista_clients(desktop, &positions, "org.tessera.Pattern", timeout);
        // 320x240 XRGB = 307,200 bytes > 256 KiB early-upload threshold, so
        // repeated full-frame commits promote to Optics UploadBuffer snapshots.
        assert_eq!(command(&mut sockets, Action::Play), vec![2; CLIENTS]);

        // Toggle vista on/off while all 6 clients stream full frames.
        for _ in 0..2 {
            desktop.toggle_vista().unwrap();
            std::thread::sleep(Duration::from_millis(160));
            desktop.toggle_vista().unwrap();
            std::thread::sleep(Duration::from_millis(160));
        }

        // Open vista and abruptly SIGKILL half the clients mid-upload.
        desktop.toggle_vista().unwrap();
        std::thread::sleep(Duration::from_millis(80));
        let before_surviving = command(&mut sockets[CLIENTS / 2..], Action::Serial);
        for client in &mut clients[..CLIENTS / 2] {
            let _ = client.kill_and_read_stderr();
        }
        desktop
            .wait_for(timeout, "killed clients removed", |d| {
                Ok((d.all_windows()?.len() == CLIENTS / 2).then_some(()))
            })
            .unwrap();
        std::thread::sleep(Duration::from_millis(120));

        // Survivors must keep committing while vista stays healthy.
        let after_surviving = command(&mut sockets[CLIENTS / 2..], Action::Pause);
        for (idx, (before, after)) in before_surviving.iter().zip(after_surviving).enumerate() {
            assert!(
                after > *before,
                "round {round} surviving client {idx} stalled after peer SIGKILL ({before} -> {after})"
            );
        }

        // Close vista and drop the remaining clients cleanly.
        desktop.toggle_vista().unwrap();
        std::thread::sleep(Duration::from_millis(120));
        drop(sockets);
        drop(clients);

        // Wait for all windows to disappear and allow idle reclamation.
        desktop
            .wait_for(timeout, "all churn windows cleared", |d| {
                Ok(d.all_windows()?.is_empty().then_some(()))
            })
            .unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let _ = desktop.frame_stats().unwrap();
        desktop.assert_no_presentation_errors();
        sample_settled_compositor_proc(pid)
    };

    // Warmup round primes bounded allocator/staging caches before sampling.
    let post_warmup = run_churn_round(&mut desktop, 0);
    let mut samples = Vec::with_capacity(ROUNDS);
    for round in 1..=ROUNDS {
        samples.push(run_churn_round(&mut desktop, round));
    }

    eprintln!(
        "vista_lifecycle mode={MODE} clients={CLIENTS} rounds={ROUNDS} post_warmup={post_warmup:?} samples={samples:?}"
    );

    let baseline = &samples[0];
    let last = samples.last().unwrap();
    // Every persistent FD category (memfds, sockets, DRI nodes, eventfds) must
    // exhibit zero net growth from the settled round-1 baseline through the
    // final round (separating one-time lazy compositor init from leaks).
    for (kind, &after_count) in &last.fd_kinds {
        if is_transient_frame_fd(kind) {
            continue;
        }
        let before_count = baseline.fd_kinds.get(kind).copied().unwrap_or(0);
        assert!(
            after_count <= before_count,
            "persistent compositor FD kind `{kind}` leaked across churn rounds 1..={ROUNDS}: {before_count} -> {after_count}\nbaseline={baseline:?}\nlast={last:?}"
        );
    }
    let fd_growth = last.fds.saturating_sub(baseline.fds);
    assert!(
        fd_growth <= 5,
        "compositor total FD count grew beyond single in-flight frame tolerance: baseline={baseline:?} samples={samples:?}"
    );

    let rss_growth_total = last.vm_rss_kib.saturating_sub(post_warmup.vm_rss_kib);
    let rss_growth_steady = last.vm_rss_kib.saturating_sub(baseline.vm_rss_kib);
    assert!(
        rss_growth_total < 8 * 1024 && rss_growth_steady < 4 * 1024,
        "compositor VmRSS grew beyond bounded cache tolerance (total +{rss_growth_total} KiB, steady +{rss_growth_steady} KiB, anon {} -> {} KiB): post_warmup={post_warmup:?} samples={samples:?}",
        post_warmup.rss_anon_kib,
        last.rss_anon_kib
    );

    // Verify normal operation after cleanup: fresh clients map, stream, and
    // vista toggles advance frames without presentation errors.
    let frames_before = desktop.frame_stats().unwrap().total_frames;
    let (clients, mut sockets) = map_clients(&mut desktop, 2, timeout);
    desktop
        .wait_for(timeout, "post-cleanup windows mapped", |d| {
            Ok((d.all_windows()?.len() == 2).then_some(()))
        })
        .unwrap();
    assert_eq!(command(&mut sockets, Action::Play), vec![2, 2]);
    desktop.toggle_vista().unwrap();
    std::thread::sleep(Duration::from_millis(180));
    desktop.toggle_vista().unwrap();
    std::thread::sleep(Duration::from_millis(180));
    let commits = command(&mut sockets, Action::Pause);
    assert!(
        commits.iter().all(|&c| c > 2),
        "post-cleanup clients must stream normally: {commits:?}"
    );
    let frames_after = desktop.frame_stats().unwrap().total_frames;
    assert!(
        frames_after > frames_before,
        "compositor frames must advance after cleanup ({frames_before} -> {frames_after})"
    );
    desktop.assert_no_presentation_errors();
    drop(sockets);
    drop(clients);
    desktop.quit().unwrap();
}
