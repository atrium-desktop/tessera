---
id: ADR-0328
title: "Tiered ScreenCast Persistence, Explicit Consent Opt-In, and Central Revocation"
status: accepted
date: 2026-12-18
scope: protocol/ipc, shell/confirm-prompt, portal/screencast, settings/privacy
superseded_by: null
negative_knowledge: true
---

# 0328. Tiered ScreenCast Persistence, Explicit Consent Opt-In, and Central Revocation

- Status: Accepted
- Date: 2026-12-18
- Deciders: Tessera Maintainers
- Related: [ADR-0054](0054-interactive-target-picking.md), [ADR-0075](0075-independent-portal-package-and-backend-contract.md), [ADR-0128](0128-peer-identity-bound-built-in-scopes-and-capture-indicator.md), [ADR-0313](0313-privacy-indicator-outranks-every-presentation.md), [ADR-0327](0327-component-owned-motion-and-skylight-privacy-fusion.md)

---

## Context and Problem Statement

Repeating interactive screen selection every time a user opens a streaming or
conferencing application (such as OBS Studio) is poor ergonomics, yet granting
an application blanket, permanent screen-capture permission is an unacceptable
privacy failure.

The XDG Desktop Portal ScreenCast contract solves this with opaque, per-source
`restore_token` grants and two persistence levels (`persist_mode = 1` for
application lifetime; `persist_mode = 2` until explicitly revoked). An
evaluation of the current implementation across `tessera` and
`xdg-desktop-portal-atrium` revealed four structural gaps:

1. **Inverted `persist_mode` semantics**: `RestoreStore` stored `mode 1` on
   disk and `mode 2` in memory, reversing the freedesktop specification and
   causing spec-compliant clients requesting `persist_mode = 2` to lose grants
   across restarts.
2. **Implicit persistence without explicit opt-in**: `Request::PickConfirm`
   carried no opt-in affordance, so any client requesting `persist_mode > 0`
   silently received a restore token on confirmation without telling the user.
3. **Incomplete target tiering**: Only whole-desktop and connector-scoped
   `Output` selections could be restored. First-class `Workspace` captures had
   no persistence path, and `Window` captures could not even persist in memory
   within the same application run.
4. **No user-facing revocation**: Revoking a persisted ScreenCast token
   required manually deleting `$XDG_DATA_HOME/atrium-portal/screencast-restore.json`
   and did not terminate any live capture session started from that token.

## Decision Drivers

- **Zero silent privilege escalation**: Persistence requires explicit user
  opt-in, never expands scope on target disappearance, and never guesses a
  window across restarts.
- **Single source of truth**: The compositor owns live stream enforcement and
  the always-on `PrivacyIndicator` (ADR-0313); the portal owns the persisted
  `restore_token` ledger and exposes a narrow management interface to Settings.
- **Spec fidelity**: Match freedesktop `org.freedesktop.portal.ScreenCast`
  `persist_mode` semantics (`0` none, `1` application lifetime, `2` revocable).
- **KISS & Break Clean**: Bump store schema version to cleanly invalidate
  pre-fix inverted tokens rather than carrying migration ambiguity.

## Considered Options

- **Option 1: Blanket per-app ScreenCast allowlist in the compositor**.
- **Option 2: Tiered per-source `restore_token` persistence in the portal, explicit `PickConfirm` opt-in in the compositor, and a dedicated D-Bus revocation interface consumed by `tessera-settings`** (chosen).
- **Option 3: Cross-restart window restoration via `(app_id, title)` heuristic matching**.

## Decision Outcome

Chosen option: **Option 2**, because it preserves per-source least privilege
(supporting multi-source clients like OBS where each scene source holds its own
opaque token), keeps live enforcement and privacy indication in the compositor,
and gives users a single place to audit and revoke remembered grants.

### 1. Spec-Faithful `persist_mode` & Store Schema v2

- `PERSIST_MODE_NONE = 0`: no token issued.
- `PERSIST_MODE_APPLICATION = 1`: in-memory only, bound to `(owner, app_id)`,
  evicted when the caller disconnects or the portal exits.
- `PERSIST_MODE_REVOKABLE = 2`: persisted atomically (`0600`) to
  `$XDG_DATA_HOME/atrium-portal/screencast-restore.json` (`version = 2`),
  bound to `app_id`, valid until explicitly revoked.
- On the backend D-Bus wire (`org.freedesktop.impl.portal.ScreenCast` v4+),
  tokens cross as `restore_data` (`(suv)`) = `("ATRIUM", 1_u32, Variant(token))`
  so `xdg-desktop-portal` translates them into per-application `restore_token`
  strings; foreign vendors or unknown versions fail closed to interactive
  selection.
- Each persisted entry carries an opaque public `grant_id` (distinct from the
  secret `restore_token`), `created_at`, and `last_used_at` timestamps.
- Upgrading `STORE_VERSION` from `1` to `2` fails closed on pre-fix inverted
  v1 files rather than misinterpreting their modes.

### 2. Tiered Persistence by Target Semantic Stability

| Capture Target | `mode 0` | `mode 1` (App lifetime, memory) | `mode 2` (Until revoked, disk) |
|---|---|---|---|
| `Monitor` (`Desktop` / `Output`) | No | Yes | Yes (with explicit opt-in) |
| `Workspace` | No | Yes | Yes, by `(connector, label \| index)` (with explicit opt-in) |
| `Window` | No | Yes, by exact live `WindowId` (`mode 2` auto-downgrades to `1`) | **Never** |
| `Virtual` | No | Never | Never |

- **Workspace resolution**: On issue, the portal queries the compositor's
  `Workspaces` snapshot to record `(connector, label, index)`. On restore, it
  resolves by `(connector, label)` when `label` is `Some`, or `(connector, index)`
  when unlabeled. If the connector or matching workspace does not exist, restore
  fails closed to the interactive Vista picker.
- **Window restriction**: `StoredSource::Window { window }` is structurally
  rejected from disk storage (`PERSIST_MODE_REVOKABLE`). In memory
  (`PERSIST_MODE_APPLICATION`), restore succeeds only if that exact `WindowId`
  is still present in the compositor's live `Workspaces` snapshot.

### 3. Explicit Consent Opt-In in `PickConfirm` (Protocol v46)

- `Request::PickConfirm` gains `remember_label: Option<String>` (bounded text,
  optional for backward compatibility).
- `ConfirmPickResult` gains `ConfirmedAndRemember`.
- When `remember_label` is `Some(...)`, `ConfirmPrompt` renders an
  **unchecked-by-default** checkbox row toggleable by pointer click or `Space`.
  Confirming while checked returns `ConfirmedAndRemember`; confirming while
  unchecked returns `Confirmed` (granting this session only, with no restore
  token issued and `persist_mode = 0` reported to the client).

### 4. Portal Management Interface & `tessera-settings` Privacy Module

- `xdg-desktop-portal-atrium` exports `org.atrium.Portal.ScreenCastPermissions`
  at `/org/atrium/Portal/ScreenCastPermissions` on the user session bus with:
  - `List() -> a(ssssttu)`: returns persisted grants (`grant_id`, `app_id`,
    `source_type`, `target_label`, `created_at`, `last_used_at`,
    `active_sessions`). **Never** exposes raw `restore_token` secrets.
  - `Revoke(grant_id: s) -> b`: deletes the persisted entry atomically **and**
    immediately terminates every live `CastSession` started from that token.
  - `RevokeAll() -> u`: clears all persisted entries **and** terminates every
    live `CastSession` started from a persisted token.
- `tessera-settings` adds a `Privacy` module (`ApplyPolicy::Local`,
  `ModuleCategory::System`) that displays persisted ScreenCast grants and
  invokes `Revoke` / `RevokeAll` over `tessera-dbus`.
- Live capture visibility remains owned exclusively by `PrivacyIndicator`
  (ADR-0313) without duplicating recording indicators into Skylight moments.

### Invariants & Behavioral Boundaries

- `[INV-PERSIST-01] Spec-faithful modes`: `persist_mode = 1` is memory-only
  (app lifetime); `persist_mode = 2` is on-disk (until explicitly revoked).
- `[INV-PERSIST-02] Window never on disk`: `StoredSource::Window` is rejected
  from disk storage and can only be restored by exact live `WindowId` in memory.
- `[INV-PERSIST-03] Explicit opt-in`: No restore token is issued unless the
  user explicitly opts in via `ConfirmPickResult::ConfirmedAndRemember`.
- `[INV-PERSIST-04] Secret isolation`: Management APIs expose `grant_id`
  metadata only and never return raw `restore_token` values.
- `[INV-PERSIST-05] Immediate revocation`: Revoking a grant deletes the token
  and terminates any live ScreenCast session backed by that token.
- `[INV-PERSIST-06] Fail-closed restore`: Any missing connector, missing
  workspace, vanished window, or `app_id` mismatch falls back to interactive
  Vista selection without broadening capture scope.

## Rejected Alternatives & Negative Knowledge

### Blanket per-app ScreenCast allowlist
- **Why considered**: Simplest possible UX ("allow OBS once, forever").
- **Why rejected**: Violates least privilege. An application could silently
  capture arbitrary screens or windows without user knowledge, and cannot map
  multiple distinct OBS scene sources to their intended targets.

### Cross-restart window restoration via `(app_id, title)` heuristics
- **Why considered**: Convenient for users who capture a single application
  window in OBS.
- **Why rejected**: Wayland has no cross-restart window identity. Heuristic
  matching silently binds to the wrong window when multiple windows exist or
  when a browser/editor opens sensitive content on restart. Users wanting
  cross-restart stability for a dedicated application should place it on a
  dedicated `Workspace` and persist the `Workspace` capture instead.

## Consequences

### Positive
- Multi-source apps (OBS Studio, browsers, conferencing tools) restore stable
  `Output` and `Workspace` captures without repeated prompts.
- Every silent restore lights the compositor's non-interactive
  `PrivacyIndicator` (ADR-0313) and can be audited and revoked in Settings.
- Revocation immediately terminates active sessions backed by the revoked
  grant.

### Negative / Trade-offs
- Unlabeled dynamic workspaces rely on `(connector, index)` across restarts;
  if workspace count shrinks below `index`, restore fails closed to Vista.
- Existing pre-v2 `screencast-restore.json` files are ignored on upgrade so
  users re-confirm once under the corrected `persist_mode` semantics.
