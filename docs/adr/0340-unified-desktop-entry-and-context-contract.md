---
id: ADR-0340
title: "Unified Desktop Entry and Context Contract"
status: accepted
date: 2026-12-23
scope: protocol, ipc, control, shell-client, mcp, nora
superseded_by: null
negative_knowledge: true
---

# 0340. Unified Desktop Entry and Context Contract

- Status: Accepted
- Date: 2026-12-23
- Deciders: Tessera Maintainers
- Amends: [ADR-0027](0027-ipc-and-introspection.md), [ADR-0093](0093-unified-domain-oriented-aegis-command-surface.md), [ADR-0125](0125-ipc-primitive-families-and-shared-ipc-client.md)

---

## Context and Problem Statement

Tessera's desktop capabilities are currently split across four independently maintained surfaces:

1. **Shell & Settings UI** (`tessera-shell-client`, `tessera-settings`) translate UI widget events into ad-hoc `Command`, `SystemAction`, and `SettingsAction` calls.
2. **CLI** (`tessera-control`) maintains a separate hand-written argv parser and dispatch table.
3. **MCP Bridge** (`tessera-mcp`) hand-writes JSON tool schemas covering only a Computer-Use subset while remaining blind to live system controls (audio, display, Wi-Fi, Bluetooth, DND, cast) and desktop settings.
4. **Protocol** (`tessera-protocol`) exposes each verb across separate request shapes (`Do`, `Settings`, `GetWindows`, `GetSystemStatus`, `GetSettings`, etc.) with no unified self-describing catalog or single-round-trip semantic desktop snapshot.

Adding a desktop capability requires touching multiple divergent surfaces, and an AI desktop steward cannot discover or reason about the full desktop without scraping pixels or stitching together a dozen separate RPCs.

## Decision Drivers

- **One capability surface, many entries**: UI actions, CLI commands, Nora (the first-party desktop steward), and external MCP clients must project from a single authoritative capability catalog.
- **Zero privilege escalation**: Unified entry dispatch must reuse the exact same `tessera-authority` capability, scope, lease, and audit rules as native IPC verbs.
- **KISS / zero crate sprawl**: Place the contract in `tessera-protocol::entry`, which is already the shared compatibility boundary across all first-party clients and the compositor.
- **Clear UI boundary**: Transient 60fps UI gestures (pointer drags, live slider previews, local panel open/close animations) stay presentation-local; only semantic desktop queries and actions belong in the Entry Catalog.

## Decision Outcome

1. **Canonical Entry Catalog (`tessera_protocol::entry`)**:
   - Define `EntryDescriptor` (`id`, `domain`, `kind`, `risk`, `required_caps`, `summary`, `input_schema`), `EntryKind` (`Query`, `Action`, `Session`), and `EntryRisk` (`ReadOnly`, `Reversible`, `Disruptive`, `Sensitive`).
   - Define a strongly typed `EntryCall` enum with a bijective mapping to `(entry_id, JSON params)` via `decode_entry` and `EntryCall::to_wire`.
   - Cover all first-party semantic desktop domains: `desktop`, `window`, `workspace`, `app`, `notification`, `audio`, `display`, `network`, `bluetooth`, `dnd`, `cast`, `settings`, `system`, `vista`, and `session`.
2. **Unified Desktop Context (`DesktopContextSnapshot`)**:
   - Define `DesktopContextSnapshot` in `tessera_protocol::entry` aggregating outputs, workspaces, windows (including focused window id), live `SystemStatus`, persistent `SettingsSnapshot`, active notifications, and active `InteractionDomainSnapshot`s into one structured, AI-legible view.
   - Each section is optional (`Option<T>`) and populated strictly fail-closed according to the caller's authorized scope.
3. **Protocol v51 (`UNIFIED_ENTRY_VERSION = 51`)**:
   - Add `Request::ListEntries`, `Request::GetDesktopContext`, and `Request::InvokeEntry { id, params, expected_settings_revision }`.
   - Add `Response::Entries { entries }`, `Response::DesktopContext { context }`, and `Response::EntryResult { id, risk, result }`.
   - Implement `tessera-ipc`'s server dispatcher (`server/dispatch/entry.rs`) by composing directly over the existing authorized `queries::*`, `commands::do_cmd`, and `commands::settings` paths so every call inherits full capability, scope, lease, and audit-journal enforcement.
4. **Multi-Entry Projection**:
   - `tessera-ipc::Client` exposes typed `list_entries()`, `get_desktop_context()`, and `invoke_entry()` helpers.
   - `tessera-shell-client` flattens all semantic shell intents (Control Center, Dock, Skylight, Pivot, Notifications) into one canonical `EntryDispatch(EntryCall)` stream (eliminating the split `Command` / `Settings` link action enum) and feeds the live, scope-filtered `ListEntries` projection directly into `Pivot` so users can search and invoke desktop behaviors natively from Pivot.
   - `tessera-settings` routes persistent settings edits and window focus through `EntryCall` on protocol v51+.
   - `tessera-control` exposes `tessera entry list`, `tessera entry context`, and `tessera entry call <id> [json]` alongside domain subcommands.
   - `tessera-mcp` projects desktop entry tools directly from `tessera_protocol::entry::catalog()` rather than duplicating hand-written schemas.

### Invariants & Behavioral Boundaries

- `[INV-ENTRY-01] Bijective Entry Catalog`: Every `EntryDescriptor` in `tessera_protocol::entry::catalog()` has a unique dot-namespaced `id`, valid JSON Schema object, and round-trips cleanly through `decode_entry` (`test_inv_entry_catalog_roundtrip_and_uniqueness`).
- `[INV-ENTRY-02] Fail-Closed Entry Authority`: `Request::InvokeEntry` and `Request::GetDesktopContext` enforce the exact same `tessera-authority` capability, scope, and lease checks as native IPC verbs; unauthorized callers receive `Response::Error` or omitted context sections (`test_inv_entry_enforces_authority_fail_closed`).

## Consequences

### Positive
- Every new desktop capability registered in `tessera_protocol::entry` is immediately discoverable and invocable by UI, CLI, Nora, and MCP without duplicating schemas.
- Nora and external tools obtain a complete, structured picture of the desktop in a single IPC round-trip.
- Explicit `EntryRisk` metadata enables consistent confirmation and undo policies across all frontends.

### Negative / Trade-offs
- Protocol version bumps from v50 to v51; older clients negotiate down cleanly during `Hello` and never see v51 requests.
- Existing domain-specific IPC verbs remain supported for backwards compatibility while new surfaces converge onto `InvokeEntry` / `EntryCall`.

## Rejected Alternatives & Negative Knowledge

### Alternative A: Create a separate `tessera-entry` crate (Rejected)
- **Why considered**: Isolating the catalog into its own package looked clean on paper.
- **Why rejected**: `tessera-protocol` is already the single transport-neutral boundary imported by the compositor, `tessera-ipc`, `tessera-control`, `tessera-shell-client`, `tessera-settings`, `tessera-mcp`, and `tessera-nora`. Adding another crate would duplicate dependency edges across `xtask/dependency-policy.toml` without adding any compiler-enforced isolation.

### Alternative B: Route 60fps transient UI gestures through the Entry Catalog (Rejected)
- **Why considered**: Making literally every pointer and animation event an Entry looked superficially uniform.
- **Why rejected**: High-frequency frame-coupled UI interactions (window drags, hover highlights, live slider previews) are presentation state, not semantic desktop mutations. Serializing them through IPC/catalog dispatch would add latency and bloat the audit journal with noise.

## Verification

- `cargo test --locked -p tessera-protocol --lib` (`test_inv_entry_catalog_roundtrip_and_uniqueness`)
- `cargo test --locked -p tessera-ipc --lib` (`test_inv_entry_enforces_authority_fail_closed`)
- `cargo test --locked -p tessera-control --lib` and `cargo test --locked -p tessera-mcp --lib`
- `cargo run -p xtask -- check-adrs` and `cargo run -p xtask -- check-boundaries`
