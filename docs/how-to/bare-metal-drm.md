# How to Run tessera on Bare Metal (DRM/KMS)

The DRM/KMS backend drives display hardware directly from a TTY, with no
host session. The nested backend stays the development default; this guide
is the bare-metal bring-up and smoke checklist.

## Prerequisites

- A seat manager: `seatd` running (or `logind`), and your user in the
  `seat` group. Verify with `seatd-launch true` or `loginctl seat-status`.
- KMS permissions: your user can open `/dev/dri/cardN` through the seat
  manager (no root needed when the seat manager works).
- Optics `v0.0.117` native libraries installed and visible to
  `pkg-config`.
- For hardware GPU preemption (`VK_QUEUE_GLOBAL_PRIORITY_HIGH`/`REALTIME`) and
  bounded CPU realtime (`SCHED_RR`) under 3D or compile load, install the
  systemd scheduling/memory drop-ins and narrow `cap_sys_nice+ep` file
  capabilities as documented in the [Install Manifest](build-and-run.md#install-manifest).
  Both `tessera` and `tessera-shell` permanently drop all capabilities
  immediately after initialization.

## Build

Build the release binary before leaving the graphical session:

```bash
cargo build --locked --release --workspace --bins
```

## Start

Switch to a free TTY (`Ctrl+Alt+F3`), log in as the normal user, change to the
repository root, and run the prebuilt compositor:

```bash
TESSERA_BACKEND=drm RUST_LOG=info target/release/tessera
```

`TESSERA_DRM_DEVICE=/dev/dri/card1` selects the KMS GPU when there is more than
one. By default the Vulkan renderer uses the same physical GPU; set
`TESSERA_RENDER_DEVICE` to drive rendering on a separate GPU with explicit
cross-device copies for multi-GPU scanout (ADR-0276). The log shows the DRM
identities along with the seat, connector, and modifier choices. Prebuilding
keeps compiler latency and failures outside the hardware session.

Use the packaged `tessera.service` instead of the direct binary when testing
Interaction Domain application launch. The service delegates the cgroup controllers that
mandatory memory, process, CPU, freeze, and revoke boundaries require. It
also binds to `graphical-session.target`, so session services such as
xdg-desktop-portal start and stop with the compositor. The unit uses
`Type=notify`: the compositor reports readiness once the session environment
is exported and the Wayland socket listens, so `--wait` and ordered units
cannot race startup.

```bash
systemctl --user start --wait tessera.service
```

For a complete login session — from a greeter or straight from the TTY —
start the compositor through the `tessera-session` wrapper instead. It imports
the login environment into the systemd user manager, starts `tessera.service`,
waits for the compositor to exit, then stops `graphical-session.target`
through `tessera-shutdown.target` and unsets the session environment.

## Session environment

At startup the compositor sets `WAYLAND_DISPLAY`, `XDG_SESSION_TYPE=wayland`,
and `XDG_CURRENT_DESKTOP=tessera`, then exports them to the D-Bus activation
environment and the systemd --user manager with
`dbus-update-activation-environment --systemd`. Services activated later —
xdg-desktop-portal, `flatpak-spawn` helpers — inherit this environment, so
portal requests and Flatpak applications work no matter how the application
was launched. A missing or failing `dbus-update-activation-environment` only
logs a warning; directly launched clients still inherit the environment from
the compositor process.

## Configure displays

Run `tessera-settings display` (or open Settings from the Control Center's ⚙
button) to:

1. Select a connected monitor from the tiles at the top of the page. While a
   monitor has unapplied changes, the other tiles stay locked until you apply
   or revert them.
2. Choose **Extend desktop** or **Mirror another display** (ADR-0243). A mirror
   follows the source's mode, scale, position, and workspaces; choose its
   source from the other extended displays.
3. For an extended display, choose one of its advertised resolution and
   refresh-rate modes.
4. Keep the automatically detected logical scale, or override it when the
   physical-size metadata is wrong or a different UI size is preferred.
5. To make a different display primary, turn on **Make Primary**.
6. Place an extended display relative to the primary display, or enter custom
   logical X and Y coordinates.
7. Select **Apply** in the bar that appears at the bottom of the page, or
   **Revert** to discard the changes.

With the default `[display] topology = "mirror"`, every external display
mirrors the primary panel. `topology = "auto"` mirrors a smaller external
display and extends a larger one. The resolved role
is shown in Settings and in `tessera display`; applying it writes an explicit
role so later hotplugs keep the user's choice.

The change is written atomically to `~/.config/tessera/config.toml`. Direct DRM
sessions apply it after the current page flip retires. In a nested session the
card is read-only because the outer compositor owns the physical monitors.
Run `tessera display` to inspect exact connector names, advertised modes,
and the effective scale. The DRM startup log includes the validated physical
size, calculated PPI, output kind, automatic scale, and the assigned primary,
cursor, and available overlay plane counts. Direct scanout, overlay offload,
and video underlay are all enabled by default under `TESSERA_PRESENTATION_MODE=auto`
([ADR-0291](../adr/0291-unified-per-output-plane-assignment-and-default-bypass.md));
set `TESSERA_PRESENTATION_MODE=composite` to force GPU composition for
diagnostics. Follow
[How to Validate KMS Overlay Offload](kms-overlay-validation.md) for the
full scenario matrix, persistent log paths, and rejection-label triage:

```bash
TESSERA_BACKEND=drm RUST_LOG=debug \
  target/release-fast/tessera
```

Use the [Rendering and KMS Plane Reference](../reference/rendering.md) to
interpret eligibility failures and rejection labels.

## Smoke checklist

First bare-metal run, in order:

1. **Lights up.** The mode is set on the first usable connector and the
   shell chrome appears. Watch for `EINVAL` on the first atomic commit —
   a modifier or format mismatch is logged with the plane/CRTC details.
2. **Presentation paths.** Open one opaque, full-output dma-buf client and
   hide compositor chrome. Confirm `direct scanout active` appears once. Open
   the window switcher (the default binding is `Super+Tab`) and confirm
   `compositor reclaimed the primary plane` appears while the live switcher is
   visible. Commit a different selection and confirm the new window receives
   focus only when the switcher closes.
3. **Input under load.** Wiggle the mouse continuously from the first
   frame; the compositor must keep pacing frames (60 Hz) and must not
   exit. This exercises the flip-wait deadline loop.
4. **Clients.** Launch a terminal from Pivot (`Super+Space`) and
   confirm keyboard focus, typing, and window move (`Super+drag`).
5. **GPU clients.** Run `wayland-info` and confirm
   `zwp_linux_dmabuf_v1` is version 4 with a main device. Launch an OpenGL
   application and confirm its renderer names the physical GPU rather than
   `llvmpipe`.
6. **VT switch.** `Ctrl+Alt+F2` away, then back (`Ctrl+Alt+F3` returns to
   tessera — the compositor forwards these keys to libseat itself). The session
   resumes with a fresh modeset; at most one skipped frame is logged at
   warn level.
7. **Hotplug.** Unplug and replug the monitor (or dock). The display set
   is reprobed, the surface recreated if the modifier set changed, and
   workspaces return to their home connector (ADR-0025).
8. **Session lock.** Lock, confirm the screen shows only the lock client,
   and unlock. While locked, native `tessera` management commands are refused.
9. **Screenshot.** `tessera display capture /tmp/tty.png` produces a PNG of the
   desktop (also exercises the CPU readback path).

## Stop

Request a graceful compositor shutdown with one of these methods:

- Run `tessera quit` from a terminal inside tessera.
- Press `Super+Ctrl+Q` or the alternate `Super+Shift+Return` binding.

The compositor disables its outputs, releases the seat and DRM device, and
returns to the TTY. Switch back to the original graphical VT afterward.

## If it fails

- `seat: waiting for seat to become active` — you are on the wrong VT or
  the seat manager is not running; switch VT or start `seatd`.
- Immediate exit after the first frame — report the log; the flip-wait
  path is the first suspect.
- Black screen with a running log — check the modifier intersection in the
  log; set `TESSERA_DRM_DEVICE` to the other card on hybrid-GPU machines.
- `cannot create a Vulkan renderer for KMS device` — the selected card has no
  matching Vulkan physical device that satisfies gfx. Install the Vulkan ICD
  for that GPU or select the card backed by the available ICD.
- An OpenGL application reports `llvmpipe` — check linux-dmabuf v4 feedback
  and the Flatpak or sandbox's `/dev/dri` access before changing the
  application's graphics API.

### Investigate a compositor killed by signal 9

Check `journalctl --user -b -u tessera.service`, `journalctl -b -k` and
`journalctl -b -u systemd-oomd` at the same timestamp. A frame deadline
warning measures elapsed time. The Linux realtime limit measures continuous
realtime CPU execution. A slow frame alone cannot establish which signal
ended the session or who sent it.

For a live reproduction, use a separate VT or SSH session as the desktop
user. With Linux perf and permission to trace the kernel, run from the repo
root before reproducing the stall.

```sh
pid=$(systemctl --user show -p MainPID --value tessera.service)
umask 077
sudo scripts/trace-frame-signals.sh "$pid" 300 >frame-signals.log
```

The five-minute capture selects SIGXCPU and SIGKILL generated for that main
thread. Compare the event context and kernel call chain with the journal.
A userspace kill syscall points to the sending task. For kernel-generated
signals, inspect the stack for CPU timer or OOM paths before attributing
the signal to the task shown in the header. Signals targeting other threads
are outside this filter. Start a new capture after a restart with the new PID.
