# tessera-cast

Tessera's Miracast source runs outside the compositor as an **optional
compile-time module** ([ADR-0338](../../docs/adr/0338-optional-miracast-module.md)).
It is excluded from default workspace builds and default installs. To build
Tessera with Miracast enabled:

```bash
cargo build --locked -p tessera -p tessera-settings --features miracast
cargo build --locked -p tessera-cast -p tessera-cast-capture
```

The service owns discovery, P2P groups and streaming. Desktop capture goes
through the ScreenCast portal. Audio requires explicit opt-in.

## Entry points

- `tessera-cast` runs diagnostics, a single session, the scripted receiver
  or a local recording. See the [command reference](../../docs/reference/tessera-cast.md).
- `tessera-castd` serves the compositor on a per-user socket. The compositor
  resolves [receiver preferences](../../docs/reference/config.md#cast) and
  sends them in `Connect`. The daemon owns recent receiver reports and
  automatic rate estimates. See the [service protocol](../../docs/reference/tessera-cast.md#tessera-castd).
- Live desktop capture requires the matching `tessera-cast-capture`.
  It imports PipeWire DMA-BUF or mapped RGB for the same VA-API encoder.
  The GStreamer fallback belongs to local recording.

## Session flow

1. `session.rs` binds the RTSP listener before discovery. The system Wi-Fi
   authority handles P2P through Kestrel or NetworkManager.
2. The receiver opens TCP to the source. The CLI defaults to waiting for
   the receiver's first `OPTIONS`. The service defaults to sending it.
3. `wfd/session.rs` handles RTSP messages. `wfd/video.rs` selects one
   progressive mode within a receiver codec descriptor. The validated
   720p30 default applies when the receiver omits capabilities. An empty
   intersection stops negotiation. See [ADR-0330](../../docs/adr/0330-miracast-video-policy.md).
4. `media/desktop.rs` configures scaling and encoding. `media/stream.rs`
   maintains RTSP while sending H.264 and optional AAC in MPEG-2 TS over RTP.
   The diagnostic pattern has a separate source.

## Verification

Run the scripted tests with `cargo nextest run --locked -p tessera-cast`.
For a manual loopback check, build both binaries and run the following
commands in separate terminals. This uses neither the radio nor desktop capture.

```bash
cargo build --locked -p tessera-cast --bins
target/debug/tessera-cast cast --no-radio --bind 127.0.0.1 --source pattern --max-frames 30
```

```bash
target/debug/tessera-cast sink --connect 127.0.0.1:7236 --play
```

The [architecture and hardware results](../../docs/explanation/miracast-source.md)
distinguish a displayed pattern from live desktop and audio validation.
Use the [maintainer runbook](../../docs/dev/guides/runbooks/miracast.md) for
receiver-specific checks, firewall diagnostics and release evidence.
