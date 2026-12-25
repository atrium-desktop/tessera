---
id: ADR-0311
title: "Functional data/ tree, crate-owned embedded assets, and declarative DESTDIR staging"
status: accepted
date: 2026-12-15
scope: data, assets, xtask, packaging, ci
superseded_by: null
negative_knowledge: true
---

# ADR-0311: Functional data/ tree, crate-owned embedded assets, and declarative DESTDIR staging

- Status: Accepted
- Date: 2026-12-15
- Deciders: Tessera Maintainers
- Consulted: `data/manifest.toml`, `docs/how-to/build-and-run.md`, `xtask`, CI
- Supersedes: [ADR-0241](0241-system-mirrors-the-install-prefix.md)
- Amends: [ADR-0069](0069-documentation-owned-installation-and-throwaway-development-staging.md)
- Amended by: [ADR-0338](0338-optional-miracast-module.md) — `casting` is an opt-in install component; default staging installs `core` and `agent`.
- Amended by: [ADR-0349](0349-modular-shell-chrome-crates-and-component-previews.md) — bundled shell icons move to `crates/tessera-shell-catalog/assets/icons/`.

---

## Context and Problem Statement

[ADR-0241](0241-system-mirrors-the-install-prefix.md) replaced `contrib/` with a
prefix-mirrored `system/` directory and checked it against the hand-written
Markdown table in `docs/how-to/build-and-run.md`. In practice, three structural
gaps remained compared to standard Linux desktop packaging practice:

1. **Ambiguous root naming and split ownership.** `system/` collided with both
   OS-backend source naming (`tessera-network-system`) and systemd unit scope
   (`system/lib/systemd/system/` and `system/lib/systemd/user/`). Meanwhile,
   the reason `data/` was previously rejected — synonymy with a root `assets/`
   directory — existed only because crate-embedded assets and test/example media
   were lumped together at the repository root instead of living with their
   owners.
2. **Hardcoded `/usr` inside shipped units.** Although ADR-0241 rejected
   `system/usr/` to preserve `--prefix=/usr/local` relocatability,
   `tessera.service` still hardcoded `ExecStart=/usr/bin/tessera`, silently
   breaking non-`/usr` prefixes and store-based distributions (e.g. NixOS).
3. **No machine-executable `DESTDIR` staging entry point.** While
   [ADR-0069](0069-documentation-owned-installation-and-throwaway-development-staging.md)
   rightly removed the old `scripts/install.sh` that wrote into `~/.local` and
   mixed build logic with installs, leaving only a Markdown table forced every
   downstream packager to transcribe `install -Dm...` lines by hand and kept
   binary and data verification split across two separate `xtask` gates.

## Decision Drivers

- Align root layout with established Linux desktop conventions (`data/`).
- Keep embedded binary assets owned by the crate that compiles them in, with no
  cross-crate `../../../assets/` traversal.
- Make `--prefix`, `--bindir`, `--datadir`, `--sysconfdir`, and systemd unit
  directories genuinely configurable via `.in` templates.
- Provide a single machine-readable install manifest and a fail-closed
  `DESTDIR`-only staging interface that never touches host `/` or `~/.local`.

## Decision Outcome

1. **Crate-owned embedded assets and fixture placement replace root `assets/`.**
   - Bundled cursor SVG themes live under `crates/tessera-assets/assets/cursors/`.
   - Bundled shell icons live under `crates/tessera-shell/assets/icons/`.
   - The default fallback wallpaper lives under
     `crates/tessera-wallpaper/assets/procedural-generation.png` and is exported
     once as `tessera_wallpaper::DEFAULT_WALLPAPER_BYTES`.
   - Local developer VRM debug drop-ins live under
     `crates/tessera-avatar/assets/debug/`.
   - The Alpine parallax example planes live beside their example config under
     `docs/examples/parallax-wallpaper/layers/`, and the sample test video lives
     under `tests/fixtures/wallpapers/wallpaper.mp4`.
2. **Functional `data/` replaces prefix-mirrored `system/`.**
   Installable non-binary artifacts live in functional directories under `data/`:
   `data/bin/`, `data/systemd/{user,system}/`, `data/pam/`,
   `data/applications/`, and `data/icons/`.
3. **Templates parameterize installed paths.**
   Files containing installed paths use the `.in` suffix and `@var@`
   placeholders (`@bindir@`, `@datadir@`, `@sysconfdir@`,
   `@systemduserunitdir@`, `@systemdsystemunitdir@`, `@prefix@`). In particular,
   `data/systemd/user/tessera.service.in` declares `ExecStart=@bindir@/tessera`.
4. **`data/manifest.toml` is the single source of truth.**
   It declares every shipped `[[binary]]` and `[[file]]` with destination
   template, POSIX mode (`0755` or `0644`), component (`core`, `agent`,
   `casting`), and `template` flag.
5. **Fail-closed `DESTDIR`-only staging via `xtask install` and thin root `Makefile`.**
   - `cargo run --locked -p xtask -- install --destdir <DIR> [OPTIONS]` and
     `make install DESTDIR=<DIR> [PREFIX=/usr] [SYSCONFDIR=/etc] ...` stage
     already-built artifacts into `DESTDIR` without compiling implicitly.
   - `DESTDIR` is mandatory and may never be empty or `/`; host `/` and
     `~/.local` are never written, preserving ADR-0069's isolation guarantee.
   - `make install-data DESTDIR=<DIR>` / `--data-only` stages non-binary data
     and renders templates for throwaway XDG staging and CI verification.
6. **Unified `xtask check-install-manifest` gate replaces `check-system-files`.**
   One gate enforces workspace binary parity, `data/` tree completeness, on-disk
   file modes, `.in` template expansion under `/usr` and `/usr/local`, absence
   of hardcoded `ExecStart=/usr/bin/tessera`, 1:1 agreement with the Install
   Manifest table in `docs/how-to/build-and-run.md`, and living Markdown path
   resolution (including rejecting retired `system/` and root `assets/` paths).

### Invariants & Behavioral Boundaries

- `[INV-ARCH-182] Single Declarative Install Contract`: Every shipped binary
  and every file under `data/` (except `data/manifest.toml`) is declared once in
  `data/manifest.toml`, agrees with `docs/how-to/build-and-run.md` and desktop
  entry metadata (`Exec`/`TryExec`/`Icon`/`StartupWMClass`), and is enforced
  fail-closed by `cargo run -p xtask -- check-install-manifest`.
- `[INV-ARCH-183] Relocatable Templates and DESTDIR Isolation`: Shipped units
  never hardcode `/usr/bin/tessera`; `xtask install` and `Makefile` refuse to
  run without an explicit non-root `DESTDIR`, refuse host `/` and `~/.local`,
  and stage files atomically without following target symlinks.

## Rejected Alternatives & Negative Knowledge

- **Keep `system/` and rename only to `prefix/` or `packaging/sysroot/`.**
  Leaves the `/usr` vs `/etc` special-case mapping baked into the source tree,
  keeps `assets/` mixed at the repository root, and still forces packagers to
  transcribe Markdown tables by hand.
- **Mirror absolute paths (`rootfs/usr/...` and `rootfs/etc/...`).**
  Hardcodes `/usr` into the source layout and complicates `--prefix=/usr/local`
  or custom distro unit directories.
- **Allow `make install` without `DESTDIR` to install into `/usr/local` or `~/.local`.**
  Reintroduces the host-pollution and stale-metadata leakage rejected by
  [ADR-0069](0069-documentation-owned-installation-and-throwaway-development-staging.md).

## Consequences

### Positive

- Downstream packagers stage full or per-component builds with a single standard
  `make install DESTDIR="$pkgdir" PREFIX=/usr SYSCONFDIR=/etc` call.
- Non-`/usr` prefixes render `tessera.service` with the matching `ExecStart`.
- Root layout is unambiguous: `crates/`, `data/`, `docs/`, `scripts/`, `tests/`,
  `xtask/`, and `Makefile`.
- Embedded binary assets live inside the crates that own them.

### Negative / Trade-offs

- Breaking for external packaging recipes that copied paths directly from
  `system/`.
- Adding a new shipped file requires adding its row to both `data/manifest.toml`
  and `docs/how-to/build-and-run.md` (drift is caught immediately in CI).
