# tessera-shell-echo

Echo notification history renderer (`Echo`) and transient notification toast
banner stack (`EchoToast`) for the Tessera shell
([ADR-0349](../../docs/adr/0349-modular-shell-chrome-crates-and-component-previews.md)).

## Responsibilities

- `EchoToast`: `Chrome` component presenting transient notification banners
  with bounded dwell, swipe/click dismissal, Do Not Disturb suppression, and
  immediate retirement when notification history opens.
- `Echo`: shared notification card and history list presentation embedded in
  `tessera-shell-dial`'s Echo sheet tab.

## Preview

```bash
cargo run --locked -p tessera-shell-echo --example echo-preview
cargo run --locked -p tessera-shell-echo --example echo-preview -- --count 3 --png /tmp/echo.png
```
