---
id: ADR-0337
title: "Previous session diagnosis from outside the compositor"
status: accepted
date: 2026-12-21
scope: [core/observability, cli/control]
superseded_by: null
negative_knowledge: true
---

# 0337. Previous session diagnosis from outside the compositor

- Status: Accepted
- Date: 2026-12-21

## Context and Problem Statement

The December 21 journal retained a manager start, main exit, failure and
stop, plus a compositor watchdog warning 38 seconds before SIGKILL.
It retained service peaks but no timeline of memory pressure or signal
sender. The next process was already running five seconds later.
See the [incident](../dev/internals/investigations/session-failure-handoff.md).

## Decision Drivers

- A replacement session and the failed process may reuse a PID.
- SIGKILL prevents any final flush of compositor memory.
- Session diagnostics must add no frame-thread work or teardown dependency.

## Considered Options

1. Recover exit metadata from the journal alone.
2. Combine journal recovery with an optional external pressure recorder.
3. Install a graphical-session helper or a service stop hook.

## Decision Outcome

Keep bare doctor live. Use `tessera doctor --previous` for a read-only
current-boot lookup over the past 24 hours, including successful stops.
Never fall back across boots or to live IPC. Use the manager's target
invocation and journal monotonic times, never the manager's own invocation.
Report gaps for incomplete lifetimes. Bound journal readers and query
victim evidence near the main exit only. A watchdog warning measures
elapsed time. It cannot prove realtime CPU consumption.

The second option keeps the common case read-only while allowing pre-exit
samples during a reproduction.

### Invariants & Behavioral Boundaries

Each journal call is limited to two seconds, 512 records and 4 MiB of
stdout. Never associate an anonymous manager exit with overlapping
lifetimes. Require victim or sender identity for confirmed causes. A
verified operator-supplied trace summary is an explicit trust boundary.

Journal-only recovery is the default. For pre-failure pressure history,
run `tessera doctor --record` from a surviving TTY. This external client
samples one service invocation every second without waiting for compositor
IPC. It stops at process replacement. Keep 300 rotating slots of at most
8 KiB each plus one staging file under the user's state directory (under
2.4 MiB payload). Use private permissions and atomic replacement, skip
damaged slots and report write failure to the operator. No raw log,
environment, command line or title is retained.

## Rejected Alternatives & Negative Knowledge

The journal alone recovered the December exit but could not establish
pressure at the stall. A stop hook runs too late to recover deleted
delegated cgroups. A graphical-session helper can die during teardown.

## Consequences

The existing environment cleanup and Restart=on-failure remain intact.
No service is installed or enabled. Without an operator recording,
pressure may remain unknown. The optional trace requires independent
verification. Follow [ADR-0292](0292-zero-interference-frame-telemetry-and-external-host-observation.md)
and [ADR-0329](0329-native-flight-recorder-and-intent-first-diagnostics.md).
