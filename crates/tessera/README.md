# tessera

`tessera` is the executable composition root for autonomous surface shell, a
Wayland compositor built on gfx and optics-ui.

## Responsibilities

- Initialize logging, configuration, the presentation backend, and the
  graphics stack.
- Select compositor mode or a native domain command before initializing the
  corresponding runtime.
- Construct the Wayland server, renderer, shell components, wallpaper, and
  IPC server.
- Run the frame loop and route input, window actions, application launches,
  configuration reloads, and IPC commands between the library crates.

## Boundaries

Reusable models and mechanisms do not belong in this crate. They live in the
corresponding `tessera-*` library so the executable remains wiring and lifecycle
code. The executable selects the presentation backend from `TESSERA_BACKEND`:
`auto` nests inside an existing session and drives DRM/KMS on a bare TTY, and
`headless` presents to an offscreen virtual output (`VIRTUAL-headless`) for
automated E2E verification.

## Shell Process

Ordinary desktop chrome (the Dock, Pivot, the Control Center, notification
toasts, system readings and the battery barrier) runs in the supervised
`tessera-shell` process, which this executable starts beside itself
([ADR-0297](../../docs/adr/0297-shell-client-panel-role-and-supervision.md)).
Product builds select chrome components with the features of
`tessera-shell-client`; the compositor keeps the trusted and scene-dependent
chrome and has no chrome features of its own.

## Runtime Effect

Running `tessera` composites client surfaces and shell chrome into a nested
window or directly onto a KMS display, exposes a Wayland display to clients,
and serves the control socket at `$XDG_RUNTIME_DIR/tessera.sock`. Interaction Domain
application launch additionally requires the packaged systemd user service
with delegated `cpu`, `memory`, and `pids` controllers; other compositor
functions remain available when that preflight fails.

Running `tessera` with a resource subcommand instead connects to an existing
session without entering the compositor runtime. For example:

```bash
tessera display
tessera window
tessera workspace switch next
```

## Use

For cross-repository development, create a linked Tessera worktree next to the
Optics checkout, enable the local Cargo patch there, then build and run:

```bash
git worktree add -b local ../tessera-local main
cd ../tessera-local
cp .cargo/optics-local.toml .cargo/config.toml
git config core.hooksPath .githooks
meson compile -C ../optics/build
cargo check -p tessera
cargo run -p tessera
```

The repository [Quick Start](../../README.md#quick-start) contains the full
dependency build sequence. Contributors editing both repositories should
follow
[Local Worktree](../../docs/dev/local-worktree.md).

## Related Documentation

- [Architecture](../../docs/explanation/architecture.md)
- [Setup](../../docs/dev/setup.md)
- [Workspace layout](../../docs/dev/project-layout.md)
