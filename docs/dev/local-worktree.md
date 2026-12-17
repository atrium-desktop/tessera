# Local worktree

Use one repository with a primary checkout on `main` and an adjacent linked checkout on `local`. Both consume the same tracked dependency declarations. The local worktree alone overrides the Optics source. Keep a separate Cargo target directory in each checkout.

| Component | main | local |
| --- | --- | --- |
| Rust bindings | Git tag and revision from Cargo.lock | Sibling Optics crates |
| Native libraries | Verified static installation in the user cache | Shared libraries in the sibling Meson build |
| Cargo config | No Optics overrides | Ignored copy of [the template](../../.cargo/optics-local.toml) |
| Cargo.lock | Reviewed release graph | Patched working copy, never staged |

## Workspace setup

Use the prerequisites in [Setup](setup.md). Run from a clean primary checkout.

```bash
python3 -B scripts/dev.py setup
git worktree add -b local ../tessera-local main
cd ../tessera-local
python3 -B scripts/dev.py setup
python3 -B scripts/dev.py doctor
git worktree list
```

Skip creation when the linked tree already exists. Setup enables the repository hook for the current worktree only. On local it creates a missing configuration, preserves existing files and lets Cargo refresh the working lock. On main the graph must already be locked. Setup stops if a custom core.hooksPath is active. Integrate the hooks manually before switching paths. Keep only one of the two Cargo config filenames.

## Daily development

Run `python3 -B scripts/dev.py doctor` for read-only graph verification. Session builds use locked metadata. After changing a binding or updating the template, review the ignored config and rerun setup explicitly. Compare it with `git diff --no-index .cargo/optics-local.toml .cargo/config.toml`. Preserve personal settings when updating the patch. Never hide changes with index flags.

Use [the session launchers](setup.md#session-builds) or run:

```bash
./scripts/with-optics.sh cargo check --locked --workspace
./scripts/with-optics.sh cargo nextest run --locked --workspace
```

Launchers, doctor and the commit hook check that only the local branch uses the Optics patch. A local static build still uses patched sources. CI checks the release graph independently.

## Promote to main

Review `git log main..local` and `git diff main...local`. Make sure every feature being promoted can use a published Optics release. In a clean main checkout, use `git merge --squash local` only for a fully reviewed batch, or select individual commits. Inspect the staged diff. If an approved upgrade is needed, use `cargo run -p xtask -- optics --set vX.Y.Z` and refresh the canonical lock with `cargo metadata --format-version 1`. Check the graph with `python3 -B scripts/dev.py verify-graph`. Run the locked checks above and the relevant session tests before committing.

### Overview dependency check

The [retained SHM snapshot](../adr/0323-shm-snapshot-storage.md) requires
`optics_gfx::UploadBuffer`. The [GPU timing path](observability.md) uses
`Frame::timestamp_begin`, `timestamp_end`, `timestamp_uploads` and
`collect_timestamps`. Optics `v0.0.110` lacks these bindings. The sibling
checkout can have the same package version with different code.

Before promoting those changes, select a released Optics revision containing
both the Rust bindings and their native implementations. Verify the locked
workspace from the unpatched checkout and run the [overview profile](verification/overview-pacing.md)
with GPU collection enabled. Keep the resolved Optics revision with the
results. A successful local dynamic build only covers the sibling checkout.

## Synchronize local

Keep the local lock unstaged. Compare it with HEAD and preserve any intentional dependency edits separately. If upstream changes require a clean lock for synchronization, save the working lock outside the checkout and restore only Cargo.lock from HEAD. Fast-forward with `git merge --ff-only main` when possible. Squash promotion leaves divergent history. Inspect it, then merge main into local or rebase only the unpromoted commits after preserving all work. Rerun setup to refresh the local lock. Do not discard work or force-push as a routine synchronization step.

## Troubleshooting

- A partial patch, duplicate configuration or stale native directory requires updating the ignored configuration. Check every binding against the template.
- A lockfile failure on main requires review of the canonical manifest and lock. Do not run an unlocked build to silence it.
- For cache and offline operation see [session builds](setup.md#session-builds). For release checks see [workflow](workflow.md).
