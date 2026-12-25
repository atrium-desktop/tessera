# tessera-shell-compositor

Compositor-owned trusted and scene-dependent chrome surfaces linked exclusively
by the `tessera` compositor binary
([ADR-0297](../../docs/adr/0297-shell-client-panel-role-and-supervision.md),
[ADR-0349](../../docs/adr/0349-modular-shell-chrome-crates-and-component-previews.md)).

## Responsibilities

- **Scene-dependent / compositor-live surfaces**: `Vista` (+ `layout::vista`),
  `Reel` (+ `layout::reel` + `preview`), `Ink`, `Aperture`, `HotZones`,
  `PrivacyIndicator`.
- **Trusted authority & security surfaces**: `AgentFeedback`,
  `ControlledWindowGuard`, `AppPicker`, `SecretPrompt`, `ConfirmPrompt`,
  `CapabilityPrompt`.

## Boundaries

- `tessera-shell-client` must never depend on this crate (enforced by
  `cargo run -p xtask -- check-boundaries`).

## Previews

```bash
cargo run --locked -p tessera-shell-compositor --example prompts-preview -- --kind capability
cargo run --locked -p tessera-shell-compositor --example vista-preview -- --pick window
cargo run --locked -p tessera-shell-compositor --example reel-preview -- --windows 5
cargo run --locked -p tessera-shell-compositor --example ink-preview
cargo run --locked -p tessera-shell-compositor --example aperture-preview -- --mode region
cargo run --locked -p tessera-shell-compositor --example overlays-preview
```
