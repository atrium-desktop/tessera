use super::*;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const FIELDS: &str = "--output-fields=USER_UNIT,USER_INVOCATION_ID,MESSAGE_ID,MESSAGE,_COMM,_SYSTEMD_USER_UNIT,_SYSTEMD_INVOCATION_ID,_PID,_SYSTEMD_CGROUP,EXIT_CODE,EXIT_STATUS,UNIT_RESULT,_TRANSPORT,_SYSTEMD_UNIT,PROCESS_START_TICKS";

// Drain both pipes while the child runs. Bound memory even on older journalctl
// versions that don't truncate large fields. Never echo raw stderr.
fn read(args: &[&str]) -> Result<Vec<Value>, &'static str> {
    let mut child = Command::new("journalctl")
        .env("LC_ALL", "C")
        .args([
            "--no-pager",
            "-b",
            "--since=-24h",
            "-o",
            "json",
            FIELDS,
            "-n",
            "512",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                "permission_denied"
            } else {
                "unavailable"
            }
        })?;
    let out = child.stdout.take().ok_or("unavailable")?;
    let err = child.stderr.take().ok_or("unavailable")?;
    let stdout = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        out.take(4 * 1024 * 1024)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let stderr = std::thread::spawn(move || {
        let mut s = String::new();
        err.take(8192).read_to_string(&mut s).map(|_| s)
    });
    let start = Instant::now();
    let status = loop {
        if let Ok(Some(status)) = child.try_wait()
            && stdout.is_finished()
            && stderr.is_finished()
        {
            break status;
        }
        if start.elapsed() >= Duration::from_secs(2) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("timeout");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let bytes = stdout
        .join()
        .map_err(|_| "unavailable")?
        .map_err(|_| "unavailable")?;
    let err = stderr
        .join()
        .map_err(|_| "unavailable")?
        .map_err(|_| "unavailable")?
        .to_ascii_lowercase();
    if err.contains("permission") || err.contains("not seeing messages") {
        return Err("permission_denied");
    }
    if bytes.len() >= 4 * 1024 * 1024 {
        return Err("truncated");
    }
    if status.code() == Some(1)
        && err.is_empty()
        && bytes.is_empty()
        && args.iter().any(|arg| arg.starts_with("--grep="))
    {
        return Ok(Vec::new());
    }
    if !status.success() || err.contains("no journal files") {
        return Err("unavailable");
    }
    bytes
        .split(|&c| c == b'\n')
        .filter(|l| !l.is_empty())
        .take(512)
        .map(|l| serde_json::from_slice(l).map_err(|_| "malformed"))
        .collect()
}

fn query(
    sources: &mut BTreeMap<&'static str, &'static str>,
    name: &'static str,
    args: &[&str],
) -> Vec<Value> {
    match read(args) {
        Ok(rows) => {
            sources.insert(
                name,
                match rows.len() {
                    0 => "zero",
                    512.. => "bounded",
                    _ => "available",
                },
            );
            rows
        }
        Err(e) => {
            sources.insert(name, e);
            Vec::new()
        }
    }
}

pub(super) fn collect(boot: &str, extra: Option<&Evidence>) -> Report {
    let mut sources = BTreeMap::new();
    let mut rows = query(
        &mut sources,
        "manager",
        &[
            "--user",
            "USER_UNIT=tessera.service",
            "_COMM=systemd",
            "_SYSTEMD_USER_UNIT=init.scope",
        ],
    );
    // Without manager events the last log line of a silent but live
    // process is never a completion marker.
    if rows.is_empty() {
        return Report {
            boot_id: boot.into(),
            sources,
            missing_evidence: BTreeSet::from(["manager_events"]),
            ..Default::default()
        };
    }
    let mut app = vec![
        "--user",
        "_SYSTEMD_USER_UNIT=tessera.service",
        "_COMM=tessera",
    ];
    let filter;
    if let Ok(first) = select(boot, &rows) {
        filter = format!("_SYSTEMD_INVOCATION_ID={}", first.invocation_id);
        app.push(&filter);
    }
    rows.extend(query(&mut sources, "compositor", &app));
    app.push("--grep=RLIMIT_RTTIME|SIGXCPU|frame render/presentation took");
    rows.extend(query(&mut sources, "scheduling", &app));
    let mut report = match select(boot, &rows) {
        Ok(r) => r,
        Err(reason) => {
            let mut r = Report {
                boot_id: boot.into(),
                sources,
                cause: "unknown",
                confidence: "unknown",
                ..Default::default()
            };
            r.missing_evidence.insert(reason);
            if reason == "missing_invocation_start" {
                r.sources.insert("lifetime", "expired");
            }
            return r;
        }
    };
    if report.termination.signal.as_deref() == Some("SIGKILL")
        && let Some(us) = report.exit_unix_us
    {
        let since = format!("--since=@{}", (us / 1_000_000).saturating_sub(10));
        let until = format!("--until=@{}", us / 1_000_000 + 1);
        rows.extend(query(&mut sources, "kernel", &["-k", &since, &until]));
        rows.extend(query(
            &mut sources,
            "oomd",
            &["_SYSTEMD_UNIT=systemd-oomd.service", &since, &until],
        ));
    }
    if let Some(us) = report.stall_unix_us
        && report.pid.is_some()
    {
        let since = format!("--since=@{}", (us / 1_000_000).saturating_sub(6));
        let until = format!("--until=@{}", us / 1_000_000 + 6);
        rows.extend(query(
            &mut sources,
            "gpu",
            &["-k", &since, &until, "--grep=GPU reset|ring .* timeout"],
        ));
    }
    report.sources = sources;
    history::load(&mut report);
    classify(&mut report, &rows, extra);
    report
}
