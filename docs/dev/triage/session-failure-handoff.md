# Resource pressure and session failure diagnostics handoff

**Status as of 2026-12-21** — Implemented and verified in the workspace.
Run `tessera doctor --previous` from a TTY or a new session. For future
pressure evidence, start `tessera doctor --record` from a surviving TTY
before reproducing the stall. See [the operator guide](../observability.md#previous-session-diagnostics)
and [ADR-0337](../../adr/0337-previous-session.md).

## Regression incident

On 2026-12-21 at UTC+08:00 the following events occurred during one boot.

| Local time | Evidence |
| --- | --- |
| 00:38:14 | PID 1910 reported a 129.7 ms frame, with 126.5 ms in rendering. |
| 00:38:52 | The user manager recorded `code=killed, status=9/KILL` for the main process of `tessera.service`. |
| 00:38:53 | The unit failed with result `signal`. Desktop teardown followed. The service reported 2.3 GiB peak memory and 1.9 GiB peak swap over its lifetime. |
| 00:38:57 | A new compositor started as PID 677629. Its live counters belong to a different invocation. |

Host swap use rose from 3.72 to 11.73 GiB between 00:30 and 00:40.
This window straddles the restart. The boot's kernel OOM kill counter was
zero when inspected. No matching systemd-oomd kill appeared in the journal.
The source of SIGKILL was never captured.

A separate scheduling investigation reproduced a failure to drop realtime
priority after capability removal. Clearing `SCHED_RESET_ON_FORK` returned
`EPERM`. With isolated 20 ms soft and 80 ms hard limits the original
handler led to SIGKILL and the corrected handler survived. The
[watchdog change](../../../crates/tessera/src/runtime/sched/realtime.rs)
is in the working tree. Deployment to the affected desktop was not verified.
The reproduction establishes a plausible mechanism, not attribution for PID 1910.

Selected fields with the separate host pressure window supplied via `--evidence`

```json
{
  "pid": 1910,
  "termination": { "signal": "SIGKILL", "unit_result": "signal" },
  "cause": "unknown_sigkill",
  "confidence": "unknown",
  "observations": ["host_pressure_window_spans_restart"],
  "missing_evidence": ["signal_origin"]
}
```

## Implementation and verification

- [Invocation selection and attribution](../../../crates/tessera-control/src/previous/mod.rs)
  use manager target IDs, process metadata and monotonic lifetimes.
  [Journal collection](../../../crates/tessera-control/src/previous/journal.rs)
  keeps read failures separate from findings. The incident and rapid
  restarts have [sanitized fixtures](../../../crates/tessera-control/src/previous/fixtures).
- [HostMetricsSampler](../../../crates/tessera-control/src/sys_metrics.rs)
  samples host, process and service pressure in the client. The optional
  [history recorder](../../../crates/tessera-control/src/previous/history.rs)
  runs outside the session. The [service](../../../data/systemd/user/tessera.service.in)
  retains its original environment cleanup, teardown and restart behavior.
- The local journal reproduced PID 1910, SIGKILL and result `signal` after
  PID 677629 started. No matching kernel or oomd victim was found.
  The older startup log recorded effective 500/1000 ms limits. It omitted
  inherited limits. New watchdog startup logs include both pairs.
- A transient user service terminated **itself** with SIGKILL. The manager
  recorded `EXIT_CODE=killed`, `EXIT_STATUS=9` and `UNIT_RESULT=signal`
  under the same target invocation. No host OOM or desktop termination
  was needed.
- In a ten-second local comparison using child resource usage, an idle
  sleep consumed 1.35 ms of CPU and wrote no samples. The recorder consumed
  37.87 ms of CPU including startup and wrote 10 samples totaling 14,301
  bytes in a temporary state directory. This short measurement covers
  client overhead only. The ring test writes 305 samples, verifies the
  300-slot limit, and reads 299 intact samples after truncating one slot.
- The installed compositor speaks IPC 49 and the workspace client speaks
  IPC 50. Live regression tests used a matching loopback server. The
  historical command and recorder ran against the actual host. Deployment,
  [privileged trace capture](../../how-to/bare-metal-drm.md#investigate-a-compositor-killed-by-signal-9)
  and driver-specific GPU messages on affected hardware remain unverified.

## Attribution rules

| Result | Evidence required for confirmation |
| --- | --- |
| `kernel_oom` | Kernel victim record identifies the compositor in this lifetime. |
| `cgroup_oom` | Victim evidence also establishes a memory-cgroup limit as the trigger. A service counter can include a helper or a global OOM victim. |
| `userspace_oom` | An OOM daemon explicitly records killing this process or its containing group at the matching time. |
| `realtime_limit` | A matching kernel trace or equivalent evidence ties the fatal signal to the realtime hard limit. |
| `external_signal` | A signal record identifies a userspace sender and the target invocation. Record a known OOM daemon under its specific cause. |
| `unknown_sigkill` | SIGKILL is established but the source is missing or conflicting. |

Use `confirmed`, `suspected` and `unknown` for causal confidence. Keep
hypotheses and pressure observations separate from the termination record.
A cgroup counter increase, a large swap footprint or a preceding SIGXCPU
cannot independently identify the victim and fatal mechanism.

## Acceptance checks

- [x] With no compositor socket, the incident fixture returns PID 1910,
      SIGKILL and unknown cause. Starting PID 677629 leaves the result intact.
- [x] Normal logout, rapid restart, PID reuse, changed boot and missing
      invocation metadata never mix sessions. Ambiguous matches show a gap.
- [x] Test each confirmed cause, pressure without a kill, a helper killed in
      the same cgroup, conflicting sources and SIGXCPU followed by recovery.
- [x] Denied journal access, missing PSI, reset counters and partial samples
      produce useful partial output without invented zeros or rates.
- [x] Test JSON compatibility and plain output. Preserve live command behavior.
      Demonstrate bounded retention and measure overhead with collection on
      and off. No new frame-thread I/O, locks or per-frame allocations.
- [x] Validate abrupt termination with a disposable test service. Never
      induce host OOM or terminate the active desktop to test diagnosis.
- [x] Update the [CLI reference](../../reference/cli.md) and
      [observability guide](../observability.md) when the interface ships.

Repeat the package, socket-free binary and live loopback checks.

```sh
cargo test --locked -p tessera-control -p tessera-telemetry
cargo test --locked -p tessera --lib runtime::sched
cargo test --locked -p tessera --test previous
cargo test --locked -p tessera-tests --test integration --no-default-features cli::
cargo clippy --locked -p tessera-control --tests --no-deps -- -D warnings
```
