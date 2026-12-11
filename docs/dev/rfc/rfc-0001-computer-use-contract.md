---
id: RFC-0001
title: "Cut over the native computer-use contract and the MCP bridge"
status: accepted
date: 2026-12-09
author: "Codex"
target_adr: "ADR-0299, ADR-0300, ADR-0301"
withdrawn_reason: null
---

# RFC-0001. Cut over the native computer-use contract and the MCP bridge

A user delegates an editor while typing in another application. The Agent
clicks Save, loses its reply and reconnects. It must be able to find out
what was dispatched and wait for a dialog without activating Save twice.
This proposal has been ratified and implemented in IPC protocol 38. The
binding contract is specified in [delegation](../../adr/0299-delegating-interaction-groups.md),
[scene-bound input](../../adr/0300-input-bound-to-the-observed-scene.md)
and [receipt recovery](../../adr/0301-action-receipts-and-observed-effects.md).

## Operations under review

These are logical signatures. The release that implements them
assigns the wire revision and updates tool discovery.

```text
observe(domain) or capture(domain, crop)
    -> window snapshot, optional image and mapping, token, action key, view cursor
act(domain, expected window, token, bounded actions)
    -> dispatch receipt with action key and cursor, or typed refusal or uncertainty
lookup(domain, action key)
    -> scoped dispatch disposition
wait(domain, after cursor, predicate, deadline)
    -> matched fact and cursor, timeout, cancelled, or gap
```

The existing Actor session authenticates every call. Capture adds separately
authorized pixels. Only the issuing connection can spend the token. An
authorized reconnect can look up its own disposition during the same
compositor lifetime. The cursor orders changes visible to this Actor. A
reconnect takes a fresh observation if it cannot resume that view.
Application confirmation is supplied independently by a cooperating
application. A lost GPU capture, expired wait or admission failure has a
bounded error path and cannot stall physical input or presentation.

## Compatibility and cutover

Ship the server, native library, CLI and MCP schema for the changed Actor
operations together. Require the new negotiated revision for these
operations. An old bridge on a new server receives an explicit unsupported
contract error before mutation. A new bridge on an old server withholds
these tools and reports the required revision. Publish the replacement MCP
input operation under a distinct tool name and remove the old entry at
cutover. Cached calls to the retired name fail even when their arguments
happen to fit the new schema. Replace the ambiguous `verified` flag for Actor
input with the dispatch disposition. Keep one execution path. Unrelated
IPC families retain their normal version negotiation.

Release notes must list removed fields, new coordinate units, result
semantics and the minimum matching bridge. Restart drops outstanding leases,
waits and transient receipts. Preserve existing principal credentials,
grants according to their original lifetimes, and readable historical
audit records. Qualify old audit fixtures and existing bridge identity
recovery. Old journal entries cannot supply a missing new receipt.

## Review and readiness

Resolve the following with measurements or fixtures before ratifying the
corresponding draft. Record the decision in the ADR and close this RFC
when the contract is settled.

- What finite per-Actor and global evidence, receipt and waiter budgets fit
  the measured workloads? Fill the budgets, interrupt the client and show
  bounded cleanup and a usable physical seat.
- Does receiving-surface continuity avoid enough false conflicts on real
  editors and browsers? Measure same-surface animation separately. Ship
  the strict comparison wherever continuity cannot be established.
- Can each supported bridge distinguish refusal before dispatch from an
  uncertain outcome, including a lost MCP stdio reply? Run mixed-version
  discovery, reconnect and duplicate-submission fixtures against both ends.

Release qualification follows the [computer-use roadmap](../../explanation/computer-use-roadmap.md).
