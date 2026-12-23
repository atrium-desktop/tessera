# Command-Line Reference

`tessera` starts the compositor and provides the native management surface for
a running Tessera session. Running it with no subcommand, or with `run`, starts
the compositor. Resource subcommands connect to the socket given by
`--socket PATH`, then `$TESSERA_IPC_SOCKET`, then
`$XDG_RUNTIME_DIR/tessera.sock` (see [Socket Path](ipc.md#socket-path)).

`--help`, `-h`, `--version`, `completions`, and `config` work without a
running compositor or an `XDG_RUNTIME_DIR` value. Run `tessera <domain> --help`
for per-domain usage.

## Startup and Local Commands

| Command | Result |
|---------|--------|
| `tessera` | Start the compositor. |
| `tessera run` | Start the compositor explicitly. |
| `tessera help`, `tessera --help`, `tessera -h` | Print local help without connecting. |
| `tessera completions <shell>` | Print completions for `bash`, `zsh`, `fish`, `powershell`, or `elvish`. |
| `tessera calc <expression>` | Evaluate a calculator expression locally without contacting the compositor. |
| `tessera query <query>` | Search applications and intent providers locally without contacting the compositor. |

## Unified Entry and Nora Commands

| Command | Result |
|---------|--------|
| `tessera entry` | List canonical unified desktop entries available to the connection ([ADR-0340](../adr/0340-unified-desktop-entry-and-context-contract.md)). |
| `tessera entry list` | List available unified desktop entries explicitly, including kind, risk tier, and summary. |
| `tessera entry context` | Read the single-round-trip `DesktopContextSnapshot` JSON for the live session. |
| `tessera entry call <id> [json] [--revision <rev>]` | Invoke one canonical desktop entry by dot-namespaced id and optional JSON parameter object. |
| `tessera nora [prompt...]` | Delegate to `tessera-nora`, the first-party out-of-process AI desktop steward ([ADR-0341](../adr/0341-nora-first-party-desktop-steward.md)). With no arguments, opens an interactive REPL; also supports `--context`, `--entries`, `--yes`, and `--json`. |

## Configuration Commands

| Command | Result |
|---------|--------|
| `tessera config` | Validate the standard XDG Tessera configuration file. |
| `tessera config validate [path]` | Validate the configuration and any referenced [color theme](config.md#color-themes) offline. Missing or invalid theme files return a nonzero exit status. |
| `tessera config migrate [path]` | Explicitly migrate a supported legacy schema after creating a durable, non-overwriting owner-only backup. |

Migration preserves comments and refuses legacy ambient network or host-path
authority instead of silently dropping it. See the
[configuration migration contract](config.md#migrating-schema-1).

## Display Commands

`display` is the user-facing name for physical and virtual presentation
targets. IPC and Wayland schemas retain the internal term `output`.

| Command | Result |
|---------|--------|
| `tessera display` | List displays. |
| `tessera display list` | List modes, scales, transforms, logical sizes, advertised connector modes, and the output role. Internal panels and `VIRTUAL-*` extend displays carry a `[internal]` / `[virtual]` marker ([ADR-0188](../adr/0188-out-of-process-casting-and-discovery-service.md)); an automatically resolved extend output carries `[auto]`, and a mirrored output carries `[mirror of <connector>]`, with `, auto` when the role came from `[display] topology` rather than an explicit entry ([ADR-0243](../adr/0243-output-roles-and-mirroring.md)). |
| `tessera display topology <auto\|extend\|mirror>` | Persist the session default topology for connectors without an explicit role. |
| `tessera display role <connector> <automatic\|extend\|mirror> [--source <connector>]` | Pin or clear one connector's role. `mirror` requires `--source` naming a connected extended display. |
| `tessera display confirm` | Keep the most recent tentative display edit before its 15-second revert timer expires. |
| `tessera display capture [path.png] [--region x,y,w,h]` | Capture the focused display. The default path is a timestamped PNG in the screenshot directory. |
| `tessera display virtual create [--connector VIRTUAL-n] [--mode WxH[@Hz]] [--scale N] [--x N] [--y N]` | Create a persistent virtual extend display (`VIRTUAL-*`) in the human desktop session ([ADR-0186](../adr/0186-session-scoped-virtual-extend-outputs-and-offscreen-output-streaming.md)). Omitting `--connector` auto-allocates the lowest free `VIRTUAL-n`; default mode is `1920x1080@60`. |
| `tessera display virtual resize <connector> --mode WxH[@Hz] [--scale N] [--x N] [--y N]` | Change a live virtual display's resolution, scale, or logical position. Live streams targeting it freeze with `StreamGeometryChanged` and can renegotiate in place. |
| `tessera display virtual destroy <connector>` | Destroy a live virtual display, end its streams, and relocate its windows to the primary physical display. |

Display capture does not modify the physical clipboard. The default screenshot
directory is `$XDG_PICTURES_DIR/screenshots`, resolved through
`$XDG_CONFIG_HOME/user-dirs.dirs` (what `xdg-user-dir PICTURES` reports), then
the `XDG_PICTURES_DIR` environment variable, then `~/Pictures/screenshots`.

Virtual displays are created through the owner-admin IPC scope. A virtual
display is never the primary display: whenever a physical display exists, shell
chrome and security prompts stay anchored to physical hardware
(`[INV-ARCH-74]`). Portal-created virtual displays are session-scoped and are
destroyed automatically when the requesting connection closes (`[INV-ARCH-75]`);
the CLI creates persistent displays instead. A stream that targets a `VIRTUAL-*`
display renders into its own offscreen target and never disables physical
direct scanout (`[INV-ARCH-76]`).

## Window Commands

| Command | Result |
|---------|--------|
| `tessera window` | List visible windows. |
| `tessera window list` | List visible windows explicitly. |
| `tessera window focus <id>` | Focus and raise a window. |
| `tessera window minimize <id>` | Minimize a window while keeping its client alive. |
| `tessera window always-on-top <id> <on\|off>` | Set or clear the session-scoped always-on-top flag. |
| `tessera window fullscreen <id> <on\|off>` | Set or clear compositor-managed fullscreen. |
| `tessera window close <id>` | Request that a window close. |
| `tessera window geometry <id> <x> <y> <width> <height>` | Set floating geometry in compositor logical pixels. Negative coordinates are accepted positionally. |

## Workspace Commands

| Command | Result |
|---------|--------|
| `tessera workspace` | List displays, workspaces, and window counts. |
| `tessera workspace list` | List workspace state explicitly. |
| `tessera workspace switch <next\|prev\|previous\|id>` | Switch to an adjacent workspace or a concrete workspace id. |
| `tessera workspace move-window <window> <workspace>` | Move a window to a workspace id. |

## Notification Commands

| Command | Result |
|---------|--------|
| `tessera notification` | List active notifications. |
| `tessera notification list` | List active notifications explicitly. |
| `tessera notification send <summary> [body]` | Post a notification. |
| `tessera notification dismiss <id>` | Dismiss an active notification. |

## Journal and Event Commands

| Command | Result |
|---------|--------|
| `tessera journal` | List all retained mutation-journal entries. |
| `tessera journal list [--since <sequence>] [--topic <TOPIC>]` | List entries with a sequence greater than the supplied value, optionally filtered by topic (`window`, `workspace`, `interaction-domain`, `settings`, `authority`, `system`, `mcp`, `custom`). |
| `tessera journal follow [--topic <TOPIC>]` | Stream detailed mutation-journal events, optionally filtered by topic. |
| `tessera events` | Stream coarse window, display, workspace, notification, settings, live-system, and Interaction Domain events. |

## Live System Commands

These commands apply immediate service or session state. They do not write
persistent compositor settings.

| Command | Result |
|---------|--------|
| `tessera system` | Show the normalized live-system snapshot. |
| `tessera system status` | Show volume, mute, microphone level/mute/capture state, connectivity, radios, battery (level, charging, and time to empty or full once estimated), brightness, Do Not Disturb, both audio inventories, and layout state. |
| `tessera system frame-stats [--watch [100..=60000]]` | Show rolling 256-frame compositor timing percentiles (avg/P50/P95/P99/max), cumulative `retry_frames` and `max_retry_streak` counters (ADR-0329), GPU target damage and repaint percentages weighted by physical pixel count, KMS bypass path breakdown (`direct_scanout`/`overlay`/`underlay`/`composited`/`cursor_only`), per-stage averages/maximums, recent slow-frame breakdowns, and client-sampled host CPU/PSI/GPU/memory metrics (ADR-0292). With `--watch`, streams updates (or newline-delimited JSONL with `--json`). |
| `tessera system mute` | Toggle mute on the default audio sink. |
| `tessera system step-volume <-100..100>` | Adjust the default audio sink by a signed percentage step. |
| `tessera system volume <0..100>` | Set the default audio-sink volume percentage. |
| `tessera system audio-output <name>` | Route playback to the named audio output (ADR-0215). The name is the `node.name` value `tessera system status` lists — never a node number, which the sound server reassigns when it restarts. |
| `tessera system mic-mute` | Toggle mute on the default audio source (ADR-0216). Distinct from `mute`, which addresses the sink. |
| `tessera system mic-volume <0..100>` | Set the default audio-source capture volume percentage (ADR-0216). |
| `tessera system audio-input <name>` | Route new capture streams to the named audio input (ADR-0216). The name is the `node.name` value `tessera system status` lists under inputs. |
| `tessera system brightness <1..100>` | Set the backlight percentage. |
| `tessera system wifi <on\|off>` | Enable or disable Wi-Fi. |
| `tessera system bluetooth <on\|off>` | Enable or disable the Bluetooth adapter (ADR-0175). |
| `tessera system do-not-disturb <on\|off>` | Enable or disable notification suppression. |
| `tessera system power-profile <name>` | Select a configured power profile for this session. |
| `tessera system suspend` | Suspend the system through logind. |
| `tessera system reboot` | Reboot the system through logind. |
| `tessera system power-off` | Power off the system through logind. |

Control acknowledgments mean the action was queued. Run
`tessera system status` or `tessera events` to observe reconciled service state.

## Diagnostics Commands

| Command | Result |
|---------|--------|
| `tessera doctor` | Run an instant live health check against the compositor session (frame timing percentiles, stalls, untracked retry storms, recent multi-vblank gaps, and frame-thread realtime scheduling; ADR-0329). |
| `tessera doctor --previous [--evidence PATH]` | Read the last completed tessera.service invocation in this boot's 24-hour window. Works without a socket. Use `--json` for termination, confidence, observations, gaps and available samples (ADR-0337). |
| `tessera doctor --record` | From a TTY, sample the current service once per second until process exit or Ctrl+C. Keep up to 300 private samples. Requires a running systemd user service. |
| `tessera diagnose [stutter\|direct-scanout\|pacing\|full] [--duration <1..=60>] [--facets <CSV>] [--out <PATH>]` | Arm the compositor's zero-overhead-when-off native Flight Recorder with a bounded fail-closed lease (default 10 s), capture live multi-facet binary events without restarting the session, run native Rust root-cause analyzers, and optionally write the full JSON diagnostic bundle to `--out` (ADR-0329). |

## Interaction Domain Commands

| Command | Result |
|---------|--------|
| `tessera interaction-domain` | List Interaction Domains and authority state. |
| `tessera interaction-domain list` | List the authority revision, Interaction Domains, states, seats, and controlled-window counts. |
| `tessera interaction-domain create [label]` | Create an active agent Interaction Domain with a 1920×1080 virtual output and pointer/keyboard seat. The label defaults to `Agent Workspace`. |
| `tessera interaction-domain pause <domain-id>` | Atomically pause an Interaction Domain and freeze its managed cgroups. |
| `tessera interaction-domain resume <domain-id>` | Resume a paused Interaction Domain and its managed cgroups. |
| `tessera interaction-domain transfer <window> <domain-id> [--no-mirror]` | Transfer the window's complete interaction group. The source remains a read-only observer unless `--no-mirror` is set. |
| `tessera interaction-domain launch <domain-id> <desktop-id>` | Launch an enumerated desktop entry through a private mount-scoped portal and process sandbox. |
| `tessera interaction-domain capture <domain-id> [path.png] [--region x,y,w,h]` | Capture the Interaction Domain's directed virtual output. |
| `tessera interaction-domain revoke <domain-id> [fallback]` | Permanently revoke an Interaction Domain and return controlled groups to `fallback` (default Interaction Domain `1`). |

Interaction Domain commands request the built-in `tessera-interaction-domain-admin` scope and a 15-minute
connection-bound lease. The compositor socket is owner-only. Agent
integrations borrow capabilities through pairing instead; see the
[tessera-mcp bridge reference](tessera-mcp.md).

Interaction Domain capture writes through a mode-`0600` temporary file, synchronizes it,
and atomically renames it to the destination. A failed capture does not leave
a partial PNG at the requested path.

## Permission Commands

| Command | Result |
|---------|--------|
| `tessera permissions` | List paired principals, capability ceilings, and grants. |
| `tessera permissions list` | List permission state explicitly. |
| `tessera permissions revoke <principal> <operation>` | Drop one recorded runtime grant. |
| `tessera permissions forget <principal>` | Forget a principal and its grants. |
| `tessera permissions rename <principal> [label]` | Set or clear a principal display label. |
| `tessera permissions set-ceiling <principal> [--pregrant ops] [--gated ops]` | Replace the approved capability ceiling. |
| `tessera permissions register [label] [--pregrant ops] [--gated ops]` | Pre-provision a principal and print its credential. |

## Session Commands

| Command | Result |
|---------|--------|
| `tessera vista` | Toggle the Vista (window and workspace view). |
| `tessera quit` | Request compositor shutdown. |

## JSON Output

Add `--json` or `-j` anywhere in a command to select machine-readable output.
Queries print the IPC model, successful one-shot mutations print an
`{"ok":true,"message":"..."}` receipt, and event streams print one JSON
event per line. Interaction Domain lifecycle commands retain their richer structured
receipts and capture metadata.

```bash
tessera window --json
tessera journal list --since 120 -j
tessera system status --json
tessera window focus 42 --json
tessera interaction-domain --json
```

Human-readable output is intended for interactive use. Scripts should use
JSON and tolerate additional fields.

## Exit Status

| Status | Meaning |
|--------|---------|
| `0` | Startup, query, command, or local help succeeded. |
| `1` | Connection, protocol, filesystem, or stream processing failed. |
| `2` | Argument parsing failed or the runtime directory was unavailable. |
