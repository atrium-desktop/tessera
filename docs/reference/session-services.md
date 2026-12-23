# Session Service Commands

`tessera` supervises `tessera-shell`, `tessera-idle`, `tessera-networkd`,
`tessera-bluetoothd`, and (when built with `--features miracast`, [ADR-0338](../adr/0338-optional-miracast-module.md))
`tessera-castd`; `tessera-idle` starts `tessera-lock`. Installed session binaries must be
siblings of `tessera`: the compositor resolves each one next to its own
executable, verifies ownership and mode, and refuses a replacement found on
`PATH`. A missing sibling is reported as an unavailable service rather than
silently substituted.

## Lock Screen

| Command or option | Result |
|-------------------|--------|
| `tessera-lock` | Lock the Wayland session connected by `WAYLAND_DISPLAY`. |
| `tessera-lock --ready-fd FD` | Write one byte after the compositor confirms that the secure frame was presented on every output. `FD` must be an inherited, writable descriptor. |
| `tessera-lock --help` | Print local usage without connecting to Wayland. |
| `tessera-lock --version` | Print the package version. |

The command exits with status `0` after authenticated unlock. A setup,
protocol, or rendering failure exits nonzero. An unavailable authentication
service leaves the secure lock active and displays an error. If a confirmed
lock client disappears, the compositor keeps the session fail-closed;
restarting a different locker cannot take over that lock.

## Idle Coordinator

| Command or option | Default | Result |
|-------------------|---------|--------|
| `tessera-idle` | — | Run one idle coordinator for the current session. |
| `--lock-now` | off | Ask the running coordinator to lock; start the sibling lock screen directly if the coordinator is unavailable. |
| `--dim-after SECONDS\|off` | `300` | Set or disable the backlight-dim stage. |
| `--lock-after SECONDS\|off` | `600` | Set or disable the automatic lock stage. |
| `--off-after-lock SECONDS\|off` | `30` | Delay from secure lock to physical display power-off. |
| `--suspend-after SECONDS\|off` | `off` | Set or disable the logind suspend request. |
| `--dim-percent 1..100` | `30` | Set the dimmed hardware-backlight percentage. |
| `--socket PATH` | `$XDG_RUNTIME_DIR/tessera.sock` | Select the compositor IPC socket used for output power. |
| `--control-socket PATH` | `$XDG_RUNTIME_DIR/tessera-idle.sock` | Select the owner-only datagram control socket. |
| `--no-logind` | off | Disable lock-before-sleep monitoring, the sleep delay inhibitor, and automatic suspend. |
| `--help` | — | Print local usage. |
| `--version` | — | Print the package version. |

Timeouts cannot exceed 604800 seconds. Enabled dim, lock and suspend times must increase. Suspend requires automatic lock.
Invalid policy or a second live coordinator exits nonzero.

The compositor supplies validated options from `[idle]`; manual daemon
invocation is primarily for diagnostics. Nested sessions automatically
disable backlight dimming, physical output power, logind integration, and
suspend while retaining the lock stage.

See the [Configuration Reference](config.md#idle-and-locking) for persistent
policy, [How to Install and Verify the Lock Screen](../how-to/lock-screen.md)
for installation and PAM validation, and
[How to Configure Locking and Idle](../how-to/lock-and-idle.md) for the user
workflow.

## Network Service

| Command or option | Default | Result |
|-------------------|---------|--------|
| `tessera-networkd` | — | Run the out-of-process station-network service (ADR-0242). |
| `--socket PATH` | `$XDG_RUNTIME_DIR/tessera-networkd.sock` | Owner-only control socket. The service refuses a parent it does not own or one that is group/world-writable. |
| `--backend auto\|kestrel\|networkmanager\|mock` | from `[network] backend` | Absolute backend selection; `mock` exists for previews and tests only. |
| `--help` | — | Print local usage. |

The compositor never opens NetworkManager or Kestrel itself. It speaks
network protocol version 2 over the socket and renders the snapshot the
service publishes; without the service the Control Center reports the network
as unavailable. Upgrade the compositor and network service together. See the [Configuration Reference](config.md#network).

## Bluetooth Service

| Command or option | Default | Result |
|-------------------|---------|--------|
| `tessera-bluetoothd` | — | Run the out-of-process Bluetooth service (ADR-0339). |
| `--socket PATH` | `$XDG_RUNTIME_DIR/tessera-bluetoothd.sock` | Owner-only control socket. The service refuses a parent it does not own or one that is group/world-writable. |
| `--backend auto\|bluez\|mock` | `auto` | Backend selection; `auto` and `bluez` connect to `org.bluez` without D-Bus activation and never fall back to `mock`. `mock` exists for previews and tests only. |
| `--help` | — | Print local usage. |

The compositor never links `tessera-dbus` or opens BlueZ itself. It speaks
Bluetooth protocol version 1 over the socket and renders the snapshot the
service publishes; without the service the Control Center reports Bluetooth as
unavailable. Upgrade the compositor and Bluetooth service together.

## Cast Service

Optional compile-time module ([ADR-0338](../adr/0338-optional-miracast-module.md)):
built and supervised only when `tessera` is compiled with `--features miracast`
and `tessera-cast` is built alongside it.

| Command or option | Default | Result |
|-------------------|---------|--------|
| `tessera-castd` | — | Run the out-of-process Miracast service (ADR-0188, ADR-0192). |
| `--socket PATH` | `$XDG_RUNTIME_DIR/tessera-castd.sock` | Owner-only control socket; a non-socket path is never replaced. |
| `--video-formats FMT` | the hardware-validated 720p30 value | Fallback when the receiver omits capabilities. An empty value disables sessions. |
| `--port`, `--rtp-port` | `7236`, `19000` | RTSP control port and RTP base port. |
| `--source desktop\|pattern` | from `[cast] source` | Capture source for a session. |
| `--opening sink\|source` | from `[cast] opening` | Which side opens the WFD exchange. |
| `--audio`, `--audio-source system\|microphone`, `--audio-bitrate KBPS` | from `[cast]` | Opt-in AAC-LC audio path. |
| `--fps`, `--settle`, `--timeout` | from `[cast]` | Pattern or fallback cadence and session timeouts. Negotiated desktop timing takes precedence. |
| `--help` | — | Print local usage. |

The compositor starts and supervises the service; chrome never opens a radio,
spawns a caster, or kills a process by name. `tessera-cast` spawns the sibling
`tessera-cast-capture` helper out-of-process for zero-copy PipeWire DMA-BUF →
VA-API H.264 capture, falling back to `gst-launch-1.0` + `ffmpeg` if absent or
unavailable. See the [tessera-cast reference](tessera-cast.md#tessera-castd) for
the wire protocol and hardware validation.

## Desktop Shell

| Command or option | Result |
|-------------------|--------|
| `tessera-shell` | Run the supervised Wayland shell client hosting ordinary desktop chrome (Dock, Skylight, Control Center, Echo, Pivot; [ADR-0297](../adr/0297-shell-client-panel-role-and-supervision.md)). |
| `tessera-shell --help` | Print local usage. |
| `tessera-shell --version` | Print the package version. |

The compositor spawns `tessera-shell` over a pre-authenticated Wayland socket
and automatically restarts it with bounded backoff if it exits unexpectedly.
Compositor-owned security overlays, prompts, and the session lock remain
outside `tessera-shell` so a shell crash never compromises session authority.
