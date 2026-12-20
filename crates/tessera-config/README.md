# tessera-config

`tessera-config` owns the versioned TOML configuration schema, loader,
diagnostics, typed document edits, atomic persistence, and caller-driven
live-reload detection for tessera.

## Responsibilities

- Parse `$XDG_CONFIG_HOME/tessera/config.toml` and validate its schema version.
- Reject unknown or malformed values with structured diagnostics.
- Resolve configuration entries into shared `tessera-desktop` models.
- Apply typed dock, input, and output edits while preserving comments and
  unrelated keys.
- Validate the complete edited document and publish it with an atomic
  same-directory replacement.
- Explicitly migrate supported legacy schemas while preserving comments and
  creating a durable, non-overwriting owner-only backup.
- Track file identity, length and modification time for the document and its selected custom theme.

## Boundaries

This crate owns the on-disk representation, not settings policy. It does not
authorize requests, apply live state to the compositor or backend, serialize
independent callers, own a filesystem-watcher thread, or render configuration
UI. The compositor validates settings transactions, serializes typed edits on
one worker, and applies successfully persisted state.

## Runtime Effect

`Config::parse` checks the document without I/O. Loading also resolves the
named theme. A missing main file selects defaults. An invalid main file
fails the reload. A missing or invalid theme sets `appearance.theme_error`
and leaves the remaining settings usable. `ConfigStore::apply` performs one
read-modify-validate-write transaction: invalid input never replaces the
existing file, and a successful write is flushed and atomically renamed into
place.

## Use

```rust
let path = tessera_config::default_path().expect("a config directory is available");
let store = tessera_config::ConfigStore::new(path);

if let Some(config) = store.load()? {
    let (keymap, diagnostics) = config.keymap();
    // Apply the validated snapshot and report diagnostics.
}
```

Use `ReloadWatcher::load` to obtain the startup baseline and load result
together. Pass the baseline to the worker, poll `is_current` there, and
refresh both values on changes. Keep the returned baseline even on errors
to avoid repeating diagnostics. Serialize edits on that same worker and
use the baseline returned by `ConfigStore::apply_snapshot` after a commit.

Use `tessera config validate [path]` for an offline validation and
`tessera config migrate [path]` for an explicit migration. The normal loader
never changes a file or guesses how to translate removed authority.

## Related Documentation

- [Configuration reference](../../docs/reference/config.md)
- [Configuration system decision](../../docs/adr/0026-configuration-system.md)
- [Workspace layout](../../docs/dev/project-layout.md)
