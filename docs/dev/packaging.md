# Distribution Packaging

Use this guide to build coordinated distribution packages from matching
Tessera and Tessera Portal source releases. Daily source-tree development does
not install Tessera; see [Setup](setup.md) instead.

## Dependency Contract

Tessera has two separate Optics dependency surfaces:

- `Cargo.lock` pins the Rust bindings to the Optics tag reported by
  `cargo run -p xtask -- optics --tag-only`.
- The native `optics-gfx`, `optics-ui`, and `optics-text` libraries are discovered through `pkg-config`. By default the
  workspace enables the `static` Cargo feature so release binaries embed
  `liboptics_*.a` and carry no runtime dependency on pre-1.0 Optics SONAMEs
  (Optics' default `default_library=both` install ships both `.a` and `.so`).
  Distributions that explicitly enforce shared linking against a packaged
  `optics` runtime can override the feature with `OPTICS_DYNAMIC=1`.
  `optics-text` arrives through `optics-ui`'s own `Requires`; Tessera links no
  `optics-window` library.

Every workspace crate declares `publish = false`: the distribution channel is
this source package, not crates.io, and an internal crate API is not a
supported registry surface. That declaration is also what makes a path
dependency an unambiguous source for the supply-chain policy in `deny.toml`.

A package build must not depend on an `../optics` checkout or enable
`.cargo/optics-local.toml`. Package the matching Optics release first and
verify the native development files before building Tessera:

```bash
pkg-config --modversion optics-gfx optics-ui optics-text optics-gfx-shaders
```

The command must report exactly the pinned release (`0.0.103` for this tree; the
tag is `v0.0.103`). Pre-1.0 the `-sys` crates
probe `pkg-config` with an exact version, and the SONAME carries the full
version, so a mismatched native release fails at build or load time rather than
reading a different descriptor layout. Distribution package names vary, so
express the dependency in terms of the shared libraries, headers, and `.pc`
files rather than copying files from an Optics build tree. (On Arch this is the separate `optics` package; see
[Arch Linux](#arch-linux).)

The remaining Tessera build dependencies include a C toolchain, `pkg-config`,
Wayland and its protocols, Vulkan, xkbcommon, libinput, libseat, `libpng16`,
`libturbojpeg`, `libwebp` (`libwebpdemux`), `librsvg-2.0` (>= 2.48), `cairo`,
and libclang for binding generation. The core runtime uses Linux PAM, logind,
and `brightnessctl` for authentication, sleep coordination, and backlight
dimming.

The compatible
[Tessera Portal source release](https://github.com/atrium-desktop/xdg-desktop-portal-atrium)
has its own `Cargo.lock` and additionally requires GTK 4.10, PipeWire/SPA,
Meson, and Ninja. Linux PAM development files are required only for the
optional unlock module. Its Portal-owned protocol projection has no Tessera
source dependency; the compositor remains a runtime provider for protocol 24
settings, capture, picking, and stream resources. The portal runtime requires
`xdg-desktop-portal`, WirePlumber, and `xdg-email`; install the GTK backend as
a fallback for interfaces Tessera does not implement.

## Reproducible Source Preparation

Keep each repository's committed `Cargo.lock`. Run source preparation once
from the Tessera root and once from the compatible Tessera Portal root. A
network-enabled phase may fetch each locked graph directly or vendor it for
an offline builder:

Prepare an Tessera release commit in canonical Optics mode. The local path
override must be absent, and the regenerated lockfile must resolve the full
remote dependency graph without modification:

```bash
test ! -e .cargo/config.toml
cargo generate-lockfile
cargo metadata --locked --format-version 1 > /dev/null
```

Do not tag a release until the same metadata command succeeds from a clean
source export. A lockfile produced with `.cargo/optics-local.toml` is local
worktree state because it omits the remote Optics source identities.

```bash
cargo vendor --locked vendor
```

Record Cargo's emitted source-replacement configuration in the corresponding
package build environment, include each `vendor/` tree in its prepared
source, and build with `--frozen --offline`. Do not rewrite the Optics or
Tessera Git dependencies to local paths in a distribution patch.

## Build

Build the core workspace from the Tessera source root:

```bash
cargo build --frozen --offline --release --workspace
```

Use `cargo build --locked --release --workspace` when the package builder is
allowed to use its pre-populated Cargo cache without a vendored source tree.

Build the matching Tessera Portal release through its production Meson
installer. Meson owns the configured executable paths and generated D-Bus
activation metadata:

```bash
meson setup build-package --buildtype=release --prefix=/usr -Dpam=false
meson compile -C build-package
```

Enable `-Dpam=true` only for a package variant that includes the optional PAM
module and declares the resulting GPL-3.0-only distribution license.

## Install Manifest

The canonical logical prefix is `/usr`. Stage files below `DESTDIR`; do not
run the built binaries, `systemctl`, `ldconfig`, or desktop database updates
inside the package build root.

| Source | Destination | Suggested component |
|--------|-------------|---------------------|
| `target/release/tessera` | `/usr/bin/tessera` | core |
| `target/release/tessera-idle` | `/usr/bin/tessera-idle` | core |
| `target/release/tessera-lock` | `/usr/bin/tessera-lock` | core |
| `target/release/tessera-settings` | `/usr/bin/tessera-settings` | core |
| `target/release/tessera-shell` | `/usr/bin/tessera-shell` | core |
| `target/release/tessera-mcp` | `/usr/bin/tessera-mcp` | agent integration |
| `target/release/tessera-networkd` | `/usr/bin/tessera-networkd` | core |
| `target/release/tessera-cast` | `/usr/bin/tessera-cast` | casting |
| `target/release/tessera-castd` | `/usr/bin/tessera-castd` | casting |
| `system/bin/tessera-session` | `/usr/bin/tessera-session` | core |
| `system/lib/systemd/user/tessera.service` | `/usr/lib/systemd/user/tessera.service` | core |
| `system/lib/systemd/user/tessera-shutdown.target` | `/usr/lib/systemd/user/tessera-shutdown.target` | core |
| `system/lib/systemd/system/user@.service.d/50-tessera-compositor-limits.conf` | `/usr/lib/systemd/system/user@.service.d/50-tessera-compositor-limits.conf` | core |
| `system/share/applications/com.hihusky.Tessera.Settings.desktop` | `/usr/share/applications/com.hihusky.Tessera.Settings.desktop` | core |
| `system/share/icons/hicolor/scalable/apps/com.hihusky.Tessera.Settings.svg` | `/usr/share/icons/hicolor/scalable/apps/com.hihusky.Tessera.Settings.svg` | core |
| `system/etc/pam.d/tessera-lock` | `/etc/pam.d/tessera-lock` | core |
| `LICENSE` | `/usr/share/licenses/tessera/LICENSE` | core |

`system/` mirrors the installed system: a file at `system/<path>` installs to
`/usr/<path>`, except `system/etc/<path>`, which installs to `/etc/<path>`. Files
under `system/bin/` are executable (`0755`); every other file is `0644`.
`cargo run -p xtask -- check-system-files` keeps this table, the tree, and every
`system/` path quoted in the documentation in agreement.

`tessera-shell` is the desktop shell process (ADR-0297). The compositor
starts it as a trusted sibling with a private Wayland endpoint and restarts it
when it exits; it must be installed beside `tessera`. Without it the session
runs, but ordinary shell surfaces such as notification toasts are absent.

`tessera-networkd` is the out-of-process station-network service (ADR-0242)
and `tessera-castd` is the out-of-process casting service (ADR-0188,
ADR-0192). Both must be installed beside `tessera`: the compositor locates
them as trusted siblings, verifies ownership and mode, and supervises them.
Without them the Control Center reports the network or cast service as
unavailable rather than fabricating state (ADR-0190). `tessera-cast` is the
same package's operator CLI; the compositor never links it.

The Portal package installs from the
[xdg-desktop-portal-atrium repository](https://github.com/atrium-desktop/xdg-desktop-portal-atrium);
these source paths are relative to that repository, not to this one:

| Source (portal repository) | Destination |
|--------|-------------|
| Meson portal executable | `/usr/libexec/xdg-desktop-portal-atrium` by default |
| Meson FileChooser executable | `/usr/libexec/atrium-portal-prompter` by default |
| Generated D-Bus service | `/usr/share/dbus-1/services/org.freedesktop.impl.portal.desktop.atrium.service` |
| Portal-provided `atrium.portal` | `/usr/share/xdg-desktop-portal/portals/atrium.portal` |
| Portal-provided `atrium-portals.conf` | `/usr/share/xdg-desktop-portal/atrium-portals.conf` |
| `LICENSE` | `/usr/share/licenses/xdg-desktop-portal-atrium/LICENSE` |

`cargo run -p xtask -- check-install-manifest` checks this table, the
installer's `BINARIES` list, and the workspace's binary targets against each
other, so a new supervised sibling cannot be shipped by one and forgotten by
the other.

The `lock-preview` and `settings-preview` contributor tools are Cargo examples
(ADR-0278): release builds never produce them and they never appear in
`target/release/`, so there is nothing to exclude. Keep the explicit
`target/release/tessera-lock` install entry above; do not replace it with an
`tessera-*` wildcard.

The bundled Tessera cursor theme is embedded into the `tessera` binary at
build time: `crates/tessera-assets/build.rs` reads `assets/cursors/` and
emits generated Rust source, so no cursor files are installed. The SVG art is
original and MIT-licensed in-tree, so the shipped binary is MIT through and
through and no third-party license staging is required for it.

Each independently installable package also carries the project `LICENSE`
under its own `/usr/share/licenses/<package>/` directory.

For example, a simple package recipe can stage binaries with:

```bash
package_root=${DESTDIR:?set DESTDIR to the package staging root}
install -Dm0755 target/release/tessera \
  "$package_root/usr/bin/tessera"
install -Dm0755 target/release/tessera-idle \
  "$package_root/usr/bin/tessera-idle"
install -Dm0755 target/release/tessera-lock \
  "$package_root/usr/bin/tessera-lock"
install -Dm0755 target/release/tessera-mcp \
  "$package_root/usr/bin/tessera-mcp"
install -Dm0755 target/release/tessera-settings \
  "$package_root/usr/bin/tessera-settings"
install -Dm0755 target/release/tessera-shell \
  "$package_root/usr/bin/tessera-shell"
install -Dm0755 target/release/tessera-networkd \
  "$package_root/usr/bin/tessera-networkd"
install -Dm0755 target/release/tessera-cast \
  "$package_root/usr/bin/tessera-cast"
install -Dm0755 target/release/tessera-castd \
  "$package_root/usr/bin/tessera-castd"
```

Stage the portal executable and all portal-owned data files from the separate
Tessera Portal build root using the same `package_root` destination.

Install the data files according to the table using mode `0644`.
The PAM profile lives under `/etc`, outside the logical `/usr` prefix. A
distribution may replace its `login` includes with the distribution's
canonical authentication and account stacks, but it must keep both service
classes: `tessera-lock` calls PAM authentication followed by account
management. Omitting or misnaming this profile leaves a securely locked
session unable to authenticate.

`xdg-desktop-portal-atrium` is a separate source and runtime component. Its
package owns the private executable, the generated D-Bus activation file,
the `.portal` metadata, and the backend-selection file. The core package must not own those
files or require the portal frontend and PipeWire solely for this backend.
The core package continues to own `/etc/pam.d/tessera-lock`; its optional
`pam_sigil.so` line is safe whether sigil is present or absent.

Vault auto-unlock is provided by `sigil` (`pam_sigil.so`, ADR-0001 / portal ADR-0020).
The supplied `tessera-lock` profile loads it as `optional`, so the module never
becomes the screen authenticator. A distribution that enables login-time
vault auto-unlock must add the same optional line after its primary login
authentication stack through the distribution's normal PAM integration
mechanism; do not replace or take ownership of another package's login
profile.

The supplied systemd user service executes `tessera` from `/usr/bin`; the
Portal's Meson build generates its D-Bus activation file from the configured
`libexecdir`. A distribution using another logical prefix must configure both
packages consistently; changing only a binary destination creates broken
activation.

The core package also owns one **system** drop-in,
`user@.service.d/50-tessera-compositor-limits.conf`, which raises
`RLIMIT_RTPRIO` / `RLIMIT_NICE` / `RLIMIT_MEMLOCK` for the systemd user manager
(ADR-0280). It is not optional decoration: a per-unit limit on
`tessera.service` cannot exceed the user manager's hard limits, so without this
drop-in every user session inherits the PAM defaults and the compositor's frame
loop runs at normal priority. Because it belongs to a system unit, installing
it requires a `systemctl daemon-reload` and affects sessions started
afterwards; a session already running keeps the limits it was created with.

## Package Integration

Use package-manager hooks or distribution triggers, not the package build
phase, to:

- reload the systemd user-unit catalog when required by the distribution;
- refresh the desktop application and icon caches;
- refresh the dynamic-loader cache for Optics shared libraries; and
- restart an existing desktop portal session after an upgrade when required.

On Arch the packages that own these caches and catalogs already provide the
appropriate `libalpm` hooks. Do not invoke `systemctl --user` from a package
install script: the transaction does not run inside every affected user's
session.

The user service delegates the cgroup controllers required by Interaction Domain
sandboxing. Keep its `Delegate=cpu memory pids` and session-target ordering
unless the distribution supplies an equivalent unit.

## Validation

Test the completed packages in a clean environment rather than running out of
`target/release`:

```bash
systemd-analyze --user verify tessera.service tessera-shutdown.target
systemd-analyze verify /usr/lib/systemd/system/user@.service.d/50-tessera-compositor-limits.conf
pkg-config --modversion optics-gfx optics-ui optics-text optics-gfx-shaders
test -x /usr/bin/tessera-idle
test -x /usr/bin/tessera-lock
test -x /usr/bin/tessera-settings
test -x /usr/bin/tessera-shell
test -x /usr/bin/tessera-networkd
test -x /usr/bin/tessera-castd
test -x /usr/bin/tessera-cast
desktop-file-validate /usr/share/applications/com.hihusky.Tessera.Settings.desktop
test -r /etc/pam.d/tessera-lock
systemctl daemon-reload
systemctl --user daemon-reload
systemctl --user start tessera.service
# The frame loop must report the delegated limits, not the PAM defaults.
grep -E 'Max realtime priority|Max nice priority|Max locked memory' \
  "/proc/$(pgrep -x tessera)/limits"
```

Confirm the last command reports `Max realtime priority 50`, `Max nice priority
35` (the `RLIMIT_NICE` encoding of nice `-15`) and `Max locked memory
unlimited` rather than `0`, `0` and `8388608`, and that the compositor log
carries no `sched: the kernel denies the frame-loop privileges` line. A
mismatch means the drop-in was not installed before this session started
(ADR-0280).

Confirm that Settings (`tessera-settings power`) opens writable — not
read-only — and persists an idle policy, `Super+L` authenticates through the
installed PAM stack, `xdg-desktop-portal-atrium` activates through D-Bus, the
preferred portal configuration is selected for a Tessera session, and
`tessera window` reaches the compositor. Run the Interaction Domain sandbox test through the packaged service
topology as described in the
[testing standards](standards/testing.md#kernel-level-sandbox-tests).

## Distribution recipes

The sections above are distribution-neutral. The recipes below specialize them
to a specific distribution. Each recipe consumes the same source-preparation,
build, install-manifest, and validation contract; only the dependency names,
package format, and integration hooks change.

- [Arch Linux](#arch-linux) — separate `optics`, `tessera`, and
  `xdg-desktop-portal-atrium` source packages.

### Arch Linux

Tessera on Arch uses three installable packages from three source repositories.
Package Optics first, then package the explicitly compatible Tessera and Tessera
Portal tags independently.

Replace `<TESSERA_VERSION>` and `<PORTAL_VERSION>` below with the release
versions being packaged. The Optics pin is fixed by this tree: `v0.0.103`.

| Package | Provides | Built by |
|---------|----------|----------|
| `optics` | `liboptics_gfx.so`, `liboptics_ui.so`, `liboptics_text.so`, headers, `optics-gfx.pc` … `optics-text.pc`, the `optics-gfx-shaders` contract module, and the `optics-sc` shader tool | Meson/Ninja from the `ming2k/optics` `v0.0.103` tag |
| `tessera` | Compositor, CLI and agent integration binaries, systemd user unit, and cursor license disclosure | Cargo from the `atrium-desktop/tessera` `v<TESSERA_VERSION>` tag |
| `xdg-desktop-portal-atrium` | Private portal backend plus its D-Bus activation, `.portal`, backend-selection files, and PAM helper | Cargo from the `atrium-desktop/xdg-desktop-portal-atrium` `v<PORTAL_VERSION>` tag |

Each repository's CI validates its own dependency surface; the
`makedepends`/`depends` lists below are their Arch equivalents.

#### `optics` PKGBUILD

```bash
# Maintainer: <you>
pkgname=optics
pkgver='0.0.103'
pkgrel=1
pkgdesc='Vulkan-first rendering stack: optics-gfx, optics-ui, optics-text'
arch=(x86_64)
url='https://github.com/ming2k/optics'
license=(MIT)
depends=(glibc vulkan-icd-loader wayland libxkbcommon pipewire libinput
         seatd freetype2 harfbuzz fontconfig fribidi)
optdepends=('shader-slang: compile shaders with optics-sc'
            'spirv-tools: validate shader artifacts with optics-sc')
makedepends=(meson ninja pkgconf gcc shader-slang spirv-tools clang
             vulkan-headers wayland-protocols systemd-libs glfw-x11)
source=("$url/archive/refs/tags/v$pkgver.tar.gz")
sha256sums=('SKIP')   # replace with the real release-tarball checksum

build() {
  meson setup build "$pkgname-$pkgver" \
    -Dexamples=false -Dtests=false --buildtype=release
  meson compile -C build
}

package() {
  DESTDIR="$pkgdir" meson install -C build
}
```

`meson install` lays the libraries, headers, `.pc` files, the shader contract
module, and `optics-sc` under `/usr`, so
`pkg-config --modversion optics-gfx optics-ui optics-text optics-gfx-shaders`
resolves after the package is installed.

#### `tessera` PKGBUILD

```bash
# Maintainer: <you>
pkgbase=tessera
pkgname=tessera
pkgver='<TESSERA_VERSION>'
_portalver='<PORTAL_VERSION>'
pkgrel=1
arch=(x86_64)
url='https://github.com/atrium-desktop/tessera'
makedepends=(rust pkgconf clang wayland wayland-protocols optics shader-slang spirv-tools)
source=("$url/archive/refs/tags/v$pkgver.tar.gz")
sha256sums=('SKIP')   # replace with the real release-tarball checksum

build() {
  cd "$pkgbase-$pkgver"
  # Hard contract from the dependency section: Optics native libs and the
  # shader contract/tool must be present; the native crates compile shaders in
  # their build scripts.
  pkg-config --modversion optics-gfx optics-ui optics-text optics-gfx-shaders
  cargo build --locked --release --workspace
}

package() {
  pkgdesc='Wayland compositor and desktop shell'
  # Project code and the embedded Tessera cursor art are all MIT.
  license=(MIT)
  depends=(optics vulkan-icd-loader wayland libxkbcommon libinput seatd
           libpng libjpeg-turbo libwebp librsvg cairo
           systemd-libs dbus pam brightnessctl)
  optdepends=(
    "xdg-desktop-portal-atrium=$_portalver: screenshots and screen sharing through xdg-desktop-portal"
    'vulkan-mesa-layers: validation and layers for development'
  )

  cd "$pkgbase-$pkgver"
  local dest="$pkgdir/usr"

  install -Dm0755 target/release/tessera          "$dest/bin/tessera"
  install -Dm0755 target/release/tessera-idle     "$dest/bin/tessera-idle"
  install -Dm0755 target/release/tessera-lock     "$dest/bin/tessera-lock"
  install -Dm0755 target/release/tessera-settings "$dest/bin/tessera-settings"
  install -Dm0755 target/release/tessera-shell    "$dest/bin/tessera-shell"
  install -Dm0755 target/release/tessera-mcp "$dest/bin/tessera-mcp"
  install -Dm0755 target/release/tessera-networkd "$dest/bin/tessera-networkd"
  install -Dm0755 target/release/tessera-cast "$dest/bin/tessera-cast"
  install -Dm0755 target/release/tessera-castd "$dest/bin/tessera-castd"

  # system/ mirrors the installed tree; see the Install Manifest.
  install -Dm0755 system/bin/tessera-session "$dest/bin/tessera-session"
  install -Dm0644 -t "$dest/lib/systemd/user" system/lib/systemd/user/*
  # The scheduled-execution delegation lives on the *user manager*, not on the
  # compositor's own unit (ADR-0280).
  install -Dm0644 system/lib/systemd/system/user@.service.d/50-tessera-compositor-limits.conf \
    "$dest/lib/systemd/system/user@.service.d/50-tessera-compositor-limits.conf"
  install -Dm0644 -t "$dest/share/applications" system/share/applications/*
  install -Dm0644 -t "$dest/share/icons/hicolor/scalable/apps" \
    system/share/icons/hicolor/scalable/apps/*
  install -Dm0644 system/etc/pam.d/tessera-lock "$pkgdir/etc/pam.d/tessera-lock"

  install -Dm0644 LICENSE \
    "$pkgdir/usr/share/licenses/tessera/LICENSE"
}
```

#### `xdg-desktop-portal-atrium` PKGBUILD

```bash
# Maintainer: <you>
pkgname=xdg-desktop-portal-atrium
pkgver='<PORTAL_VERSION>'
_tesseraver='<TESSERA_VERSION>'
pkgrel=1
pkgdesc='xdg-desktop-portal backend for the Tessera compositor'
arch=(x86_64)
url='https://github.com/atrium-desktop/xdg-desktop-portal-atrium'
license=(MIT GPL-3.0-only)
depends=("tessera=$_tesseraver" gtk4 pam pipewire wireplumber xdg-desktop-portal xdg-email)
makedepends=(rust meson ninja pkgconf clang pipewire pam)
optdepends=(
  'xdg-desktop-portal-gtk: fallback for portal interfaces Tessera does not implement'
)
source=("$url/archive/refs/tags/v$pkgver.tar.gz")
sha256sums=('SKIP')   # replace with the real release-tarball checksum

build() {
  cd "$pkgname-$pkgver"
  meson setup build --buildtype=release --prefix=/usr -Dpam=true
  meson compile -C build
}

package() {
  cd "$pkgname-$pkgver"
  local dest="$pkgdir/usr"

  DESTDIR="$pkgdir" meson install -C build
  install -Dm0644 LICENSE \
    "$dest/share/licenses/xdg-desktop-portal-atrium/LICENSE"
}
```

#### Recipe notes

- **Optics first.** `tessera` declares `optics` in both `makedepends` and
  `depends`; never build Tessera against an in-tree Optics checkout.
- **Locked Cargo.** `cargo build --locked` honors the committed `Cargo.lock`.
  For a fully offline build (e.g. an air-gapped build server), vendor in
  `prepare()` instead: `cargo vendor --locked vendor`, then build with
  `--frozen --offline` and include `vendor/` in `source=`.
- **The package boundary is intentional.** `tessera` works without the portal
  package. The separate `xdg-desktop-portal-atrium` PKGBUILD depends on the
  exact compatible core package declared by the Portal release because its
  scoped IPC protocol and compositor mechanisms move in lockstep.
- **`/usr` prefix is fixed.** The systemd unit runs `/usr/bin/tessera`; the
  generated D-Bus service uses Meson's configured portal `libexecdir`. Keep
  both destinations synchronized when changing the prefix.
- **Keep `Delegate=cpu memory pids`** in `tessera.service`; Interaction Domain sandboxing
  depends on it.
- **Use distribution hooks.** The packages that own systemd, desktop, icon,
  and loader catalogs provide the standard `libalpm` hooks. Do not place
  `systemctl --user` calls in the PKGBUILD or an install script.
- **Validate** with the commands in [Validation](#validation) after
  installing, and run `makepkg --printsrcinfo > .SRCINFO` before publishing to
  the AUR.
