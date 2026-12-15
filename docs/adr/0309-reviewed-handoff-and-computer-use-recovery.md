---
id: ADR-0309
title: "Reviewed handoff and computer-use recovery"
status: accepted
date: 2026-12-12
scope: authority, runtime, wayland, ipc, mcp
superseded_by: null
negative_knowledge: true
---

# 0309. Reviewed handoff and computer-use recovery

- Status: Accepted
- Date: 2026-12-12
- Amends: [ADR-0299](0299-delegating-interaction-groups.md), [ADR-0300](0300-input-bound-to-the-observed-scene.md) and [ADR-0301](0301-action-receipts-and-observed-effects.md)

## Context

An interaction group can acquire another window while the user reviews a
handoff. A click can reach a client even when the bridge loses its reply.
A compositor restart can reuse the action number, and a grant can change
while a matched wait is queued for writing. Each operation needs a precise
way to identify the state that justified it.

## Decision

Use native protocol 40 for paired transfers and computer-use operations.
Upgrade the bridge and compositor together. Keep MCP transport negotiation
independent of the native protocol.

- Preview the scoped interaction group after creating or locating the
  managed domain. The caller supplies the reviewed revision and exact set
  of 1–256 members, including the target, on transfer in either direction.
  The compositor compares both at commit. A conflict requires another
  review. Trusted local reclaim remains independent of this path.
- Project pixel centres through the inverse output transform, actual
  physical readback origin and render scale. Keep the observed surface
  and current hit in the same target tree, including mapped popups.
- Deliver direct text only to an enabled, focused domain-seat text-input-v3
  target. Refuse password, PIN, hidden or sensitive targets and bound each
  commit to 4,000 UTF-8 bytes so its Wayland event fits the transport.
  Applications supply these hints. They cannot establish that arbitrary
  pixels or keystrokes are safe for credentials.
- Reserve an action ID under one random nonzero compositor lifetime.
  Startup requires entropy. Lookup supplies both values and is still
  subject to principal, domain and window checks. MCP represents the
  lifetime as a decimal string to preserve all 64 bits. A different
  lifetime yields unknown. Keep the bounded history in memory.
- Recheck queued observations, directed images and wait results at the
  IPC writer against the admitted and live scopes, session, view continuity
  and lock state. Reject the entire observation if any described window or
  placement exceeds either scope. Discard withheld tokens and audit refusals.
  Check the snapshot revision before sending window metadata or pixels. Interrupt the view
  on loss of authority, including an intervening revoke and regrant.
  A region update also needs permission to see pixels.

## Consequences and rejected alternatives

Refreshing the revision inside the transfer would silently expand the
reviewed group. A second preview-token registry would duplicate existing
transaction preconditions. The host must show the preview to the user
when approval is needed. A matching revision alone cannot prove consent.

Retrying a click on reply loss can repeat a side effect. Reconcile the
reserved key, observe again after a gap or uncertain outcome, and verify
the result independently. Neither dispatch nor damage proves that a file
was saved. Avoid adding a durable input log that would retain user data.

## Verification

The [Wayland fixture](../../tests/e2e/real_wayland_mcp.rs) exercises two
clients, input isolation, text purposes and hints, gestures, a successful
save, a failed save and recovery after losing the bridge reply. Authority
and IPC tests cover fractional cropping, reused IDs, stale handoff and
delivery-time scope changes. The same [Wayland E2E suite](../../tests/e2e/real_wayland_mcp.rs)
verifies cross-process recovery, PNG integrity, and delayed MCP reads without
external Qt or browser dependencies.
[Platform qualification](../explanation/computer-use-roadmap.md#repeatable-qualification)
separates these private-server checks from physical takeover and DRM timing.
