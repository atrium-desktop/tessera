---
id: ADR-0304
title: "Fail-closed IPC authorization reaches every first-party client"
status: accepted
date: 2026-12-09
scope: authority, ipc, protocol, control, settings, shell-client, idle, runtime, tests
superseded_by: null
negative_knowledge: true
---

# 0304. Fail-closed IPC authorization reaches every first-party client

- Status: Accepted
- Date: 2026-12-09
- Deciders: Tessera Maintainers
- Amends: [ADR-0027](0027-ipc-and-introspection.md),
  [ADR-0128](0128-peer-identity-bound-built-in-scopes-and-capture-indicator.md),
  [ADR-0271](0271-content-type-hints-connector-content-type-and-screensaver-inhibit-bridge.md),
  [ADR-0297](0297-shell-client-panel-role-and-supervision.md)

---

## Context and Problem Statement

The actor-authority work (ADR-0299 to ADR-0301) made observation
fail-closed. `ActorScope::permits_observation` grants an `Observe*` capability
only when the scope pregrants it, and an anonymous connection resolves to an
empty scope. There is no ambient query any more.

The servers changed and the clients did not. Every first-party client that
connected anonymously for some of its traffic stopped working:

- The `tessera` CLI's query commands (`window`, `display`, `system status`,
  the event stream) connected anonymously. With fail-closed observation,
  every one of them fails ("GetWindows requires query and a live scope").
- `tessera-settings` watched for changes, and fell back to read-only, on
  anonymous connections. It would never see a snapshot or an event.
- `tessera-shell`'s watch link and its read-only fallback were anonymous.
  The shell would never receive the state it renders.
- `tessera-idle` powered the displays off and on through an anonymous
  control connection. That was already refused before this work, because
  lockdown makes anonymous connections query-only. The live session's
  journal shows `idle: output power request failed; retrying in 5.00s:
  command requires a capability not granted` every five seconds, so
  idle-driven display power-off had silently never worked.

The same work also dropped the connection capability-class gate
(ADR-0027) from three request paths, leaving the scope as the only check.
The paths were commands (`Request::Do`), settings transactions, and agent
policy writes. A scope that pregranted `Focus` therefore authorized a focus
command on a connection that never requested `control`.

The test fakes hid all of this. Each one invented its own contents for
the built-in scopes (`Scope::unscoped()` for owner-admin, an empty `ops`
list for agent-admin and Settings), and those had drifted from what the
compositor actually grants.

---

## Decision Drivers

1. Fail-closed observation is correct and stays. A client that needs to
   observe must hold a scope that says so.
2. Two independent layers: the connection's capability class and the
   scope's operation. Neither can stand in for the other.
3. A built-in scope has exactly one definition. A fake that restates it
   will drift from it.

---

## Architectural Decisions

### 1. Every first-party connection claims its built-in scope

No first-party client connects anonymously.

| Client | Scope | Notes |
|---|---|---|
| `tessera` CLI | `tessera-owner-admin` | query paths now included; control paths already did |
| `tessera-settings` | `tessera-settings` | both links; read-only means "scope granted, `session` withheld" |
| `tessera-shell` | `tessera-shell` | both links; the watch link requests `query` only |
| `tessera-idle` | `tessera-idle` | inhibitor and display power |
| `xdg-desktop-portal-atrium` | `atrium-portal` | settings query/subscription links as well as capture/pick/cast links |

If a scope claim is refused, nothing is observable. That is reported as
a refusal; there is no anonymous fallback.

`Request::Subscribe` enforces the same boundary as every `Get*` query: it
requires the `query` capability class and a live scope holding at least one
coarse `Observe*` capability, and every coarse or journal subscription lane
filters broadcasts against its live scope (built-in scopes and principals
alike). Anonymous connections receive neither snapshots nor broadcast events.

### 2. Built-in scopes are defined once, in `tessera-authority`

`ActorScope::owner_admin`, `agent_admin`, `interaction_domain_admin`,
`settings_app` and `shell` are the definitions. The compositor's
`builtin_ipc_scopes` resolves the scope names to them, and the test fakes,
the e2e handlers and the Settings preview mock call the same functions.

### 3. Capability class and scope are both checked

`Request::Do`, `Request::Settings` and the five agent-policy writes check
the connection's capability class first and the scope second. There is one
exemption: a scope that holds `FocusOwnWindow` but not `Focus` has its
Focus commands decided by the scope alone. This is how Settings, which
holds only `session`, raises its own window. Focusing any other window is
refused as out of scope.

### 4. The compositor admits its own executable for the CLI scopes

The owner-admin, agent-admin and interaction-domain-admin scopes admit
`/usr/bin/tessera`, `/usr/local/bin/tessera`, and the compositor's own
executable. The CLI *is* that executable. A packaged compositor's own path
is already on the list, and a compositor run from a build tree now admits
that build's CLI. This is the same rule the compositor applies to the
siblings it supervises.

### 5. The idle scope powers the displays

`tessera-idle` holds `IdleInhibit` and `ControlBacklight`. `SetOutputPower`
belongs to the display device class `ControlBacklight` covers.

### 6. The chrome screenshot has its own journal record

Screenshots stopped being an IPC command. The Print-key and region
screenshots are recorded as `JournalMutation::Screenshot { region }`. Only
whether a region was selected is kept, never the path or the rectangle.
The pending-screenshot plumbing that only the removed command fed is
deleted.

### 7. Scoped dispatch never panics on a revoked scope

The observation, lookup and wait paths bind the live scope with
`if let Some(scope)`. A scope revoked between authorization and dispatch is
refused as out of scope, not unwrapped.

---

## Consequences

### Positive

- The CLI, Settings, the shell and idle work under fail-closed
  authorization. The whole workspace suite passes (2566 tests), with
  e2e coverage of the CLI against a fake server and the supervised shell
  docking through its scope.
- The idle daemon can power the displays off and on again.
- A scope cannot authorize work its connection never asked for.

### Negative & Trade-offs

- `ControlBacklight` also permits brightness changes, so idle holds slightly
  more than it uses. A dedicated output-power capability would be narrower,
  at the cost of a new protocol capability for one caller.
- A Settings or shell instance whose scope is refused now shows nothing
  instead of a read-only view. That is the intended fail-closed outcome.

---

## Rejected Alternatives & Negative Knowledge

### 1. Restore ambient query for anonymous connections
- **Why considered**: it would have fixed every client at once.
- **Why rejected**: it reverses the decision these records exist to make.
  Observation is authority.

### 2. Keep anonymous fallbacks for "degraded" modes
- **Why considered**: a read-only view is better than none.
- **Why rejected**: under fail-closed authorization an anonymous connection
  observes nothing, so the fallback is dead code that looks alive. Read-only
  is expressed as a granted scope without the write class.

### Negative knowledge

- **A test fake that restates a built-in scope will drift.** Fakes call the
  shared definition.
- **Tightening a server without moving every client breaks the clients
  silently.** When authorization changes, audit every
  `Client::connect` / `connect_with` call in production code.
- **A scope is not a capability class.** Removing the ADR-0027 gate made a
  scope's operation list sufficient on its own, which no client had asked for.
