# tessera-mcp Bridge Reference

`tessera-mcp` is the scoped Tessera platform bridge: the standard MCP access
point for any agent operating the desktop. It is an MCP stdio server, not
a model runtime: the agent product owns providers, credentials, sessions,
and user interaction on its side of the connection.

## Commands

```text
tessera-mcp [serve]
tessera-mcp check
tessera-mcp smoke [--observe-seconds <1..=30>] [--input-window <id>]
tessera-mcp print-config
```

With no subcommand, `serve` reads one JSON-RPC object per stdin line and
writes one response per stdout line. It implements only MCP `2026-07-28`:
`server/discover` and every request use per-request metadata, with no
connection-level negotiation or version downgrade. Discovery is side-effect
free: the bridge does not connect, pair, prompt, or acquire Interaction Domain authority
until `tools/list` or `tools/call`. Stdout contains protocol messages only;
diagnostics go to stderr. Closing stdin is the standard graceful shutdown
signal.

| Exit status | Meaning |
|-------------|---------|
| `0` | The command completed or the MCP client closed normally. |
| `1` | IPC, Interaction Domain recovery, smoke verification, protocol I/O, or explicitly requested cleanup failed. |
| `2` | Required environment configuration is invalid. |

`check` probes the compositor, prints the effective ceiling and advertised tool
names as JSON, and does not create an Interaction Domain. `print-config` prints an MCP client
`[mcp.tessera]` entry using the current executable path.

`smoke` requires `TESSERA_MCP_MODE=desktop` for the notification tools. It performs a live start-notification mutation and reads the notification
back from compositor state. With no existing managed Interaction Domain, it creates a
temporary Interaction Domain, verifies `active → paused → active`, exposes it in the status
bar for the observation interval, then revokes it and verifies cleanup. A
second notification is posted and verified after completion. The default
interval is 8 seconds. A pre-existing managed Interaction Domain is observed and preserved.
The command requires `Notify`, `CreateInteractionDomain`, `TransactInteractionDomain`, and
`RevokeInteractionDomain` in the approved ceiling and prints both notification ids in a JSON
evidence report.

With `--input-window`, `smoke` additionally requires `TransactInteractionDomain`,
`ObserveInteractionDomain`, and `InjectInteractionDomainInput`. It accepts only an explicitly selected,
visible, human-controlled window in a single-window group. It transfers that window while retaining the
human as an observer; obtains a window observation; commits one
observation-bound, target-local pointer move at its center; waits for the
matching `ActorAction` journal entry; and restores the window to the human
Interaction Domain during cleanup. It never clicks or types. The JSON report includes the
local position, journal sequence, and restoration result.

## User-Visible State

| Surface | Behavior |
|---------|----------|
| Notification toast and history | Shows agent-originated notifications. Do Not Disturb suppresses only the toast. |
| Agent operation feedback | After Interaction Domain input is applied, shows a semi-transparent mask and an operation label over the visible read-only mirror, with an arrow-cursor sprite at the applied pointer position and a mouse sprite highlighting the pressed button for clicks and scrolls. Hidden targets and positionless input use a background-operation pill. This never moves the user's XDG cursor and is excluded from Interaction Domain capture. |
| `tessera interaction-domain list` | Shows each Interaction Domain's authority revision, state, seat, and controlled-window count. |
| Overview Interaction Domain shelf | Shows live Interaction Domain targets and window authority during overview and drag transfer. |

Committed Interaction Domain receipts and observed state are authoritative. A transient
toast or a queued response alone is not proof that an operation was applied.

## Environment

| Variable | Default | Description |
|----------|---------|-------------|
| `TESSERA_MCP_MODE` | `workspace` | Connector profile. Use `workspace` for private multi-app work or `window:42` for the reviewed group containing window 42. |
| `TESSERA_MCP_SOCKET` | `$TESSERA_IPC_SOCKET`, then `$XDG_RUNTIME_DIR/tessera.sock` | Tessera IPC socket. When unset, the session-wide `TESSERA_IPC_SOCKET` applies and must be an absolute path; see [Socket Path](ipc.md#socket-path). |
| `TESSERA_MCP_LABEL` | the Interaction Domain label | Cosmetic display label presented at pairing; set it per agent product so principals stay distinguishable. 1–128 bytes. |
| `TESSERA_MCP_INSTANCE_ID` | required | Stable connector-installation namespace for the credential, lock, and recovery state. `print-config` emits a random value; keep it stable and unique per MCP entry. 1–128 bytes. |
| `TESSERA_MCP_INTERACTION_DOMAIN_LABEL` | `Tessera Agent` | Cosmetic label used for this bridge's Agent Interaction Domain; 1–128 bytes. Recovery also requires the authenticated subject binding. |
| `TESSERA_MCP_DATA_DIR` | `$XDG_DATA_HOME/tessera-mcp` | Durable directory for the pairing identity. Without a resolvable data directory the identity is session-only and every start re-pairs. |
| `TESSERA_MCP_IPC_TIMEOUT_SECS` | `5` | Per-connection handshake and I/O timeout for query calls; valid range `1..=60`. Mutation calls that may block on a grant prompt use a 360-second bound. |
| `TESSERA_MCP_TRACE` | disabled | Set to `1` to write one JSON timing record per recognized Interaction Domain tool call to stderr. |
| `TESSERA_MCP_REVOKE_ON_EXIT` | `false` | Revoke the managed Interaction Domain after graceful MCP EOF. Prefer explicit `interaction_domain_reset`; enabling this may wait for runtime consent during shutdown. |

The connector has no provider or credential variables. Interaction Domain recovery files
and the per-instance process lock live in the owner-only
`$XDG_RUNTIME_DIR/tessera-mcp/` directory; the pairing identity lives in the
owner-only data directory. Identity loading uses `O_NOFOLLOW`, validates the
owner, mode, regular-file type, link count, size, principal, and bounded
credential before accepting it. Serialized/read credential buffers and
in-memory credential copies are zeroized after use; debug output is redacted.

## Choose a work scope

Set the mode in the MCP server environment before pairing. Each mode has
its own pairing and recovery namespace. The default is `workspace`. Before upgrading,
finish or release old managed domains. Pair once in the new namespace.
Window and workspace modes omit desktop controls,
including global focus, workspace switching and ordinary desktop launches.

### Private multi-app workspace

Set `TESSERA_MCP_MODE=workspace` with native protocol 43 or newer.
Before upgrading from 41 or 42, release the old managed domain and revoke
the old workspace pairing. The new namespace requires fresh pairing and
requests only `SetInteractionDomainState` for pause and resume. The previous
credential remains valid until revoked.
The connector owns one Interaction Domain with a virtual output and a
separate seat. The first mapped sandbox window creates a background workspace
for read-only mirrors. Later apps share that workspace. You can switch to it
to watch. Moving a human app there grants the Agent no access to it.
The Agent sees its own virtual layout, which can differ from mirror geometry.

1. Call `interaction_domain_ensure`, then `apps_list` for trusted desktop IDs.
2. Call `interaction_domain_observe` and save its `view_cursor`.
3. Pass one `desktop_id` to `interaction_domain_launch_app`. A queued
   response only acknowledges the request.
4. Call `interaction_domain_wait` with the saved cursor, a bounded
   `timeout_ms` and `predicate` set to `{"type":"window_opened"}`.
   The matched fact identifies a new toplevel and its group. It can also
   be a dialog. Observe again to verify the application and mapped window.
5. Repeat for more apps. Use `interaction_domain_capture` for the whole
   directed workspace or a crop. Obtain a fresh observation for each batch.

### Single application window

Set `TESSERA_MCP_MODE=window:42`, replacing 42 with the selected window ID.
The connector exposes no app catalog or launcher. Preview and transfer
accept only that anchor. Review the entire client group before handoff.
The app's related windows and dialogs share control under the existing
group model. The transfer preserves their desktop placement. Use
`window_local` or `capture_pixel` for input. Reset the domain when done.

### Temporary desktop control

Choose `TESSERA_MCP_MODE=desktop` for work that changes the visible desktop.
Protocol 42 and the gated `ControlDesktop` capability enable handoff.
Pairing grants the ability to ask. A local user must click **Allow** on
each start and resume. The **AI • Esc** indicator stays visible during control.

1. Call `desktop_control` with `{"action":"start"}`. Check for `active`.
2. Use `desktop_observe` to read `observation.windows`, `workspaces`,
   `outputs` and `observation_token`. Use `desktop_capture` for the focused
   output image. Its pixel coordinates can differ from logical coordinates.
3. Use `switch_workspace_to` or `focus_window` when needed. Wait for the
   transition to settle and observe again. Use `desktop_act` with
   `coordinate_space` set to `desktop_global`, a `target_window_id`, the
   token and up to 64 actions. Negative coordinates are valid. Release
   buttons and keys in the same batch. Focus before typing. Use a private
   domain for `commit_text`.
4. Call `desktop_control` with `{"action":"end"}` when finished. Other actions
   are `status`, `pause` and `resume`. Human input or a protected dialog pauses
   control. Stop and wait for the user's request before resuming. Esc ends it.
   Approval expires within five minutes or at the transport deadline.

For a takeover principal, desktop management commands also need active
control. When a desktop operation needs an additional grant, the dialog
pauses control. **Allow once** approves the operation and resumes the same
handoff until its original deadline. Dismissal leaves control paused.
Declining or removing the handoff capability also removes dependent window
and workspace controls, desktop launch and window capture from that ceiling.
Per-window capture needs both
its own grant and live control for takeover principals. Metadata queries,
notifications and private domains retain their own permissions. Edit the
ceiling to withdraw those permissions. A disconnected connector loses the active handoff.

## Capability Borrowing and Pairing

The bridge never falls back to an unnamed privileged connection, and there
is nothing to configure on the Tessera side. On first contact the bridge
declares its display label and the operation families it can use; the
compositor opens the **pairing prompt**, a capability checklist in
compositor chrome:

> **"Tessera Agent" wants to borrow desktop capabilities**
> ☑ Observe the desktop ☑ Control windows ☑ Manage workspaces
> ☑ Act in Interaction Domains ☑ Send notifications ☑ Launch applications …
>
> one row per requested family, expanding to per-operation detail;
> operations marked † are confirmed again on first use.

The set approved here becomes the principal's **ceiling**, stored in the
compositor-held registry. The compositor then issues the principal id and
credential; the bridge persists the credential in its data directory and
presents it on every later connection, so restarts, upgrades, and script
edits never re-prompt. A label is cosmetic: it authenticates nothing, the
user may rename principals, and a different installation reusing a known
label triggers a warning in the prompt.

A platform-owned **dangerous set** — `Close`, `InjectInteractionDomainInput`,
`CreateInteractionDomain`, `SetInteractionDomainState`, `TransactInteractionDomain`, `RevokeInteractionDomain`, `CaptureInteractionDomain`,
`CaptureWindow`,
`ObserveInteractionDomain`, `LaunchInInteractionDomain`, `LaunchApp` — always requires an interactive **runtime
grant** on first use, however the ceiling was approved:

- **Deny** refuses and is remembered for the session (no prompt spam).
- **Allow once** applies to that single call.
- **Allow session** applies until the compositor restarts or the decision is
  revoked by the user.
- **Always allow** persists in `$XDG_DATA_HOME/tessera/grants.json` until
  revoked.

Manage everything with `tessera permissions` (`list`, `revoke`, `forget`,
`rename`, `set-ceiling`, `register`). Pairings, grants, revocations, and
renames are recorded in the mutation journal.

The bridge refreshes the credential-bound ceiling for every `tools/list`,
and the IPC server reauthorizes the principal for every live request.

The bridge holds one persistent broker connection for its lifetime
(ADR-0125): the privileged lease renews lazily, a transport failure
re-pairs transparently on the next call, and a failed request is never
retried automatically. Observation tokens are connection-bound, so
`interaction_domain_observe`/`interaction_domain_capture` and
`interaction_domain_act` always travel on the same connection.
Forgetting a principal or narrowing its ceiling therefore applies to both
new and already connected clients. Gated tools remain advertised because
calling one opens the runtime-grant path.

## MCP Client Configuration

An MCP client loads the connector as a write-capable server because one
catalog contains both observation and mutation tools. A client
configuration entry is:

```toml
[mcp.tessera]
command = ["/absolute/path/to/tessera-mcp"]
enabled = true
read_only = false
environment = { TESSERA_MCP_MODE = "workspace", TESSERA_MCP_INSTANCE_ID = "stable-random-connector-id" }
```

With the server key `tessera`, an MCP client that namespaces tools exposes
the public tool names as `mcp__tessera__<tool>`.

## Computer-use diagnostics

Set `TESSERA_MCP_TRACE=1` on the bridge process. Drain stderr into a private
file or a bounded log collector. Keep stdout exclusively for MCP. The bridge
emits a `tessera-mcp-v1` record after each recognized `interaction_domain_*`
tool reply write attempt. Ordinary diagnostics may also appear on stderr.
The qualification runner requires a clean stream and rejects sequence gaps.

- `seq` starts at one per process. `start_us` is relative to the start of
  the serving loop. `call_us` measures handling through response construction,
  including any grant prompt. `write_us` covers JSON serialization, writing
  and flushing. A blocked reader increases this last value.
- `written` reports the write result. `outcome` reports the RPC or tool
  disposition, including wait gaps, timeouts and action refusals. Successful
  transport cannot confirm an application effect. Check the application.
- Captures report `image_bytes` and `attached`. Typed refusals may include
  a `refusal` code. The timing records omit request arguments and IDs, window
  titles, text, paths, tokens, pixels and free-form error details.

For native timing set `RUST_LOG=info,tessera::computer_use=trace` on Tessera.
The `capture_worker` event records queue delay, batch position and reservation.
The `capture` event reports concurrent requests at admission, elapsed time
and success up to the worker reply. Delivery still requires the final
authority check. `interrupt_domain` and `interrupt_all` count cancelled
waiters. Native timestamps use monotonic nanoseconds. These logs are
diagnostics and cannot replace the mutation journal. Limit access to the
full compositor log, which can include other desktop data.

See [computer-use qualification](../explanation/computer-use-roadmap.md#repeatable-qualification)
for commands and evidence requirements.

## Tools

Operations marked ▲ can prompt for a runtime grant (once / session /
always). All `interaction_domain_*` tools require `query` and a pregranted
`ObserveOwnInteractionDomains` (workspace) or `ObserveInteractionDomains`
(window and desktop) to locate the connector's managed domain.
The table lists each tool's operation. Native protocol 40 gates preview,
transfer, observe, capture, act, lookup and wait.

| Connector-local name | Required capability / operation | Contract |
|----------------------|---------------------------------|----------|
| `desktop_control` | `control` and `input` / gated `ControlDesktop` | Request, pause, resume, end or inspect a temporary handoff. |
| `desktop_observe` | Active handoff | Return a single-use observation valid for up to 15 seconds. |
| `desktop_capture` | Active handoff | Return the focused output PNG. |
| `desktop_act` | Active handoff | Dispatch one observation-bound batch to one visible window. |
| `desktop_snapshot` | `query` / `ObserveWindows`, `ObserveWorkspaces`, `ObserveOutputs`, `ObserveInteractionDomains` | Actor-scoped windows, workspaces, outputs, Interaction Domains, the journal cursor, and the granted ceiling, read in a single round trip (protocol 28). |
| `desktop_context` | `query` / permitted `Observe*` capabilities | Single-round-trip unified semantic desktop context snapshot (`DesktopContextSnapshot`, protocol 51, [ADR-0340](../adr/0340-unified-desktop-entry-and-context-contract.md)). |
| `desktop_entry_list` | `query` | List scope-filtered canonical desktop entries with parameter schemas and risk tiers (protocol 51). |
| `desktop_entry_call` ▲ | Entry's required capability / operation | Invoke any canonical desktop entry by id and JSON parameters through the unified authority-checked entry dispatcher (protocol 51). |
| `desktop_journal` | `query` / `ObserveJournal` | Up to 200 principal- and resource-filtered mutations and a pagination cursor. |
| `apps_list` | `query` | Filtered XDG applications with trusted `desktop_id` values. |
| `launch_app` ▲ | `control` / `LaunchApp` | Launch a catalogued application on the desktop. `workspace_id` places its first window on an existing workspace, `new_workspace` (with optional `workspace_label`) on a fresh one; placement never switches the user's view. |
| `focus_window` | `control` / `Focus` | Queue focus. `switch_workspace` (default true) reveals the window's workspace; `false` raises a hidden window within its own workspace without switching the user's view or taking keyboard focus. |
| `minimize_window` | `control` / `Minimize` | Queue minimization. |
| `close_window` ▲ | `control` / `Close` | Queue an explicit close request. |
| `move_window_to_workspace` | `control` / `MoveToWorkspace` | Queue a move by durable ids. |
| `switch_workspace` | `control` / `SwitchWorkspace` | Queue an adjacent switch. |
| `switch_workspace_to` | `control` / `SwitchWorkspaceTo` | Queue a switch by id. |
| `set_window_geometry` | `control` / `SetWindowGeometry` | Queue a floating logical rectangle. |
| `toggle_overview` | `control` / `ToggleVista` | Queue Vista. |
| `post_notification` | `control` / `Notify` | Queue an agent notification. |
| `interaction_domain_status` | `query` / `ObserveOwnInteractionDomains` or `ObserveInteractionDomains` | Inspect the bridge-managed Interaction Domain without creating it. |
| `interaction_domain_ensure` ▲ | `interaction_domain` / `CreateInteractionDomain` | Create or recover the private Agent Interaction Domain. |
| `interaction_domain_launch_app` ▲ | `interaction_domain` / `LaunchInInteractionDomain` | Launch a catalogued application in its sandbox. |
| `interaction_domain_preview_transfer` | `query` / `ObserveInteractionDomains` | Show the scoped group and proposed transfer after ensure (protocol 40). |
| `interaction_domain_transfer_window` ▲ | Preview permissions plus `interaction_domain` / `TransactInteractionDomain` | Commit the reviewed group and revision to the agent or human Interaction Domain (protocol 40). |
| `interaction_domain_set_state` ▲ | `interaction_domain` / `SetInteractionDomainState` or `TransactInteractionDomain` | Pause or resume with an optimistic receipt. |
| `interaction_domain_observe` ▲ | `query` / `ObserveInteractionDomain` | Return scoped window state, geometry, pre-reserved `action_id`, `compositor_lifetime`, `view_cursor`, and a short-lived observation token (protocol 40). |
| `interaction_domain_capture` ▲ | `interaction_domain` / `CaptureInteractionDomain` | Return directed PNG image content, a compatibility path, placements, revision, pre-reserved `action_id`, `compositor_lifetime`, `view_cursor`, and the correlated observation (protocol 40). |
| `interaction_domain_act` ▲ | `input` / `InjectInteractionDomainInput` | Revalidate the observation and scene mapping and dispatch bounded input (`window_local`, `capture_pixel`, `workspace_local` from v41, or `commit_text`) through the Interaction Domain seat (protocol 40). |
| `interaction_domain_lookup` ▲ | `query` / `ObserveInteractionDomain` | Look up the retained disposition (`pending`, `refused`, `dispatched`, `uncertain`, or `unknown`) by reserved `action_id` and original `compositor_lifetime` (protocol 40). |
| `interaction_domain_wait` ▲ | `query` / `ObserveInteractionDomain` | Wait after an opaque `view_cursor` for a scoped compositor change (`window_opened` from v41, `toplevel_joined_group`, `window_closed`, or `window_region_updated`) with a bounded deadline (protocol 40). |
| `interaction_domain_reset` ▲ | `interaction_domain` / `RevokeInteractionDomain` | Revoke and atomically return controlled groups to the human Interaction Domain. |
| `window_capture` ▲ | `control` / `CaptureWindow` | Return one window's real PNG content, a compatibility path, and its geometry, whether the window is visible, occluded, minimized, or on another workspace. |

### Review a transfer

Call `interaction_domain_ensure`, then `interaction_domain_preview_transfer`
with `{"window_id":42}`. Review the returned group and its windows with the
user. Windows on one Wayland connection may move together. Pass the
approved `transfer` object to `interaction_domain_transfer_window` unchanged.

```json
{
  "window_id": 42, "target": "agent", "retain_source_as_observer": true,
  "expected_revision": 17, "expected_members": [42, 43]
}
```

Preview again for the return to `human`. Each transfer requires the
reviewed revision and exact membership (1–256 distinct IDs including the
target window). A stale revision or incomplete view fails closed. Never
substitute a newer revision without reviewing the group again.

### Observe, act and reconcile

`interaction_domain_act` requires `target_window_id`, `observation_token`,
`coordinate_space`, and 1–64 `actions`. Choose one space for the batch.

- `window_local` uses logical units relative to the target window.
- `workspace_local` uses logical units relative to the private virtual
  output's top left. Use `windows[].bounds` from observe or capture. Each
  positioned action must hit the named window in both the observed and
  current scenes. Gaps and cross-window batches are refused.
- `capture_pixel` uses pixels from the top left of the returned image.

Obtain the single-use token and pre-reserved `action_id` from
`interaction_domain_observe` or `interaction_domain_capture` on the same
authenticated IPC connection. `capture_pixel` requires a directed capture
observation carrying immutable scene mapping; topology-only observations cannot
authorize image-space clicks. Supported actions are `pointer_move`, `click`,
`pointer_button`, `scroll`, `key_press`, `key`, and `commit_text` (direct
UTF-8 submission of 1–4,000 bytes over the domain seat's enabled, focused
`text-input-v3` session). Password, PIN, hidden and sensitive fields refuse
direct text. Use the original returned raster for pixel coordinates and
undo any model-side resize first. Explicit
button and key events take `pressed` or `released`. Buttons are `left`, `right`,
`middle`, `side`, or `extra`. Key codes use Linux evdev values from 0 through
767. The compositor rechecks the live grant, observation, scene continuity,
seat, target state and bounds before dispatch. A dispatched reply carries
`disposition = "dispatched"`, `scene_change_observed = false`,
`application_confirmed = false`, and the compositor's dispatch receipt. A
pre-dispatch rejection carries `disposition = "refused"` and a typed `refusal`.
Save the observation's `action_id` and `compositor_lifetime` before sending
input. Pass both to `interaction_domain_lookup` after reply loss, for example
`{"action_id":7,"compositor_lifetime":"18446744073709551610"}`. Preserve
the lifetime as a decimal string. A compositor restart or eviction can
yield `unknown`. For `unknown` or `uncertain`, inspect fresh state and
reconcile the possible effects before acting again.

Use `interaction_domain_wait` with `after_cursor`, a predicate and
`timeout_ms` (0–30,000). A region update requires pixel access. Results
are rechecked before delivery. After a gap or cancellation, obtain a new
observation once authorized. Verify the application outcome independently,
for example by checking the saved document.

Window, workspace, tiling, and notification tools return `status =
"committed"`, `verified = true`, and the compositor's per-op transaction
receipt (protocol 28). `launch_app`, `interaction_domain_launch_app` and `toggle_overview`
respond with `status = "queued"`. Use a fresh snapshot or journal to verify
their effects. Interaction Domain lifecycle and authority
transactions return committed receipts; `interaction_domain_act` reports
explicit dispatch disposition without the ambiguous `verified` flag.

## Capture Compatibility

Window observations expose compositor state. The separately granted
directed capture adds the application's rendered content. Before writing a
queued observation or directed image, the compositor rechecks the session,
lock state, view cursor, authority revision and window permissions. If a
window or placement falls outside the admitted or current scope, it refuses
the reply and discards the token. Input consumes the correlated observation
token and checks the current grant and scene. Obtain a fresh observation
after an interruption. Data already delivered to a client cannot be recalled.

The connector emits standard MCP `image` content and JSON metadata, which
the agent product forwards to the model as image input. It also atomically
stores the same directed PNG in the owner-only runtime directory and returns
`image_path`. Clients whose MCP adapter renders only text can pass that path
to an image-reading tool the agent product provides. If neither route makes
pixels model-visible, the agent must not guess coordinates or use visual
input.
Inline MCP images are capped at 32 MiB; larger captures set
`image_attached = false` and remain available through `image_path`. The
compatibility file is replaced by each capture and removed when the managed
Interaction Domain is reset or cleanly revoked.

`window_capture` follows the same dual-channel contract for windows on the
human desktop: standard MCP `image` content plus an atomically written
owner-only file at `{key}.window-capture.png` under the connector's runtime
directory (the directed Interaction Domain capture keeps `{key}.capture.png`,
so the two kinds never overwrite each other). Its JSON metadata carries
`window_id`, physical `width`/`height`, `scale_milli`, the toplevel's logical
`rect`, `image_bytes`, `image_attached`, and `image_path`. Unlike
`interaction_domain_capture` it returns no observation token: pixels from the
human desktop never carry input authority.


`desktop_capture` keeps a separate owner-only `{key}.desktop-capture.png`.
The bridge removes this file when it receives a paused or inactive control
report, on graceful shutdown, or when it next acquires the recovery lock.
A hardware interruption blocks new delivery immediately. The bridge can
learn of that interruption later, so a previously delivered file may remain
until the next status check or cleanup. Clients must protect their own copies.
