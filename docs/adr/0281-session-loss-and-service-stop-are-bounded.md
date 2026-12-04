---
id: ADR-0281
title: "Session loss and service stop are bounded: no retry without an event, no wait without a deadline"
status: accepted
date: 2026-12-04
scope: platform/drm, session, network-service, presentation
superseded_by: null
negative_knowledge: true
---

# 0281. Session Loss and Service Stop Are Bounded: No Retry Without an Event, No Wait Without a Deadline

- Status: Accepted
- Date: 2026-12-04
- Deciders: Tessera Maintainers
- Related: [ADR-0077](0077-presentation-domain-redraw-state-machine.md), [ADR-0242](0242-networkmanager-owns-station-networking-behind-a-neutral-service.md), [ADR-0280](0280-scheduling-privilege-is-granted-by-the-user-manager.md)

---

## Context and Problem Statement

Two independent failures in the same session share one shape: a loop that keeps
running because nothing tells it to stop, and a stop that keeps waiting because
nothing bounds it. Both were invisible in aggregate logs and both looked like a
frozen desktop to the user.

**Lost DRM master was retried at frame cadence.** A VT switch revokes master
before logind delivers the seat `Disable` event, so an atomic commit fails with
`EACCES`/`EPERM` while the backend still reports itself active. The compositor
classified that as a transient failure and asked the presentation state machine
to retry on "the next backend event" — an event that cannot arrive until the seat
is re-enabled. One VT round-trip in the field produced:

```console
$ journalctl -b -4 _COMM=tessera | grep -cE 'masterless|session is inactive'
3768        # in a single minute, ~1 900 rejected commits
```

The backend believed it was active, so presentation was never suspended: every
iteration re-rendered a full frame that the kernel rejected again. The desktop
showed a stale or black frame while one core burned.

**A service that could not stop was killed instead.** Every logout ended with the
same three lines:

```console
$ journalctl -b -2 | grep 'tessera.service.*Killing'
tessera.service: State 'stop-sigterm' timed out. Killing.
tessera.service: Killing process 1562 (tessera-network) with signal SIGKILL.
tessera.service: Failed with result 'timeout'.
```

`tessera-networkd`'s accept loop reacted to `SIGTERM` within 50 ms, then joined
its worker — but the worker only leaves when the command channel disconnects,
and every connected client thread holds a `Sender` clone. A client that stayed
connected (the compositor is one) kept the channel open, so the join had no
bound and the unit's 5 s `TimeoutStopSec` did the bounding with a `SIGKILL`.
The same shape is possible whenever a backend call blocks inside a stop path.

## Decision Drivers

- A compositor's failure mode must be "stop presenting", never "render as fast as
  possible into a rejection".
- Process exit must not depend on peers, clients, or backend responsiveness at
  the moment of shutdown.
- One observation should produce one log line; the journal is a diagnostic, not a
  rate-limited firehose.
- The session's own view of its privileges (master ownership) must be derived
  from what the kernel accepts, not only from what the seat announces.

## Considered Options

- **Demote on rejection, suspend presentation, wait for the seat** (chosen).
- **Keep retrying, but throttled.** Fewer log lines, same useless work, and the
  throttle interval would have to be tuned against every VT-switch duration.
- **Probe master ownership on every availability check.** Correct but an ioctl
  per event-loop iteration on the hot path.
- **Rely on the seat's `Disable` event to suspend.** It is the announcement that
  arrives *after* the kernel already revoked access; the window between them is
  unbounded and is exactly where the spin lived.
- **Raise `TimeoutStopSec`.** Turns a 5 s kill into a 30 s kill and hides the
  unbounded wait instead of removing it.

## Decision Outcome

Chosen option: both failure modes are treated as *state transitions with an
owner*, and every wait names the event that ends it.

### 1. Master ownership is observed from the commit path

`MasterOwnership` (`crates/tessera-platform/src/drm.rs`) holds one `Cell<bool>`
per backend. A rejected commit (`EACCES`/`EPERM`) or an unreadable DRM event fd
records the loss; both edges log once, so a level-triggered `POLLERR` cannot
flood the journal. `DrmBackend::is_active()` includes `!master.is_lost()`, which
is the predicate the runtime already uses: `presentation_availability()` turns
`BackendUnavailable`, the redraw state machine suspends, queued visual work is
refused, and the loop goes back to sleeping on backend fds.

The only event that restores presentation is the seat's `Enable`, which already
re-opens the card on a fresh master fd; that success clears the flag and logs the
recovery edge once. If the seat never answers, the session stays dark and quiet —
fail-closed, which is the behavior a locked or switched-away session needs.

Secondary scanout cards keep the pure classifier: they own no session state, and
the backend driving them records the loss on its next commit.

### 2. Stops are explicit and bounded

`tessera-networkd` stops by asking, not by hoping: it unlinks its socket, sends
`Request::Shutdown` through the command channel, and joins the worker with a 2 s
budget inside the unit's 5 s `TimeoutStopSec`. A worker parked in a blocking
backend call is logged and abandoned rather than waited for; the process still
exits, so a logout never degenerates into `SIGKILL`. `run_until` takes the stop
flag from the caller so the sequence is testable without signalling the test
process.

The compositor itself keeps relying on default `SIGTERM` termination: it owns no
state that needs unwinding, its sockets are reclaimed by `SocketPath` on the next
bind, and libseat releases the seat when the process dies. Adding a graceful
shutdown path would introduce a new way for the compositor to *not* exit, which
is the failure this record removes.

## Invariants & Behavioral Boundaries

- `[INV-ARCH-175] A service stop path never waits without a deadline.` An
  unbounded join in a stop path converts a clean exit into the unit's
  `SIGKILL`, and hides which component was slow. Enforced by
  `crates/tessera-network-system/src/daemon.rs::tests::a_connected_client_does_not_block_the_stop_path`,
  which keeps a client connected across the stop and fails if the service does
  not return.
- **Domain contract (no global tag): presentation is suspended whenever the
  kernel refuses the session.** Expressed as the named `MasterOwnership` type
  with edge-triggered semantics, and pinned by
  `crates/tessera-platform/src/drm/tests.rs::a_rejected_commit_demotes_the_session_until_the_seat_regrants_it`.

## Rejected Alternatives & Negative Knowledge

### Throttled retry while masterless
- **Why considered**: the smallest change to the existing retry path.
- **Why rejected**: the retry cannot succeed, so the only question is how much
  CPU to waste. A throttle also has to be tuned against VT-switch duration and
  would still leave presentation "available", i.e. a state machine convinced it
  should be drawing to a screen it does not own.

### Probing `DRM_IOCTL_GET_VERSION` on every availability check
- **Why considered**: it derives ownership from the kernel at the exact moment
  it is needed, with no state at all.
- **Why rejected**: `presentation_availability()` runs on the event-loop hot
  path (up to once per frame); an ioctl there is a per-frame syscall to answer a
  question that changes twice per VT switch.

### Graceful `SIGTERM` handling in the compositor
- **Why considered**: symmetry with the helper services, and a chance to unlink
  the IPC socket explicitly.
- **Why rejected**: the compositor holds no state that outlives the process, and
  a graceful path is one more place to hang during shutdown. Abrupt termination
  is the desired behavior; only *waits* need bounds.

## Consequences

### Positive

- A VT switch costs one suspended frame and one log line instead of a minute of
  full-frame rendering and thousands of journal lines.
- Logouts no longer end in `SIGKILL`, so `systemctl --user status` reports what
  actually happened and helper shutdown time is measurable.
- The presentation state machine gains no new state: `is_active()` already meant
  "the backend can present", and it now tells the truth during a switch.

### Negative / Trade-offs

- Master loss is *remembered* until the seat re-opens the card. If a seat ever
  failed to deliver `Enable` after re-granting, the session would stay dark;
  the log states this explicitly, and the alternative (retrying against a
  revoked fd) is strictly worse.
- The network worker can now be abandoned mid-call at shutdown. That is a
  deliberate trade: a backend call is not cancellable, and a socket that dies
  with the process has no cleanup obligation beyond the unlink we already did.
- The 2 s join budget is a policy constant, not a measurement. It sits well
  inside the unit's 5 s stop timeout, and `SHUTDOWN_JOIN` is the single place to
  revisit it.
