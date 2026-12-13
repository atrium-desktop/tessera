# Local Worktree

Tessera is developed in two Git worktrees of the same repository: a primary
worktree on `main` that is always canonical, and a linked worktree on `local`
that is free to build against unpublished sibling-repository state. This guide
explains why that split exists, what it isolates, and how to work and promote
across it.

The pattern is general: any sibling repository that Tessera depends on through
a tagged Git source can be iterated on this way. Today the only such sibling is
**Optics** (the native graphics/UI stack), so the concrete setup below is
written for `../optics`.

Contributors who change only Tessera do not need a local worktree; they follow
the canonical workflow in [Setup](setup.md).

## Why a Local Worktree

### The problem

A Tessera feature often needs a matching change in Optics. That collides with
how `main` is built:

1. **`main` pins a published release.** `Cargo.toml` depends on a tagged Optics
   Git source, and CI builds with `--locked`. Unpublished Optics changes are
   invisible to that build.
2. **Consuming local Optics needs a `[patch]`, and the patch must never land.**
   Redirecting the Optics crates to `../optics/crates/*` rewrites `Cargo.lock`
   with local paths. If either the patch or that lockfile reaches `main`, `main`
   stops building anywhere except your machine.
3. **Production links statically; iteration wants shared libraries.** `main`
   embeds `liboptics_*.a` archives, so every C or shader edit in Optics means a
   Rust relink. Linking `../optics/build` dynamically with an `rpath` lets a
   `meson compile` take effect immediately.
4. **Both graphs are needed at the same time.** You still have to verify,
   promote, and release from a canonical tree while local work is in flight.

### Why not something simpler

| Alternative | What goes wrong |
|-------------|-----------------|
| Commit the `[patch]` on a feature branch | `Cargo.toml` diverges between branches, and the patch rides along into squash merges and rebases |
| Toggle `.cargo/config.toml` in one checkout | Every toggle rewrites `Cargo.lock` and invalidates `target/`; a polluted lockfile is one `git add -A` away; canonical and patched builds can never run side by side |
| A second full clone | Works, but duplicates the object store, and `local`/`main` stop sharing refs, so squash-promotion and reset have to go through a remote |
| Environment variables only | Cargo cannot express a dependency `[patch]` through the environment |

### How the local worktree resolves it

A linked worktree shares one repository (objects, refs, hooks) but has its own
working directory, so each problem gets an isolated home:

| Problem | Resolution |
|---------|------------|
| Local Optics state must not reach `main` | The `[patch]` lives only in `tessera-local/.cargo/config.toml`, which is untracked; `Cargo.toml` is identical on both branches |
| Patched `Cargo.lock` must not be committed | Each worktree has its own working copy of `Cargo.lock`; the pre-commit hook refuses a staged lockfile in local mode |
| Static production vs. fast dynamic iteration | `OPTICS_DYNAMIC = "1"` is set only in the local worktree's Cargo config; `main` keeps the default `static` feature |
| Cache thrash between graphs | Each worktree keeps its own `target/` |
| Canonical tree always available | `../tessera` on `main` is never patched, so promotion and releases run there while `local` keeps working |
| Getting work from `local` to `main` | Shared refs make `git merge --squash dev` and `git reset --hard main` local operations |

## Architecture and Invariants

| Concern | Primary worktree (`main`) | Development worktree (`local`) |
|---------|---------------------------|------------------------------|
| Directory | `../tessera/` | `../tessera-local/` |
| Branch | `main` | `local` |
| `Cargo.toml` | Identical across both branches (`features = ["static"]` on native Optics deps) | Same |
| Rust bindings | Tagged Optics Git source | Sibling `../optics/crates/*` via `[patch]` |
| `Cargo.lock` | Canonical, tagged, committed | Worktree-local, never committed |
| Cargo config | `.cargo/config.toml` absent | Copied from [.cargo/optics-local.toml](../../.cargo/optics-local.toml) |
| Native linkage | Static `liboptics_*.a` archives (default `static` feature) | Shared `../optics/build/` via `[env] OPTICS_DYNAMIC = "1"` + `-rpath` |
| Target cache | Primary `target/` | Worktree-local `target/` |

### Core Invariants

1. **Identical Manifests, Worktree-Local Overrides**: `main` and `local` never
   diverge on `Cargo.toml` link settings. `Cargo.toml` enables
   `features = ["static"]` everywhere so canonical and production builds embed
   Optics archives by default; only `tessera-local`'s untracked
   `.cargo/config.toml` overrides the mode with `OPTICS_DYNAMIC = "1"`.
2. **Optics Upstream First**: `main` must depend solely on an immutable,
   publicly tagged Optics release — never on local or uncommitted Optics state.
3. **Always-Buildable Main (Atomic Promotion)**: Every commit on `main` must
   build independently with `cargo check --locked --workspace`. Feature code,
   the Optics tag bump in `Cargo.toml`, and the regenerated canonical
   `Cargo.lock` land together in one atomic squash commit.
4. **Target Directory Isolation**: Keep separate `target/` directories per
   worktree; do not share `CARGO_TARGET_DIR` across canonical and patched trees.
5. **Version Authority**: Internal workspace version bumps
   (`workspace.package.version`) and upstream Optics tag bumps are strictly
   governed by explicit user instruction. Tooling (`cargo run -p xtask -- optics --set <TAG>`)
   executes approved upgrades and never decides version policy.

## Workspace Setup

Place the repositories under a common parent directory:

```text
projects/
├── tessera/       # Primary worktree on main (canonical, static Optics)
├── tessera-local/   # Linked worktree on dev (local patch, dynamic Optics)
└── optics/        # Sibling Optics checkout
```

1. **Create the linked worktree** from `projects/tessera/`:
   ```bash
   git worktree add -b local ../tessera-local main
   ```
2. **Enable local Optics mode and hooks** inside `projects/tessera-local/`:
   ```bash
   cd ../tessera-local
   cp .cargo/optics-local.toml .cargo/config.toml
   git config core.hooksPath .githooks
   ```
   [.cargo/optics-local.toml](../../.cargo/optics-local.toml) redirects every
   `ming2k/optics` crate to `../optics/crates/*` and sets `[env] OPTICS_SOURCE_DIR`,
   `OPTICS_BUILD_DIR`, and `OPTICS_DYNAMIC = "1"`, overriding the workspace
   `static` feature so local builds discover
   `../optics/build/meson-uninstalled/*.pc` and inject `-Wl,-rpath`.
3. **Build Optics and resolve the local graph**:
   ```bash
   meson setup ../optics/build ../optics -Dtests=false -Dbuildtype=debugoptimized  # first time only
   meson compile -C ../optics/build
   cargo check -p tessera
   cargo tree -i optics-gfx   # confirm path points to ../optics/crates/optics-gfx
   ```

## Daily Development (`tessera-local`)

Use the same [session launchers](setup.md#session-builds) in either worktree.
In `tessera-local`, the Cargo patch selects the local Meson build, dynamic
Optics and `release-fast`. In the primary worktree the launchers download
and verify the locked release and build statically in `release`.

Run the following development commands inside `projects/tessera-local/`.

```bash
# Recompile Optics after C or shader edits (zero Rust relink when headers are unchanged):
meson compile -C ../optics/build

# Build and test Tessera against the shared libraries in ../optics/build:
cargo check -p tessera
cargo nextest run -p tessera

# After `../optics` bumps its workspace version ahead of `Cargo.toml`:
cargo update -p optics-build -p optics-gfx -p optics-gfx-sys -p optics-ui \
  -p optics-ui-sys

# Verify the production static closure inside dev on demand:
OPTICS_DYNAMIC=0 cargo build -p tessera
```

Do not run concurrent Meson/Ninja builds against `../optics/build` from
multiple terminals.

Leave the locally patched `Cargo.lock` unstaged when committing on `local`. Never
bypass the hook with `--no-verify` — [.githooks/pre-commit](../../.githooks/pre-commit)
is strictly read-only and refuses commits that stage `Cargo.lock` or
`.cargo/config.toml` so local overrides never pollute commits, rebases, or
squash merges.

## Feature-Level Atomic Promotion to `main`

`local` holds fine-grained WIP commits built against local Optics; `main` holds
curated, individually buildable atomic commits. Never fast-forward `main` onto
`local`.

### 1. Publish the Optics Tag First

In `projects/optics/` (only after explicit tag approval):

```bash
cd ../optics
git checkout main && git pull --ff-only
git tag -v vX.Y.Z || git tag -a vX.Y.Z -m "vX.Y.Z"
git push origin vX.Y.Z
meson compile -C build
```

### 2. Squash, Re-pin, Verify, and Commit on `main`

In `projects/tessera/`, keep the primary worktree free of the local patch.
After updating the tag, refresh Cargo.lock before using the locked
[session build environment](setup.md#session-builds).

```bash
cd ../tessera
git pull --ff-only

# Squash dev changes into the staging area (do not commit yet):
git merge --squash dev

# Move all Optics workspace tags and regenerate canonical Cargo.lock:
cargo run -p xtask -- optics --set vX.Y.Z
cargo metadata --format-version 1 >/dev/null

# Confirm remote Git resolution (no local ../optics paths):
cargo tree -i optics-gfx
cargo tree -i optics-ui

# Full locked verification against the pinned release:
./scripts/with-optics.sh cargo check --locked --workspace
./scripts/with-optics.sh cargo nextest run --locked --workspace
./scripts/run-drm-session.sh --build-only

# Single atomic promotion commit:
git commit -m "feat(<scope>): <summary>

Adopt Optics vX.Y.Z."
git push origin main
```

To test a promoted build in your live daily systemd session without modifying
`/usr`, run [scripts/use-systemd-session.sh](../../scripts/use-systemd-session.sh) (and
`--revert` when finished). For system installation, package from the install
manifest in [Build and Run](../how-to/build-and-run.md#install-manifest).

### 3. Reset `local` onto `main`

Because `local`'s changes now live inside the squash commit on `main`, reset
rather than rebase (`tessera-local/.cargo/config.toml` stays untouched):

```bash
cd ../tessera-local
git reset --hard main
cargo check -p tessera   # regenerates the local patched Cargo.lock
```

If `local` is tracked on a remote, update it with `git push --force-with-lease origin dev`.

## Workspace Release Tagging

When cutting a Tessera release (`vX.Y.Z`) on `main`:

```bash
cd ../tessera
# Update workspace.package.version in Cargo.toml and CHANGELOG.md, then:
./scripts/with-optics.sh cargo check --locked --workspace
git add Cargo.toml Cargo.lock CHANGELOG.md
git commit -m "chore(release): vX.Y.Z"
git tag -a vX.Y.Z -m "vX.Y.Z"
git push origin main --follow-tags
```

Then resynchronize `tessera-local` with `git reset --hard main && cargo check -p tessera`.

## Git Hook Guard and Maintenance

[.githooks/pre-commit](../../.githooks/pre-commit) is strictly read-only — it
never mutates the Git index — and switches behavior based on whether
`.cargo/config.toml` contains `[patch."https://github.com/ming2k/optics"]`:

- **Always**: refuses a staged `.cargo/config.toml`.
- **Local Optics mode (`tessera-local/`)**: refuses staged `Cargo.lock` changes
  and release-shaped version bumps in `Cargo.toml`.
- **Canonical mode (`tessera/`)**: validates `cargo metadata --locked` whenever
  `Cargo.toml` or `Cargo.lock` is staged.

### Rebasing Unpromoted `local` Work When `main` Advances

```bash
cd ../tessera && git pull --ff-only
cd ../tessera-local
git restore Cargo.lock
git rebase main
cargo check -p tessera
```

### Recovering Canonical State

If a worktree's `Cargo.lock` is accidentally polluted by local paths:

```bash
rm -f .cargo/config.toml
git restore Cargo.lock
cargo check --locked --workspace
```

## See Also

- [Setup](setup.md) — prerequisites, contributor vs dual-maintainer setup, and troubleshooting.
- [Build and Run](../how-to/build-and-run.md#install-manifest) — install manifest, system units, and release build contract.
