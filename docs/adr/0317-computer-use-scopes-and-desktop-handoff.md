---
id: ADR-0317
title: "Computer-use scopes and temporary desktop handoff"
status: accepted
date: 2026-12-16
scope: authority, protocol, ipc, wayland, runtime, shell, mcp
superseded_by: null
negative_knowledge: true
---

# 0317. Computer-use scopes and temporary desktop handoff

- Status: Accepted
- Date: 2026-12-16

## Context and Problem Statement

An agent editing a document, an agent coordinating multiple applications in
the background and an agent operating a user's visible desktop have different
focus, observation and consent requirements. A workspace switch changes what
the user sees. Placing an application on a hidden workspace alone gives it
neither independent focus nor isolation from other clients.

This decision extends [reviewed handoff and recovery](0309-reviewed-handoff-and-computer-use-recovery.md)
and the [privacy indicator](0313-privacy-indicator-outranks-every-presentation.md).

## Decision

Choose the profile before pairing. Each profile has its own credential,
recovery state and tool catalog. The bridge checks the profile on invocation
as well as discovery. IPC independently checks the live capability ceiling.

| Profile | Authority and observation | Coordinate contract |
| --- | --- | --- |
| Window | Transfer one reviewed client group anchored at a configured window. Include dependent dialogs. No launcher or workspace commands. | Window-local logical points or pixels in a bound capture |
| Workspace (default) | An Interaction Domain owns a virtual output and seat. Sandbox launches share it. Their read-only mirrors occupy a background workspace. | Window-local, workspace-local relative to the virtual output, or bound capture pixels |
| Desktop | A paired connection may ask for temporary control of the human seat. Existing operation grants still apply. | Signed logical coordinates across physical outputs, with an explicit target |

Workspace discovery uses `ObserveOwnInteractionDomains`. Both single and
aggregate queries retain only domains controlled by the authenticated
subject. The filtered domain set determines which principals, seats, groups
and clients survive. Coarse global events remain unavailable. The global
authority revision still acts as an optimistic concurrency check.

The workspace credential requests `SetInteractionDomainState` for pause
and resume. The IPC authorizer checks every mutation before prompting or
dispatching. An empty transaction or any transfer, observer change or output
configuration cannot use this grant. Existing full transaction grants keep
their semantics. Reusing a pre-43 workspace credential would preserve its
broader ceiling, so the workspace pairing and recovery namespace changes.
Release managed domains and revoke the old pairing before migrating.

Workspace launches use the XDG application catalog. Save a view cursor before
launch and wait for a newly mapped toplevel. Verify its identity separately
because another app can map a window first. Physical workspace membership
never provides authority. Use existing domain tools for private work and
existing window and workspace commands for desktop management. A second
launcher UI, duplicate action aliases and a second window event stream
would duplicate state and recovery semantics.

### Desktop handoff

The registry permits requesting control. Each activation needs a fresh
compositor-owned confirmation. Approval binds one principal, connection
and actor session for at most five minutes and expires with the original
transport deadline if earlier. A renewed transport cannot extend control.
A paused reservation prevents a competing agent from taking over silently.
When the checklist requests handoff, declining or removing it also drops
the dependent window management, workspace management, desktop launch
and window capture operations. A smaller ceiling must never convert a
temporary operation into an independent grant. Individual commands and
transactions check the same connection capabilities before asking for grants.

The frame loop processes physical input before pending desktop effects.
Human input and trusted prompts pause control. Escape, session lock,
loss of the active display, disconnect, expiry and revocation end it.
Resumption requires a new confirmation and generation. The Shell keeps a
visible indicator during control even with no active capture or recent input.
The indicator consumes the Escape press and its matching release so the
foreground application cannot accidentally dismiss its own dialog.

A confirmation has one recipient, either an IPC request or a system action.
Other interactive picks cannot overlap it. Ignore pointer edges on the
opening layout and after a display resize. Allow requires a fresh press and
release inside the button. The frame thread stamps the answer and consumes
it once when activating control. Physical input, protected UI or display
loss in between invalidates it. A lock or inactive display also dismisses
an unanswered confirmation.

A sensitive desktop operation can itself require a prompt. The prompt pauses
control and offers one explicit choice to allow that operation and resume
the interrupted handoff. The frame thread accepts this answer only for the
same paused reservation. It rotates the generation and preserves the
original expiry. Dismissal leaves control paused. No new persistent grant
is created by this prompt.

The frame thread validates observations, focus, window geometry, surface
revisions, output layout, workspace state and pointer hits. A single-use
observation lasts up to 15 seconds. One batch targets one window. Key and
button edges balance within the batch, so interruption cannot leave a key
held across calls. Desktop typing requires existing focus and intersection
with a physical output. Pointer positions must fall on an actual display,
including when a window spans a gap between displays. Synthetic events
bypass compositor shortcuts. The agent cannot operate privileged chrome.

Desktop capture uses the existing focused-output PNG transport. The server
checks the generation again before passing the sealed descriptor and
before writing a queued desktop observation. The window wire format omits
process-local pointers. Scoped views also hide disallowed parent IDs. A PNG
alone carries no authority to click. Desktop commands from takeover
principals carry the active generation to the frame queue. A pause invalidates
pending work, including work queued before a later reapproval. Per-window
capture also requires live control for takeover principals.
Independently granted metadata queries, notifications and private
domain operations retain their own policies. Separate management clients
without the takeover capability keep their existing operation grants.

### Cursor ownership

Keep the human cursor on the existing theme path. The Shell owns the
agent's cursor and ten action badges as embedded assets. A theme change
must preserve the agent's identity and the meaning of click, drag, scroll
and keyboard feedback. Draw after delivery, omit desktop key text and
keep feedback outside the private capture. The privacy indicator remains
independent of transient feedback and cursor sprite availability.

## Alternatives and consequences

* A generic global input channel would allow blind clicks across a focus
  change and could reach consent surfaces. Targeted delivery excludes
  cross-window drags and automation of system chrome.
* Treating a desktop as one more private workspace would obscure whose
  keyboard focus changes. Desktop control explicitly shares the human seat.
* Storing permanent desktop approval would allow reconnects to inherit an
  earlier handoff. The extra approval on resume is intentional.
* XDG application discovery remains useful across desktops. User-replaceable
  action badges would make agent identity depend on theme coverage.
* Protocol 41 adds workspace coordinates, launch placement and open events.
  Protocol 42 adds desktop control. Protocol 43 narrows workspace authority.
  Existing installations must choose their
  profile and pair in the new namespace. Resolve any old managed domain
  before migration. Never retry an uncertain desktop action automatically.

## Verification

Exercise the lease clock and connection binding, consent press and release,
indicator visibility, signed coordinates, edge balance, schema gates, and
MCP over Unix IPC. Exercise the domain path with real Wayland clients. Overlay two real clients,
verify the covered client receives no input and repeat after changing focus.
Use two logical outputs with different scales, a negative origin and a gap.
Verify state-only access with a paired native client and a mixed transaction.
Manual acceptance includes pausing mid-operation, reapproval, monitor
changes, lock and unlock, and a user typing on a separate workspace.
