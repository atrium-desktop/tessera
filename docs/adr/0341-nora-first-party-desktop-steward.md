---
id: ADR-0341
title: "Nora — First-Party Out-of-Process AI Desktop Steward"
status: accepted
date: 2026-12-23
scope: nora, authority, protocol, control
superseded_by: null
negative_knowledge: true
---

# 0341. Nora — First-Party Out-of-Process AI Desktop Steward

- Status: Accepted
- Date: 2026-12-23
- Deciders: Tessera Maintainers
- Supersedes: [ADR-0113](0113-platform-ai-backend-and-agent-product-removal.md)
- Amends: [ADR-0031](0031-agent-as-scoped-ipc-client.md), [ADR-0103](0103-actor-authority-and-interaction-domain-architecture.md)

---

## Context and Problem Statement

[ADR-0113](0113-platform-ai-backend-and-agent-product-removal.md) removed the early in-tree agent product (`fuji` / `aegis-agent-workspaces`) so the compositor could remain a pure, model-free platform exposing `tessera-mcp` for external Computer-Use agents.

While `tessera-mcp` excels at letting an external agent operate a delegated application window, it leaves Tessera without a **first-party desktop steward** — an AI that holds a clear, live, semantic understanding of the desktop itself (displays, workspaces, windows, audio, network, Bluetooth, power profiles, settings, notifications, and privacy state) and serves as a native human-language entry point alongside UI and CLI.

## Decision Drivers

- **AI-native desktop experience**: Ship a cohesive first-party steward named **Nora** ("light" entering the `Atrium` / `Skylight` / `Optics` desktop) that understands and orchestrates the desktop through the [Unified Desktop Entry Contract](0340-unified-desktop-entry-and-context-contract.md).
- **Preserve the microkernel stability boundary**: The compositor (`tessera`), Wayland server, renderer, and shell library must never link model runtimes, HTTP clients, prompts, or inference loops.
- **Risk-gated autonomy**: Safe read/reversible desktop actions should feel instantaneous; disruptive or sensitive actions must require explicit user confirmation.
- **Model neutrality**: Support both zero-dependency deterministic local intent planning (offline, instant, deterministic in tests) and OpenAI-compatible / local Ollama tool-calling endpoints without locking Tessera to a single model vendor.

## Decision Outcome

1. **Supersede ADR-0113 with a Clean Process Boundary**:
   - Tessera ships **Nora** as a first-party, out-of-process crate and binary (`crates/tessera-nora`, binary `tessera-nora`) alongside `tessera-shell-client`, `tessera-settings`, and `tessera-mcp`.
   - The compositor (`tessera`) never depends on `tessera-nora`. Nora connects strictly over `tessera-ipc` using `Request::ListEntries`, `Request::GetDesktopContext`, and `Request::InvokeEntry` (ADR-0340).
2. **Nora Core Architecture (`crates/tessera-nora`)**:
   - **Desktop Steward Engine (`Steward`)**: Fetches live `DesktopContextSnapshot` and `EntryDescriptor` catalog, plans one or more `EntryRequest` steps via a pluggable `NoraProvider`, enforces the risk confirmation gate, dispatches approved calls over `tessera-ipc`, and returns structured execution reports.
   - **Risk Gate & Declarative Policy (`NoraPolicy` + `ConfirmationHandler`)**:
     - `NoraPolicy` evaluates explicit `Deny` > exact entry rule > domain wildcard rule (`audio.*`) > `EntryRisk` default (`ReadOnly` / `Reversible` → `Allow`; `Disruptive` / `Sensitive` → `Ask`), loaded optionally from `$XDG_CONFIG_HOME/tessera/nora-policy.json`.
     - Any entry resolving to `Ask` MUST pass an explicit `ConfirmationHandler` (preferring the compositor's trusted `PickConfirm` modal dialog) before invocation; denied or unconfirmed calls are never dispatched.
     - Built-in scope `LOCAL_NORA_SCOPE` (`Scope::nora()`) binds `tessera-nora` by kernel peer identity (`SO_PEERCRED`), permitting semantic observation, orchestration, and `PickConfirm` while hard-excluding `QuitSession`, `ControlHostPower`, `InjectInput`, and policy/agent admin writes.
   - **Pluggable Providers (`NoraProvider`)**:
     - `LocalIntentProvider`: Deterministic, zero-network intent router for common desktop queries and commands (volume, mute, brightness, DND, Wi-Fi, Bluetooth, workspace switching, window focus/close/maximize/minimize, vista toggle, desktop context summary) in both English and Chinese.
     - `OpenAiCompatibleProvider`: Standards-based HTTP/1.1 JSON tool-calling client (built on `std::net::TcpStream` + `serde_json` with zero new external workspace dependencies) compatible with local Ollama, llama.cpp, vLLM, and OpenAI-compatible gateways, configured via `TESSERA_NORA_ENDPOINT`, `TESSERA_NORA_MODEL`, and optional `TESSERA_NORA_API_KEY`.
3. **Modular, Frontend-Agnostic Architecture**:
   - `tessera-nora` is structured as a high-cohesion library (`policy`, `planner`, `steward`, `session`) plus a standalone `tessera-nora` binary (`--context`, `--entries`, `--json`, one-shot, interactive REPL) and `tessera nora` CLI delegation.
   - `Pivot` and ordinary desktop chrome remain strictly decoupled from Nora (Pivot operates desktop behaviors directly via ADR-0340's Unified Desktop Entry catalog); Nora's dedicated future graphical/voice surface can attach directly to `NoraSession` without altering the compositor or shell core.

### Invariants & Behavioral Boundaries

- `[INV-NORA-01] Compositor Model-Free Boundary`: `tessera`, `tessera-wayland`, `tessera-platform`, `tessera-composite`, and `tessera-shell` MUST NEVER depend on `tessera-nora` (enforced by `cargo run -p xtask -- check-boundaries` and `xtask/dependency-policy.toml`).
- `[INV-NORA-02] Risk-Gated Execution`: Nora MUST NEVER dispatch an `EntryRisk::Disruptive` or `EntryRisk::Sensitive` entry without explicit confirmation (`test_inv_nora_gates_sensitive_and_disruptive_entries`).
- `[INV-NORA-03] Declarative Policy Precedence`: Explicit `Deny` rules override domain wildcards and risk defaults fail-closed (`test_inv_nora_policy_precedence_and_deny_override`).

## Consequences

### Positive
- Tessera gains an authentic AI-native steward that understands the whole desktop semantically and shares the exact same Entry surface as UI and CLI.
- Compositor frame pacing, Vulkan rendering, and Wayland stability remain 100% isolated from model latency, network I/O, or provider churn.
- Local offline operation works out of the box with zero API keys, while any local or cloud tool-calling LLM can plug in seamlessly.

### Negative / Trade-offs
- Re-introduces a first-party AI binary in the workspace (`tessera-nora`), increasing workspace maintenance surface; mitigated by keeping `tessera-nora` small, zero-external-HTTP-crate, and strictly decoupled behind `tessera-protocol::entry`.

## Rejected Alternatives & Negative Knowledge

### Alternative A: Embed Nora directly inside the `tessera` compositor process (Rejected)
- **Why considered**: Direct in-process access to compositor state would avoid IPC serialization.
- **Why rejected**: Violates the microkernel stability boundary. Network/model stalls, prompt churn, or panics inside an LLM runtime would threaten frame pacing and desktop session survival.

### Alternative B: Keep only `tessera-mcp` with no first-party steward (Rejected)
- **Why considered**: Preserved ADR-0113's strict "platform-only" stance.
- **Why rejected**: External MCP clients treat Tessera as a generic Computer-Use target rather than an AI-native desktop with a coherent steward and unified UI/CLI/AI entry contract.

## Verification

- `cargo run -p xtask -- check-boundaries` (`[INV-NORA-01]`)
- `cargo test --locked -p tessera-nora` (`test_inv_nora_gates_sensitive_and_disruptive_entries`)
- `cargo run -p xtask -- check-adrs`
