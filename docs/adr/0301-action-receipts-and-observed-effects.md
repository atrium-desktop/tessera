---
id: ADR-0301
title: "Recover action receipts and wait for observable effects"
status: accepted
date: 2026-12-09
scope: authority/session, runtime, ipc, mcp
superseded_by: null
negative_knowledge: true
---

# 0301. Recover action receipts and wait for observable effects

- Status: Accepted
- Amended by: [ADR-0309](0309-reviewed-handoff-and-computer-use-recovery.md)
- Date: 2026-12-09
- Extends: [ADR-0102](0102-actor-scoped-semantic-observation-and-transactional-actions.md)

## Context and decision drivers

The frame mailbox distinguishes expiry before admission from loss of a
reply after admission. Today an Actor learns its action ID in the reply.
A dropped connection after a click can leave the caller unsure whether to
try again. Even a delivered receipt only proves compositor dispatch. Saving
a document may still open a dialog or fail in the application. The native
client and MCP need the same meaning for both facts.
[Mailbox](../../crates/tessera/src/runtime/frame_mailbox.rs) and
[current MCP projection](../../crates/tessera-mcp/src/tools/platform.rs).

## Decision outcome

Reserve an action ID when issuing each observation. Return that ID with
the single-use token and a compositor lifetime identifier. Reservation
requires no journal write. The client knows the lookup key before sending
input and can retain it across connection loss. The existing token remains
the only observation credential. One observation can dispatch at most one
batch. No second idempotency-key mechanism is needed.

| Operation | Contract at the effect boundary |
|---|---|
| Observe or capture | Return the action lookup key, the connection-bound lease and an opaque cursor for the Actor's authorized view. |
| Act | Resolve the key from the token, consume the lease on the owner's attempt, and publish the disposition before sending the reply. A successful receipt names the action, target, applied count and view cursor at dispatch. |
| Look up disposition | Return pending, refused before delivery, dispatched with its receipt, or outcome unknown. Reauthenticate the principal and recheck the current domain/window read grant. The key grants no read or execution rights. |
| Wait for change | Wait after a view cursor for a scoped fact with a bounded deadline. Return the matching fact and cursor, timeout, cancellation, or a history gap requiring a fresh observation. A wait grants no pixels or input authority. |

### Invariants & Behavioral Boundaries

Keep the reservation and terminal disposition bounded in the compositor
process. Mark admission before any outbound input. A failure after partial
delivery has an uncertain outcome. Reserve capacity for the terminal
record before starting so pressure can refuse new work before it gets
effects. Concurrent submissions on one token yield at most one dispatch.
A client that loses its reply looks up the original key. A new connection
for the same principal may read a retained disposition within its current
scope, with no right to reuse the old token. After eviction or compositor
restart return unknown for an otherwise authorized lookup. A denied lookup
reveals no record existence. Clients must not resubmit uncertain mutations
automatically. Re-observe or obtain application evidence first.

Start with three wait predicates over authorized compositor state.

- A toplevel joins the specified interaction group.
- The specified window closes.
- A new directed scene update affects the specified window region. This
  establishes visual change only (at least one frame changed, not UI
  stability) and requires the pixel observation grant.

Capture the cursor at the compositor ordering point before a later client
commit can be processed. Serialize the check of retained changes and
registration for future ones at the same boundary, so opening and closing
a dialog between calls still appears in order. Keep a bounded projection
of scope-filtered facts from the existing change pipeline. External cursors
are opaque, tied to the principal, domain, authorized view and compositor
lifetime. A reauthenticated client can resume only with demonstrably
continuous authority over that view. On overflow or lost continuity return
a gap. Recheck grants at delivery. Lock, loss of VT,
reclaim and disconnect cancel pending waits. Bound waiters per Actor and
in total, deadlines and retained changes. An idle wait consumes no frames.

Distinguish **dispatched**, **scene change observed** and **application
confirmed** in adapters. Only a cooperating application can attest a
business effect such as a durable save, with its own correlation and
semantics. A later frame is evidence to inspect, even when it follows a
click immediately. Audit the same redacted action categories as today.
Limit raw images, text, key codes, coordinates and bearer tokens to their
authorized delivery paths. The receipt cache needs only disposition and
target metadata.

## Consequences and rejected alternatives

One transient control-plane table suffices for reply recovery during a
compositor lifetime. Durable exactly-once GUI execution would need a
transaction shared with arbitrary application processes. A durable click
log cannot supply that guarantee. Polling screenshots wastes bandwidth and
misses short-lived surfaces. The mutation journal records decisions, while
the wait path must also see Wayland client commits. Introducing application
predicates or an expression language in the compositor would give it
ownership of state it cannot verify.

## Verification

Drop the reply before and after dispatch, reconnect as the same and as a
different principal, evict the record, and restart the compositor. Count
actual client events. Test the interleavings on both sides of wait
registration, expiry, overflow and permission narrowing. A test client
acknowledges the click then deliberately fails its save. The adapter must
report dispatch and the observed failure without claiming task success.
The [cutover RFC](../dev/internals/rfc-0001-computer-use-contract.md) describes the
breaking client change.
