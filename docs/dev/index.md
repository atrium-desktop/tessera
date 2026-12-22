# Contributor Documentation

Contributor-only documentation for tessera. User-facing material lives under
the other `docs/` sections; see the [documentation index](../index.md).

## Pages

| Page | Purpose |
|------|---------|
| [Computer-use contract RFC](rfc/rfc-0001-computer-use-contract.md) | Accepted native IPC and MCP cutover proposal (ratified in ADR-0299..0301) |
| [Setup](setup.md) | Toolchain, dependencies, and environment preparation |
| [Quality Assurance](quality-assurance.md) | Vertical QA architecture from unit/integration/headless E2E through Surface Preview and Nested to Isolated-VT DRM acceptance & benchmarking |
| [Local Verification](local-verification.md) | Starting a source-tree session, checking changes by hand, debugging, and hot reload |
| [Verification](verification/index.md) | Running Tessera during development and checking changes by hand: the manual verification playbook, surface and VT/DRM procedures, and hardware acceptance gates |
| [Support Matrix](verification/support-matrix.md) | What is verified right now, on which environment, and when |
| [Local Worktree](local-worktree.md) | Why a linked `local` worktree exists, what it isolates, and how to develop against a local Optics checkout, guard commits, and promote to `main` |
| [Miracast Operational Runbook](runbooks/miracast.md) | Operational guide, real-world hardware verification, WFD protocol quirks, and diagnostic playbook |
| [Nested Backend Development](nested-backend.md) | Successful-build process replacement, scene restoration, and backend validation inside a Wayland session |
| [First-Party Application Development](first-party-applications.md) | Installation staging, application discovery, and focused test behavior for standalone system applications |
| [Build, Run & Install Manifest](../how-to/build-and-run.md#install-manifest) | Complete install manifest, system unit layout, and release build contract |
| [Runtime Architecture Verification](verification/runtime-architecture.md) | Runtime ownership boundaries, shell supervision invariants, and cutover verification gates |
| [How to Validate KMS Overlay Offload](../how-to/kms-overlay-validation.md) | Hardware validation for the complete-set overlay candidate, `TEST_ONLY`, deactivation paths, and failure triage |
| [Project Layout](project-layout.md) | Source tree map and ownership boundaries |
| [Machine Gates](workflow.md#gate-a-mechanical-gates) | The xtask checks and the CI lanes that run them |
| [Architecture Topology](architecture.md) | Concentric workspace layers, capability flow, and architectural red-lines |
| [System Invariants](invariants.md) | Non-negotiable structural red-lines, admissibility matrix, and tag discipline |
| [Error Handling & Panic Discipline](error-handling.md) | Distinguishing recoverable errors from panics, lock poisoning recovery, and ratchet checks |
| [PR Workflow & Review Gates](workflow.md) | Code-to-documentation trigger matrix, xtask validation gates, and commit hygiene |
| [Design Language](design/index.md) | System-wide foundations, components, patterns, guidelines, tooling, and product surface specifications |
| [Observability](observability.md) | Structured logging (`RUST_LOG`), frame telemetry, and the native Flight Recorder (`tessera doctor` / `tessera diagnose`) |
| [Development Environment Variables](environment-variables.md) | Contributor environment overrides for backend selection, nested UI debugging, asset dumps, and XDG isolation |
| [Issue Triage](triage/index.md) | Case-based bug-attribution know-how: invariants, diagnostic recipes, and fix ownership |
| [Engineering Standards](standards/README.md) | Universal meta-standards for taxonomy, ADRs, RFCs, testing, verification, runbooks, and postmortems |
