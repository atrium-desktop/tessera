# tessera-shell-skylight

Skylight floating status HUD (`Skylight`), calendar clock formatter (`clock`),
and low-battery modal barrier (`BatteryAlert`) for the Tessera shell
([ADR-0312](../../docs/adr/0312-glance-hud-moments-and-a-clicked-card.md),
[ADR-0349](../../docs/adr/0349-modular-shell-chrome-crates-and-component-previews.md)).

## Responsibilities

- `Skylight`: floating HUD card (time, Gregorian/lunar date, workspace strip,
  battery, network, quick jump to Dial) and transient system OSD reading
  moments (`OsdKind`, `OsdParams`).
- Shares edge-anchor and privacy-capsule geometry with
  `tessera-shell-compositor`'s `PrivacyIndicator` exclusively through
  `tessera_shell::privacy_slot`.
- `BatteryAlert`: exclusive modal consent barrier for low/critical battery
  warnings (`BatteryAlertParams`).

## Previews

```bash
cargo run --locked -p tessera-shell-skylight --example skylight-preview -- --mode card
cargo run --locked -p tessera-shell-skylight --example skylight-preview -- --mode volume --level 80
cargo run --locked -p tessera-shell-skylight --example battery-alert-preview -- --percent 4 --critical
```
