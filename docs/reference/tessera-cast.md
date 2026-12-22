# tessera-cast Reference

> **Optional module ([ADR-0338](../adr/0338-optional-miracast-module.md)):**
> `tessera-cast` and `tessera-cast-capture` are frozen opt-in Miracast packages
> excluded from default workspace builds and default installs. Compile `tessera`
> and `tessera-settings` with `--features miracast` and build `-p tessera-cast
> -p tessera-cast-capture` explicitly to enable them.

`tessera-cast` is the Miracast (Wi-Fi Display) caster
([ADR-0192](../adr/0192-first-party-miracast-caster.md)). It is an ordinary
process, not part of the compositor: it obtains frames as a `ScreenCast` portal
client, so every capture passes through the portal's consent and session
mediation, and it holds **no compositor IPC scope**.

## No install, no reboot

Every command runs straight from the source tree:

```bash
cargo run -p tessera-cast --bin tessera-cast -- <command>
```

For wireless sessions, the caster uses the running system Wi-Fi authority.
For a local check, `--no-radio` skips discovery and group formation.

The whole session can be exercised **without any sink device** with the scripted
sink client in the same binary:

```bash
cargo run -p tessera-cast --bin tessera-cast -- cast --no-radio --bind 127.0.0.1 --source pattern \
    --max-frames 30            # in one shell
cargo run -p tessera-cast --bin tessera-cast -- sink --connect 127.0.0.1:7236 --play  # in another
```

The source listens; the sink connects and sends `OPTIONS` first. That prints the
source's full trace and the sink's report of what it received.
`cargo nextest run -p tessera-cast` drives the same two sides against each other over a
socketpair in milliseconds.

Miracast has two halves that come from different places, so a machine can have
one without the other:

| Half | Provided by |
|------|-------------|
| Radio — Wi-Fi Display P2P | Kestrel (`com.hihusky.Kestrel.P2P`) or NetworkManager (`wifi-p2p`) |
| Protocol — the WFD session (RTSP M1–M6 + SETUP/PLAY, MPEG2-TS over RTP, H.264) | this crate |

Station networking and casting are separate roles (ADR-0242). The caster
selects its P2P authority (`radio::open_system`) without touching the station:

| Host | P2P authority |
|------|---------------|
| Kestrel running (`com.hihusky.Kestrel.P2P`) | Kestrel |
| NetworkManager with **wpa_supplicant** | NetworkManager's `wifi-p2p` device (`p2p-dev-wlan0`) |

The caster tries Kestrel first. It opens NetworkManager only if Kestrel
cannot supply a ready P2P device. Both providers check bus ownership before
querying a service, so probing a host leaves stopped services alone.

On NetworkManager, a group is a **volatile, user-owned** `wifi-p2p` profile
(`connection.permissions = user:<login>`, so only `settings.modify.own` is
needed), added with `AddAndActivateConnection2` and deleted when deactivated.
The source's WFD IEs (role source, session available, control port) travel in
`wifi-p2p.wfd-ies`. Hardware status: discovery verified against the reference
TV on a NetworkManager + wpa_supplicant host; group formation and the session
are covered by the fake-NetworkManager suites but not yet by a TV.

Station connectivity is never treated as evidence that P2P is available. The
CLI and `tessera-castd` turn `SIGINT`/`SIGTERM` into a graceful session stop, so
a group formed for the session is deactivated instead of being left on the sink.

## Commands

```text
tessera-cast probe
tessera-cast discover [--settle <seconds>] [--port <port>]
tessera-cast doctor [--settle <seconds>] [--port <port>]
tessera-cast cast|serve [--video-formats <value>] [options]
tessera-cast record [-o|--output <path>] [--fps <fps>] [--virtual|--mirror] [-d|--duration <seconds>]
tessera-cast handshake [--video-formats <value>] [options]
tessera-cast sink [--connect <addr>] [--rtp-port <port>] [--profile <generic|rs10|redmi-a75>] [--play] [--duration <secs>] [--max-packets <count>] [--dump-ts <path>] [--expect-audio]
tessera-cast formats "<value>"
tessera-cast help
```

With no subcommand, `probe` runs. **The source is the RTSP server**: `cast` and
`handshake` listen on the control port (7236 by default) and the sink connects to
them. Neither command ever dials the sink.

### `probe`

Reports each half separately and exits with the stage-gate status. It is strictly
read-only: it never enables a P2P adapter, never starts a scan, and never writes
a property. Enabling P2P is a later stage's action, not a diagnostic side
effect.

Every line is one of three verdicts, and the distinction is load-bearing
(`[INV-ARCH-83]`):

| Verdict | Meaning |
|---------|---------|
| observed | The capability was seen. |
| absent | The capability is conclusively missing. |
| unverified | The probe could not look — a permission wall, a missing tool, an unsupported interface. **Never** reported as available. |

What it inspects:

- **Radio** — the readiness of Kestrel and NetworkManager P2P devices.
  One ready device suffices. When no device is ready, a failed inspection
  keeps the overall result indeterminate.
- **Pipeline:** a VA-API H.264 `VAEntrypointEncSlice` entry point (via
  `vainfo`), a PipeWire daemon socket in `XDG_RUNTIME_DIR`, and the session
  bus's `org.freedesktop.portal.Desktop`.
- **Inbound RTSP:** whether the host firewall accepts tcp/7236 from the P2P
  interface. A dropping input policy is a definite blocker, because the sink's
  connection is discarded before any protocol runs.

A definite absence in either half outranks an unknown in the other, because an
absence is actionable and an unknown is not.

| Exit status | Meaning |
|-------------|---------|
| `0` | Both halves present. |
| `1` | A half is definitively absent. |
| `2` | Indeterminate — something could not be inspected. |

`2` is never a success. A gate that treats it as one is using the tool wrong.

## `discover`

An **action**, unlike `probe`: it registers this
machine as a Wi-Fi Display **source**, requests discovery, and lists the peers it
found with the reason each one is or is not castable. It restores the P2P switch
and unregisters on exit, so a diagnostic leaves the radio as it found it.

`--settle` is how long discovery is given to accumulate peers before they are
read; discovery is asynchronous, so reading immediately reports the previous
run's list. `--port` is the **source's RTSP control port** advertised to sinks
(default 7236), not the RTP port.

The caster advertises only the source role and listens for the sink on its RTSP port.

| Exit status | Meaning |
|-------------|---------|
| `0` | At least one castable sink. |
| `1` | The run failed; the message names why (for example `not authorized`). |
| `3` | The run worked but found no castable sink — open the sink's Screen Mirroring mode. |

### Radio requests

Kestrel uses `SetWfdSubelements`, `Find`, then `Connect` on a P2P-capable
device. NetworkManager uses `StartFind` and supplies the WFD information
elements when activating a volatile peer profile with
`AddAndActivateConnection2`.

## `doctor`

```bash
cargo run -p tessera-cast --bin tessera-cast -- doctor [--settle 8] [--port 7236]
```

One evidence report for a hardware session: the probe's half-by-half verdict,
the **inbound firewall** verdict with the exact ingress rule when blocked, and a
live discovery pass with every peer's castability and reason. When a castable
sink is found it prints the exact `cast` command to run next.

It exits `0` only when the probe reports no blocker, `2` when something could not
be inspected, and `1` otherwise — so a support script can branch without parsing
text.

## `handshake`

```bash
cargo run -p tessera-cast --bin tessera-cast -- handshake [--video-formats <value>] \
    [--peer <needle>] [--bind 0.0.0.0] [--port 7236] [--settle 4] [--timeout 60]
```

A **diagnostic**, not a caster: it binds the source's control port, registers the
source with the selected provider, optionally forms a P2P group with `--peer`, waits for the sink
to connect, completes the WFD exchange (M1–M6, with the `SETUP` trigger in M5 on
the source-driven path), and prints the full traced exchange. **No media is
sent**, so a sink will not show frames — this proves the negotiation only. The
sink connects as the RTSP client. The CLI waits for its `OPTIONS` by default.
Use `--opening source` to send the first `OPTIONS` after accepting the connection.

With no override the source selects one progressive timing from the
receiver’s reported H.264 descriptors. The validated 720p30 value is the
fallback when capabilities are absent. A different `--video-formats` value
can prefer a compatible descriptor in automatic mode.

`--peer` targets a discovered peer by substring matching its name, MAC address,
or D-Bus path. If the peer is not yet connected, `handshake` triggers P2P group
formation through the selected P2P provider. The sink's IP is optional because
the source learns it from the accepted connection.

The run is bounded three ways, and each bound reports a different `outcome` line:

| Outcome | Meaning |
|---------|---------|
| `sink accepted the handshake` | The exchange completed; the sink will `SETUP` the given URL |
| `sink stopped answering` | The peer went silent before the socket timeout |
| `sink closed the connection` | The peer closed, with the message count |
| `sink tore the session down` | The peer sent `TEARDOWN` |
| `message budget exhausted` | The peer answered without ever concluding |

### The firewall is part of the session

Because the sink dials the source, the host's input policy must accept tcp/7236
from the P2P interface. `probe` reports this as a blocker and both commands warn
with the exact rule, for example:

```bash
sudo nft add rule inet filter input iifname "p2p-*" accept
```

A dropping input policy silently discards the sink's SYN; the failure looks
exactly like a sink that never answered, which is the misdiagnosis this check
exists to prevent.

## `cast`

```bash
cargo run -p tessera-cast --bin tessera-cast -- cast [--video-formats <value>] \
    [--peer <needle>] [--bind 0.0.0.0] [--port 7236] [--rtp-port 19000] \
    [--source desktop|pattern | --motion-kbps RATE] [--opening sink|source] [--fps 30] \
    [--video-policy auto|quality|motion|low-latency] [--video-peak MBPS] \
    [--audio] [--audio-source system|microphone] [--audio-bitrate 128] \
    [--no-radio] [--duration SECONDS] [--max-frames COUNT] [--timeout 60]
```

`serve` is accepted as an alias for `cast`. `--no-radio` skips P2P radio
control for loopback or pre-established network testing.

Serves a WFD session and streams live H.264. It binds the control port **before**
discovery, registers itself with that port, forms the P2P group with `--peer`,
waits for the sink to connect, completes the exchange (M1–M6; the source-driven
path puts the `SETUP` trigger in M5), answers the sink's `SETUP` with a
`Transport` header, and on `PLAY` delivers MPEG-2 Transport Stream packets over
RTP (RFC 2250, payload type 33) to the sink's negotiated port.

Use `--video-policy auto|quality|motion|low-latency` and optionally
`--video-peak 1..20` (Mbit/s) for desktop sessions. For example,

```bash
tessera-cast cast --peer "RS 10 Ultra" --source desktop --video-policy low-latency --duration 24
```

Leave the peak unset to enable [live adaptation](../adr/0335-live-capture-feedback.md)
for both DMA-BUF and SHM. A manual peak pins the encoder budget within
the receiver ceiling. An explicit timing prevents deliberate skipping.
With automatic timing and advertised skip support, persistent encoder
overload or network pressure at the bitrate floor can reduce sampling
to every second, third or fourth picture within the receiver limit.
The nominal mode stays unchanged. Video-only low-latency mode uses a
100 ms minimum PTS lead. Grouped audio and other modes retain a 250 ms
minimum. Decoder hints can raise these floors.

Build and update `tessera-cast-capture` with the caster. With IPC 49
Atrium changes the compositor cap in place and pauses idle consumers.
Older portals may continue producing at their original capture cap.

The CLI and daemon accept `--fps` from 1 through 120 for casting.

`--source` selects the video source:
- `desktop` (default): Requests a monitor capture session from `org.freedesktop.portal.ScreenCast`,
  scales the desktop to the selected progressive CEA, VESA or HH resolution and uses its frame rate
  for encoding and RTP pacing. For example, 720p30 overrides the desktop size and `--fps`.
  Both capture paths use Constrained Baseline for WFD profile 01 and High for 02.
  If a custom format has no unique supported mode or profile, capture uses Main, `--fps` and the desktop
  size, falling back to 1920×1080 when either dimension exceeds that limit. Frames are encoded via
  VA-API (`/dev/dri/renderD128`, Intel iHD `VAEntrypointEncSlice`). The helper
  offers DMA-BUF with VA-API VPP first and mapped RGB with libswscale
  second on the same PipeWire link. A negotiation failure can invalidate
  the producer node. If startup fails, the caster also tries mapped RGB
  alone so a missing VPP context need not block capture. Denied consent
  or failure of both paths ends the request.
- `pattern`: Directly streams the self-contained 1280x720 30fps SMPTE color bars H.264 test pattern
  with zero desktop or portal dependency.

For a moving synthetic image, use `--motion-kbps 3000` with `cast`.
The allowed VA-API peak is 250–20000 kbit/s. The diagnostic opens no
desktop or audio sources and cannot be combined with `--source`, `--audio`,
`--ts-file` or `--video-peak`. It negotiates the receiver's preferred
compatible mode by default. A specific non-default `--video-formats`
descriptor requires its timing and profile to match. The source rejects
a test rate above the receiver's reported maximum throughput. Desktop
capture limits the peak to that ceiling when supplied.

To verify locally, run these commands in separate terminals.

```bash
target/debug/tessera-cast cast --no-radio --bind 127.0.0.1 --opening source --motion-kbps 3000 --duration 6
target/debug/tessera-cast sink --profile redmi-a75 --play --duration 7
```

During streaming:
- Emits PAT and PMT tables every 100 ms (and on the first frame) to maintain
  transport stream sync; the source's media sender is bound to the P2P local
  address and the advertised `server_port` (19002).
- Services incoming RTSP control messages (such as keep-alive `GET_PARAMETER` or
  sink-initiated `TEARDOWN`) without disrupting frame pacing.
- Delivers video access units paced at the configured frame rate, with RTP
  packets paced across the frame interval.
- Sends an RTCP SR/SDES every second from 19003 to the sink's 19001.
- Stops when the sink tears the session down; the sink owns `TEARDOWN`.

### Audio (opt-in)

Audio is off unless explicitly enabled. With `--source desktop`, `--audio`
captures the selected PipeWire node, encodes AAC-LC 48 kHz stereo with ffmpeg,
and interleaves it into the same MPEG2-TS/RTP flow. With `--source pattern`,
`--audio` synthesizes a self-contained AAC test tone without PipeWire. The
source negotiates AAC in M4/M5; if the sink has no AAC it stays video-only and
emits `AudioUnavailable`.

- `--audio-source system` (default): the default sink's monitor, i.e. desktop
  output. The capture stream declares `stream.capture.sink=true`; without it
  PipeWire links the stream to the default *microphone*, because a sink is an
  output-direction node.
- `--audio-source microphone`: the default source.
- `--audio-bitrate 128`: AAC kbit/s, 32..=512.

The default sink must not be muted. The capture is opt-in because it is a
privacy decision. The Control Center uses the same settings from `[cast]`.
See [Miracast Source §7.5](../explanation/miracast-source.md#75-audio).

### Development diagnostics

`--ts-file <PATH>` and `--ts-seconds <SECONDS>` send a pre-muxed MPEG-TS file
through the real RTSP/P2P/RTP/RTCP path. They exist to A/B a known-good muxer
against the built-in one, not as a product media source. `TESSERA_CAST_DUMP_TS`
and `TESSERA_CAST_DUMP_AUDIO` write the live TS/AAC for one session; they are
bring-up diagnostics, not stable configuration.

## `record`

```bash
cargo run -p tessera-cast --bin tessera-cast -- record [-o|--output <path>] [--fps <fps>] \
    [--virtual|--mirror] [-d|--duration <seconds>]
```

Records a ScreenCast portal session to a local video file. Prefers the
`tessera-cast-capture` helper with DMA-BUF or mapped RGB (remuxing Annex-B H.264
output with `ffmpeg -c:v copy`) and falls back to `gst-launch-1.0` + `ffmpeg`
SHM encoding when unavailable. `--virtual` requests a virtual extend output;
`--mirror` captures an existing monitor.

## `sink`

```bash
cargo run -p tessera-cast --bin tessera-cast -- sink [--connect <addr>] [--rtp-port <port>] \
    [--profile <generic|rs10|redmi-a75>] [--play] \
    [--duration <secs>] [--max-packets <count>] [--dump-ts <path>] [--expect-audio]
```

A scripted **sink client**, for exercising a source with no television: it
connects to `--connect` (default `127.0.0.1:7236`), sends `OPTIONS` first, asks
for the source's parameters, requests a session, and with `--play` continues
through `SETUP`/`PLAY` and optionally receives RTP.

Use `--profile rs10` to replay the RS 10 Ultra video capability list with
the Stagefright handshake. Neither fixture models physical radio pauses.

With `--profile redmi-a75`, the sink models the observed quirks of the
Stagefright/Android 10 sink (source-driven M1–M6, interleaved M2 `OPTIONS`,
strict M3/M4/M5 checks) and runs the media-plane verifier over received
RTP/MPEG-2 TS packets: `--duration` and `--max-packets` bound capture,
`--dump-ts` saves the raw `.ts` stream for offline inspection, and
`--expect-audio` fails if no AAC ADTS frames arrive.

## `formats`

```bash
cargo run -p tessera-cast --bin tessera-cast -- formats "<wfd_video_formats value>"
```

Prints the recommended M4 descriptor, selected receiver latency and frame
control capabilities, and compatible progressive timings
for a supported advertisement. Comma-separated codec descriptors are
evaluated independently. A single descriptor also gets a diagnostic token
listing with offsets, field widths and bits.

## `tessera-castd`

The long-lived out-of-process service (ADR-0188, ADR-0192). The compositor
starts and supervises it; the control center renders the `CastStatus` snapshots
it pushes. It owns discovery and sessions, so chrome never opens a P2P device, never
spawns a caster, and never kills a process by name.

```bash
tessera-castd [--socket PATH] [--video-formats FMT] [--port 7236] \
    [--rtp-port 19000] [--settle 4] [--timeout 60] [--fps 30] \
    [--source desktop|pattern | --motion-kbps RATE] [--opening sink|source] \
    [--audio] [--audio-source system|microphone] [--audio-bitrate 128]
```

- Socket: `$XDG_RUNTIME_DIR/tessera-castd.sock`, mode `0600` inside the user's
  runtime directory. It refuses to replace a non-socket path.
- `--video-formats` defaults to the hardware-validated 720p30 value; an empty
  value makes the service refuse `Connect` with a named reason rather than
  inventing a bitfield.
- Discovery runs only while a surface asked for it. Starting a session stops
  discovery first and waits for exclusive access to the P2P device.
- Each frame carries a four-byte big-endian length followed by JSON.
  Send `Hello { version: 2 }` once and check the version in `HelloAck` before
  sending commands. A version mismatch closes the connection.
- `Subscribe` sends the current status and subsequent snapshots once per
  connection. Slow readers can be disconnected when the 16-event queue
  fills or a write times out. Reconnect and subscribe to resume.
- Commands include `StartDiscovery`, `StopDiscovery`, `Connect { sink, video }`,
  `Disconnect { session }` and `Shutdown`. The compositor resolves the receiver
  policy on each connection. The service reports `Status { status }` and
  `Error { message }`.

The compositor passes the `[cast]` configuration (`video_formats`, `source`,
`opening`, `audio`, `audio_source`, `audio_bitrate_kbps`, `fps`, ports, settle,
timeout) when it launches the service; `--video-formats` remains for manual runs.
See [`config.md`](config.md#cast).

## Hardware validation

The reference Skyworth A3F completed the exchange end-to-end: the source drove
M1–M6, the sink answered with `SETUP`, the source replied with `Transport` and
`Session`, the sink sent `PLAY`, and the source delivered **300 frames /
4,784,680 bytes** at 720p30. **The TV displayed the test pattern** (color bars,
circles, squares). The three requirements this sink exposed are:

1. `wfd_trigger_method: SETUP` must be in the **M5** parameter body; a separate
   source `SETUP` request (M7) is ignored and the sink closes.
2. The `SETUP` 200 response must include `Transport` (echoing `client_port` and
   adding `server_port`); without it the sink closes after one frame.
3. RTP must be sent from the advertised `server_port` (19002) and the P2P local
   address. An ephemeral source port produced no display even though the same
   TS/H.264 decoded locally.

The `tessera-castd` control path (`StartDiscovery` → `Connect`) reached the
`Streaming` state against the same TV. The source sends RTCP sender reports; the
reference TV does not send receiver reports. Audio is implemented as an opt-in
path (PipeWire → AAC-LC → same TS/RTP); the TV plays it, with a few remaining
all-IDR-pattern clicks. The video encoding and the TS muxer/SDT are still
separate suspects; desktop capture and the compositor UI click remain the
product checks.

HDCP and UIBC are recorded non-goals. Audio is opt-in and implemented; see
[Miracast Source](../explanation/miracast-source.md#75-audio). HDCP-less
streaming means DRM-protected playback cannot be cast, and the refusal must be
explicit so it never looks like a bug.

