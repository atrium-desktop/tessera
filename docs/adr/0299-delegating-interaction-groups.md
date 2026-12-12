---
id: ADR-0299
title: "Delegating interaction groups on a shared desktop"
status: accepted
date: 2026-12-09
scope: authority, wayland/input, runtime, shell, agent
superseded_by: null
negative_knowledge: true
---

# 0299. Delegating interaction groups on a shared desktop

- Status: Accepted
- Amended by: [ADR-0309](0309-reviewed-handoff-and-computer-use-recovery.md)
- Date: 2026-12-09
- Extends: [ADR-0103](0103-actor-authority-and-interaction-domain-architecture.md)

## Context and decision drivers

A person can already drag a running window to an Agent Interaction Domain
and keep a read-only mirror. Tessera groups all toplevels of one Wayland
client connection under one input authority. A browser may therefore move
several windows. A transferred application also keeps its existing host
resources. The proposed desktop contract makes the extent of a handoff
visible and gives the human a recovery path through ordinary Shell failure.
It builds on the [existing domain lifecycle](../how-to/ai-workspaces.md)
and [runtime ownership](0294-compositor-authority-and-restartable-desktop-shell.md).

## Decision outcome

Keep one compositor, its existing Interaction Domains, and one controller
per interaction group. Present two distinct operations. **Hand over** shows
the actual group members, the recipient, and the mirror disposition before
transfer. Commit against the displayed membership and authority revision.
A membership change before commit requires an updated preview. Subsequent
related dialogs follow the group's seat routing. Continue to check the
Actor's resource allowlist for every target and projected surface. Withhold
an out-of-scope dialog and block actions obscured by it until the human
resolves it or updates the grant.

**Launch isolated** starts an application under the domain's sandbox
policy. Launch services own the process and cgroup handles. Brokers mediate
any subsequently granted file or network access.

| Owner | Decision or data it owns |
|---|---|
| `tessera-authority` | Actor identity, grants, group membership model, controller, observers and authority revision. Check all affected resources in one transfer. |
| `tessera-wayland` | Derive group membership from actual client connections and surface roles. Route focus, pointer, keyboard, selection, grabs and serials through the controlling seat. Resolve the current hit using the scene. |
| `tessera` runtime | Serialize handoff, input and reclaim at the main loop. Enforce lock/VT and lifecycle gates. Own trusted prompts, operation feedback and the physical reclaim gesture. Supervise managed launches through launch services. |
| `tessera-composite` and capture workers | Render the directed scene selected by the runtime. Respect buffer ownership and backpressure. Workers convert, encode and deliver after the runtime's authority checks. |
| `tessera-protocol`, `tessera-ipc` and `tessera-audit` | Specify the wire types, authenticate the peer and check its live ceiling, and persist redacted decisions, respectively. |
| Ordinary Shell | Present projected state and request changes. The runtime owns the trusted handoff surface and recovery gesture even during a Shell stall. |
| Application and toolkit | Own control labels, content, text input contexts and evidence of business outcomes. |
| `tessera-mcp` and external Agent | The bridge labels image coordinates and projects native results. The Agent chooses actions and checks task outcomes. The compositor resolves the input destination. |

### Invariants & Behavioral Boundaries

Order reclaim against dispatch on the compositor thread. An already
dispatched event can reach its application. Once reclaim commits, queued
actions, capture completions and waits from the old authority cannot expose
new data or act. Cancel the former seat's drag, held buttons, held keys,
modifiers, composition and selection offers as applicable before routing
fresh input to the new controller, synthesizing balanced releases for
depressed pointers and keys on the outgoing seat. Physical reclaim gestures
are owned by the compositor and take precedence over all client grabs,
keyboard-shortcuts inhibitors, pointer constraints, and fullscreen states.
Clipboard and primary-selection state stay strictly isolated per seat during
delegation unless explicitly bridged. An observer's mirror consumes physical
clicks at its own boundary. Moving the mirror leaves the Agent seat's
coordinates intact. On lock or VT loss, suspend delivery and discard
pre-suspension observations. Resumption requires fresh observations.
XWayland is unsupported by Tessera and therefore out of scope for interaction
group membership.

Revocation stops future production and delivery. A consumer may already
hold an image or a display buffer it lawfully received. Reclaim cannot
erase that copy or undo input already sent to the application.

Scope credentials independently for topology, pixels, input and resource
access. The directed view contains only authorized surfaces. Trusted consent,
lock surfaces and human operation feedback stay outside its render and input
paths. A same-UID Agent process with ambient host privileges is outside the
confinement provided by a GUI grant. For isolation, launch the consumer and
application with only the endpoints and resources they need.

Application accessibility belongs at the toolkit boundary. An optional
external consumer may read AT-SPI for a separately authorized application
view if it can bind the provider and exact window to that grant. A shared PID,
title or app ID cannot identify one window among siblings. Start with
cooperating providers or domain-private application instances with an
enforceable endpoint. Omit the feature for ambiguous existing windows.
An actionable provider would additionally have to enforce revocation at
dispatch. The base design uses the domain seat for input.
[Application accessibility boundary](0165-purify-compositor-boundary-and-decouple-application-accessibility.md)
and [AT-SPI architecture](https://gnome.pages.gitlab.gnome.org/at-spi2-core/devel-docs/architecture.html).

## Consequences and rejected alternatives

Group handoff preserves application connections, popup serials and transient
relationships. Finer delegation inside one application, such as a single
browser tab, requires cooperation from that application. Sharing the physical
seat would let either participant redirect the other's typing. Creating a
second compositor per handoff would require moving a live Wayland connection
between servers and duplicate the source of truth for input and revocation.
A per-Agent copy of the application widget tree in the compositor would
restore the cross-process ownership removed by ADR-0165.

## Verification

Extend the [authority and seat tests](../../crates/tessera-wayland/src/tests/authority_scene.rs)
with a two-toplevel client, its transient dialog, an independent human client
and an authorized observer. Race membership change with confirmation and
reclaim with queued input while modifiers are held. Observe events at both
clients and releases at the outgoing seat. Stop the ordinary Shell and repeat
reclaim. Reject a late capture after lock. The
[computer-use roadmap](../explanation/computer-use-roadmap.md) names the
nested and physical acceptance gates.
