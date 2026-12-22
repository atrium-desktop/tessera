# tessera-env

`tessera-env` is the shared process environment and observability foundation for
every first-party Tessera executable: the compositor binary, the idle/session
sidecars, the lock host, the CLI, and headless tools.

## Responsibilities

- Observability init (`init`): installs the structured `log` logger (ADR-0079).
  Filtering honors `RUST_LOG`; `TESSERA_LOG_FORMAT=json` switches output to
  JSON.
- Shared process foundation: panic hooks, `$XDG_RUNTIME_DIR` probing
  (`runtime_dir`), privilege/capability drop helpers (`capabilities`), and
  signal handling (`signals`) — shared across every first-party Tessera binary.

## Boundary

- Consumer crates keep using the `log` facade and never depend on this
  crate; only executables and sidecars call `init`.
- Bootstrap owns nothing that runs after the process is up: it hands a
  configured process to the composition root and exits the picture.
