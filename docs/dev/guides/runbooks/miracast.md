# Miracast Bring-up & Operational Runbook

> **Optional / Frozen module ([ADR-0338](../../../adr/0338-optional-miracast-module.md)):**
> `tessera-cast` and `tessera-cast-capture` are opt-in compile-time modules
> excluded from default workspace builds and installs. This runbook applies only
> when building with `--features miracast` and `-p tessera-cast -p tessera-cast-capture`.

**Audience:** Engineers maintaining, troubleshooting, or extending `tessera-cast`
(see [Runbook Standards](../../standards/runbooks.md)).

This runbook records real-world hardware verification environments, protocol
invariants, hardware quirks, diagnostic recipes, and regression checklists for
Wi-Fi Display (Miracast) casting.

The architectural explanation is in
[`docs/explanation/miracast-source.md`](../../../explanation/miracast-source.md). Decisions
are recorded in [ADR-0192](../../../adr/0192-first-party-miracast-caster.md) and
[ADR-0191](../../../adr/0191-casting-p2p-belongs-to-the-system-wifi-authority.md).

## The one rule

> **A local decode is not a sink display. A `200 OK` is not a session. A
> `Streaming` state is not a picture. A picture is not audio.**

Every claim needs the right evidence:

| Claim | Minimum evidence |
|-------|------------------|
| The exchange is correct | the real sink accepts `SETUP`/`PLAY` and the source sends frames |
| The video path works | the real sink **displays** the pattern/desktop |
| The audio path works | the real sink **plays** the tone/music |
| A test pattern is not the product | the desktop path is tested separately |
| A capture/mux is valid | `ffprobe`/`ffmpeg` decode the exact capture; a TV outcome still needs the TV |
| A network problem is a caster bug | the live radio/interface combinations and the station link say so |

## Reference environment

| Item | Value |
|------|-------|
| Sink | Skyworth A3F_99E, `stagefright/1.2 (Linux;Android 9)` |
| Sink M4 video | `38 00 01 01 f9cf94a0 00000000 00000000 00 0000 0000 00 none none` |
| Sink M4 audio | `AAC 00000001 00` |
| Sink M4 RTP | `RTP/AVP/UDP;unicast 19000 0 mode=play` |
| P2P | TV is GO `192.168.49.1`; source is a client `192.168.49.x` |
| Sink quirk | exits Screen Mirroring after a failed/ended session; re-enable before every test |
| Sink audio sanity | phone → TV casting **does** play audio |
| Host Wi-Fi | Record the active P2P provider, driver version, station and group frequencies. Use `iw` to inspect concurrency. |

The reference TV's phone-cast audio is the control experiment that proved the
sink's audio path itself is functional. Without that, every source-side audio
experiment is uninterpretable.

## Case index

| ID | Failure |
|----|---------|
| L-001 | Direction inverted: source is the RTSP server |
| L-002 | A sink without a WFD port is still castable |
| L-003 | Session-less `TEARDOWN` is a reset |
| L-004 | The reference sink needs source-driven M1–M6 |
| L-005 | The trigger must be inside M5 |
| L-006 | `SETUP`'s 200 must name the transport |
| L-007 | RTP must leave from the advertised source port |
| L-008 | Never invent `wfd_video_formats` |
| L-009 | The persistent firewall is not the live firewall |
| L-010 | PAT/PMT every second is not enough |
| L-011 | One tiny audio PES per frame is an outlier |
| L-012 | The TS tail packet can underflow |
| L-013 | Our first SDT made the sink worse |
| L-014 | PIDs/PCR aligned, clicks stayed |
| L-015 | The 16 s tone missed the capture start |
| L-016 | The default sink was muted |
| L-017 | Pre-roll/first-group flush reduce startup underruns |
| L-018 | RTCP SR is sync, not audio data |
| L-019 | Isolating a P2P group-formation failure |
| L-020 | P2P/station concurrency is driver-dependent (measured) |
| L-021 | Do not capture a phone with monitor mode |
| L-022 | The Control Center must not fabricate state |
| L-023 | Shell quoting creates fake protocol failures |
| L-024 | Low frame rate: measure the layer before tuning |
| L-025 | Keep capability probes passive |
| L-026 | The WFD Device Information bits were misread |
| L-027 | A system-wide P2P profile is refused |
| L-028 | Failure paths leaked the P2P group |

## Case files

### L-001 — The direction was inverted

- **Symptom:** the caster tried to connect to the TV's 7236; the TV never
  connected back.
- **Root cause:** Miracast makes the **source the RTSP server**. The sink is the
  client. The source listens on 7236 and the sink connects.
- **Fix:** `cast`/`handshake` listen; `sink` is the scripted client. Removed the
  source-dials-sink path, `--host`/`--listen`, and the neighbour-table endpoint
  resolver.
- **Guardrail:** any code that makes the source dial the sink's 7236 is a
  different protocol. The sink's IP arrives with the accepted TCP connection.

### L-002 — A sink without a WFD port is still castable

- **Symptom:** the reference TV advertised `Sink=true` but no WFD `Port`; the
  endpoint resolver rejected it with `NoPort`.
- **Root cause:** in the correct direction the **source** owns the control
  port. The sink does not need to advertise one.
- **Fix:** remove the port requirement; the source advertises its own 7236 and
  waits.
- **Guardrail:** "no RTSP port" is not a castability blocker.

### L-003 — A session-less `TEARDOWN` is a reset, not the end

- **Symptom:** the TV connected, sent `TEARDOWN` with an empty `Session:`, and
  the source closed.
- **Root cause:** the sink was clearing a stale session and expected the source
  to continue.
- **Fix:** answer the `TEARDOWN` and open the exchange; keep the connection.
- **Guardrail:** do not treat every `TEARDOWN` as terminal; inspect the
  `Session` header and the phase.

### L-004 — The reference sink needs the source to drive the exchange

- **Symptom:** after the sink's first `OPTIONS`, the TV waited exactly ~30 s
  and closed; the source was only answering.
- **Root cause:** this Android 9 sink tolerates the documented sink-first order
  but expects the source-driven M3/M5 path in practice.
- **Fix:** `--opening source` (and the `[cast] opening = "source"` default):
  source `OPTIONS` → `GET_PARAMETER` → `SET_PARAMETER`.
- **Guardrail:** keep the permissive responder for documented sinks; the
  source-driven path is a compatibility path, not a replacement for the state
  machine.

### L-005 — The trigger must be inside M5

- **Symptom:** after M5 the TV returned `200`, then closed. A separate source
  M7 `SET_PARAMETER wfd_trigger_method: SETUP` got **no response**; the TV
  closed without acknowledging it.
- **Root cause:** this sink consumes the trigger from the **M5 parameter body**.
- **Fix:** `wfd_trigger_method: SETUP` is part of the M5 body; no source M7.
- **Guardrail:** "the sink accepted M5" and "the sink acted on the trigger" are
  different facts. Do not treat an unanswered M7 as an accepted trigger.

### L-006 — SETUP's 200 must name the transport

- **Symptom:** the TV sent `SETUP`, the source replied 200 with only `Session`,
  the TV played **one frame** and closed.
- **Root cause:** the `SETUP` response lacked `Transport` (and a server port).
- **Fix:** echo the sink's `Transport` and append
  `server_port=19002-19003`; reply also carries `Session: 1`.
- **Guardrail:** `Session` alone is not a transport establishment.

### L-007 — RTP must leave from the advertised source port

- **Symptom:** after the SETUP fix, the source streamed 300 frames; the TV
  accepted the RTSP session but showed no picture. A local TS decode was valid.
- **Root cause:** the RTP sender used an **ephemeral** UDP source port while
  `SETUP` advertised `server_port=19002`. The sink filtered/dropped the packets.
- **Fix:** bind the media socket to the **RTSP local P2P address and port
  19002**; the trace now says
  `media: RTP 192.168.49.170:19002 -> 192.168.49.1:19000`.
- **Guardrail:** the media source port is part of the transport contract. A
  local `ffprobe` of the bytes proves the payload, not delivery.

### L-008 — Never invent `wfd_video_formats`

- **Symptom:** bring-up began with a four-byte placeholder `00 00 02 10` and
  later guessed 720p values; those runs closed after M5. The close was **not
  proven** to be the video bitfield.
- **Root cause of the closes:** the hard blockers were the M5 trigger (L-005),
  the SETUP transport (L-006), and the RTP source port (L-007). Separately,
  `wfd_video_formats` is a packed bitfield; an invalid value can fail
  indistinguishably from those problems.
- **Fix:** use the hardware-validated value
  `38 00 01 01 00000020 00000000 00000000 00 0000 0000 00 none none` as the
  default; for another sink, take its own M4 value. Empty values are rejected
  before the network.
- **Guardrail:** do not blame the bitfield until trigger/Transport/RTP-port and
  audio are excluded. The `formats` tool annotates; it does not solve the sink.

### L-009 — The persistent firewall is not the live firewall

- **Symptom:** the probe reported `BLOCKED` from `/etc/nftables.conf` while the
  TV connected successfully.
- **Root cause:** the persistent file had `policy drop`; the live ruleset
  admitted the P2P traffic. The probe read the wrong authority.
- **Fix:** read only the live ruleset; when it is unreadable, report
  **unverified** and do not borrow the file's verdict. `doctor` names a blocker
  only from live evidence.
- **Guardrail:** do not ask the user to add `nft` rules unless `doctor` proves a
  live block. The TV connecting to 7236 is proof that inbound works.

### L-010 — PAT/PMT every second is not enough

- **Symptom:** the TV played the pattern but the audio had frequent short
  gaps; a local decode was clean.
- **Root cause:** the home-grown TS emitted PAT/PMT once per second; the ffmpeg
  reference emits them every **100 ms**. The 1 s cadence was an outlier, but
  whether PSI cadence alone caused the gaps was not isolated.
- **Fix:** PAT/PMT every 100 ms (and on the first frame). This is the correct
  baseline; later A/B runs still had clicks, so it was necessary but not
  sufficient.
- **Guardrail:** compare PSI cadence against a known-good TS, not just the
  payload; do not claim it fixed audio until the A/B says so.

### L-011 — One tiny audio PES per frame starves some decoders

- **Symptom:** audio clicks/underruns with one AAC frame (≈21 ms) per PES.
- **Root cause:** the ffmpeg reference groups about **8 AAC frames per PES**;
  our per-frame PES was the outlier. Whether grouping alone caused the underruns
  was not isolated.
- **Fix:** group 8 ADTS frames per audio PES, PTS of the first frame. Keep it:
  it matches the reference and reduces the PES rate.
- **Guardrail:** do not revert to per-frame PES without a TV test.

### L-012 — The TS tail packet can underflow

- **Symptom:** generating our own TS panicked with "attempt to subtract with
  overflow".
- **Root cause:** a tail TS packet reserved the adaptation-field flags/length
  *after* choosing the payload; a 183-byte tail left negative stuffing.
- **Fix:** reserve the adaptation overhead before choosing the payload chunk
  (`base_capacity - 2` for a tail; the first PCR packet already reserves 8).
- **Guardrail:** every access unit size must be tested, especially the tail;
  `debug_assert_eq!(packet.len(), 188)` is not optional.

### L-013 — SDT is present in the reference, but our first SDT made it worse

- **Symptom:** adding an SDT (PID `0x11`, 60/30 s) produced **more** frequent
  audio clicks on the reference TV, despite matching the reference table count.
- **Root cause:** not fully identified. The first implementation emitted the SDT
  before PAT/PMT; the exact difference from ffmpeg (content, order, or service
  descriptor) was not established. The SDT is not required for PES decode.
- **Fix / current state:** do **not** emit the SDT in production. The reference
  ffmpeg TS has one; keep it in the comparison corpus. Revisit only with a
  capture and a byte-level diff of the SDT section.
- **Guardrail:** "the reference has it" is not enough; adding a PSI table can
  trigger demuxer resets. One-change-at-a-time and listen.

### L-014 — PIDs and PCR cadence were aligned; the clicks stayed

- **Symptom:** after aligning video/audio PIDs to `0x100/0x101`, PCR to 100 ms,
  audio PES to 176, audio packets to 2815, the TV still clicked.
- **Root cause:** **not isolated.** `ours_low.ts` (our muxer + a single-IDR
  video) and `ref_small.ts` (ffmpeg mux + x264 P-frames) differ in **two**
  variables: the video encoding/bitrate and the muxer (including our absent
  SDT). The click reduction in `ref_small.ts` does not prove which one matters.
- **Lesson:** the all-IDR test pattern is a poor audio test. Validate audio on
  the desktop P-frame path. To isolate the muxer, remux the reference P-frame
  video with our `TsMuxer` and compare; do not declare the video encoding the
  cause from this pair alone.
- **Guardrail:** one variable at a time. `ours_low` vs `ref_small` is not a
  single-variable test.

### L-015 — The 16-second one-shot tone was before the capture started

- **Symptom:** "no audio at all" in live runs; the dumped AAC was `-91 dB`
  (silence), while the same file played fine locally.
- **Root cause:** the test played a 6 s tone at t=16 s; `settle 12` + P2P group
  + RTSP + `PLAY` took longer, so `AacCapture` (started after `PLAY`) missed the
  tone entirely.
- **Fix:** play a **60 s continuous tone from the start**, or start the capture
  before the handshake and pre-roll; the live dump became 488 KB with a
  `-31.6 dB` tone.
- **Guardrail:** when testing capture, the signal must span the capture start.
  A silent capture is not proof of a broken sink or codec.

### L-016 — The default sink was muted

- **Symptom:** local `pw-play` seemed fine, but the source captured silence; the
  `wpctl` sink showed `MUTED`.
- **Root cause:** the monitor of the default sink was muted (or the default sink
  changed).
- **Fix:** `wpctl set-mute @DEFAULT_AUDIO_SINK@ 0`; verify the default sink id
  with `wpctl status`; the source resolves `@DEFAULT_AUDIO_SINK@` at capture
  start.
- **Guardrail:** always check the default sink and mute state before an audio
  test; do not debug AAC while capturing silence.

### L-017 — Pre-roll and first-group flush reduce startup underruns

- **Symptom:** the tone was continuous after the start, but the first two or
  three audio moments had short blanks.
- **Root cause:** the sink's audio decoder started on an empty pipe; the first
  8-frame audio PES arrives ~170 ms after capture start.
- **Fix:** start `AacCapture` **before** the RTSP handshake (small pre-roll) and
  flush the first partial audio group on the first video frame. A 1.5 s
  `MEDIA_START_PTS` lead matches the ffmpeg reference's ~1.4 s start.
- **Guardrail:** startup gaps are different from steady-state gaps. Measure
  them separately; do not "fix" the steady state by changing startup code.

### L-018 — RTCP SR is for sync, not audio data

- **Symptom:** with audio enabled, some runs were silent even after a valid
  handshake; the capture dump showed silence (L-015/L-016). Adding RTCP SR did
  not change that silence.
- **Root cause:** the silence was the capture/timing/mute path, not RTCP. RTCP
  does not carry audio; it provides the NTP/RTP clock relationship, and the
  source was also sending no SR.
- **Fix:** send a compound SR + SDES(CNAME) from 19003 to 19001 every second;
  parse RR if a sink sends one. The reference TV sends **no RR**.
- **Guardrail:** do not use RTCP to explain or fix a silent capture. Missing RR
  is not proof of no packet loss, and a sink that sends no RR cannot be used as
  a loss meter.

### L-019 — Isolating a P2P group-formation failure

Check which provider owns the device with `tessera-cast probe`. Record
the peer address and negotiation result from the selected service before
examining RTSP. If the group never forms, inspect radio and driver logs
alongside the service log. A successful discovery only confirms visibility.
### L-020 — P2P/station concurrency is driver-dependent (measured)

- **Symptom:** while casting, normal Wi-Fi/network connectivity appeared lost.
- **Root cause:** Wi-Fi Direct P2P uses the same physical adapter. The outcome
  depends on the driver's interface combinations and channels, not on the caster.
- **Reference-host evidence:** `iw list` reports
  `managed <= 2`, `P2P-client/GO <= 1`, `P2P-device <= 1`, `#channels <= 2`.
  In a live 60-frame P2P session the P2P ran on channel **11** while the station
  stayed on channel **6**. During the **~6 s group formation window** the station
  was disconnected: AP/internet pings failed and existing TCP sessions could
  stall. After the station reassociated, AP/internet pings succeeded for the
  rest of the session. The teardown transition was not separately measured.
  Record group formation and steady-state traffic separately. The outage
  measured on this setup does not establish the behavior of another provider.
- **Fix:** if a brief, real outage is acceptable, the single radio works in the
  steady state. For uninterrupted networking, use **Ethernet**, a **second Wi-Fi
  adapter** dedicated to P2P, or a second machine. Check `iw list` and the actual
  P2P/AP channels on the target adapter; do not assume this matrix applies
  everywhere.
- **Guardrail:** measure both the transition and the steady state. ADR-0191
  assigns P2P to the system Wi-Fi authority; the caster does not own the station.

### L-021 — Do not capture a phone with monitor mode

- **Symptom / question:** "how do I capture the phone's Wi-Fi Direct stream from
  the laptop?"
- **Root cause:** phone↔TV is a WPA2 P2P group; the laptop is not in that group.
  Monitor mode sees encrypted unicast frames; it cannot decrypt them without
  the group key.
- **Fix:** capture on a **source** device (a rooted Android with `tcpdump`; a
  Windows/Linux source with Wireshark/tcpdump), use ADB/root on the TV if
  available, or use a Linux live USB with GNOME Network Displays as a
  known-good source. A no-root phone can still answer the **phone-cast audio**
  question without a capture.
- **Guardrail:** do not spend time on monitor-mode captures of a WPA2 P2P group.

### L-022 — The Control Center must not fabricate state

- **Symptom:** the old UI set `connected=true`, `cast_streams=1`, and spawned a
  caster without the required formats; `pkill -f` stopped sessions.
- **Root cause:** the compositor guessed instead of consuming the service.
- **Fix:** `tessera-castd` owns discovery/sessions; `CastStatus` is the source of
  truth; Connect only when the service is available and the blocker is `None`;
  Stop uses the service session id; no `pkill`.
- **Guardrail:** no fake `connected`, no process-name lifecycle, no compositor
  P2P ownership.

### L-023 — Shell quoting creates fake protocol failures

- **Symptom:** `--opening needs a value`, `-bash: source: --: invalid option`,
  `--timeout needs a value`, and `$VF` not expanding.
- **Root cause:** line breaks split an option from its value; an environment
  assignment on the same command does not expand for that command.
- **Fix:** use a single line or correct `\` continuations; assign `VF=...` on
  its own line; do not use `VF=... ./binary --video-formats "$VF"` in one
  command.
- **Guardrail:** validate the exact command before diagnosing the protocol.

### L-024 — Low frame rate: measure the layer before tuning

- **Symptom:** eye-visible low FPS while casting.
- Measure source FPS as `frames_sent / duration`. Read the actual desktop
  mode from the `Miracast desktop` log. A selected progressive CEA mode takes
  precedence over `--fps`. Compare the pattern and desktop at the same rate.
- Set `RUST_LOG=info,tessera_cast::media::stream=debug` and compare the UDP
  and RTSP timings for a slow frame with the next picture's source wait.
  A blocked UDP send can delay the next picture even when capture is ready.
- **Radio:** the station and P2P share airtime even with two channels. Move the
  station to **Ethernet** or a second adapter; this also removes the ~6 s
  formation outage. Check the P2P channel/link (`iw dev`, `station dump`): 2.4
  GHz ch11 is the reference TV's GO; a 5 GHz P2P or a dedicated adapter can
  improve the link.
- **Then:** check the desktop portal/PipeWire/VA-API (pattern vs desktop,
  encoder bitrate/resolution), and compare the same content on a phone. Do not
  tune the caster's `fps` while the source is still on a 10 fps diagnostic, and
  do not blame the TV before the phone baseline.

### L-025 — Keep capability probes passive

A D-Bus method call can start a stopped service. This can put two network
managers in contention for the same adapter. Both radio adapters check
`NameHasOwner` before querying the service. Compare bus owners before and
after `probe`. No new service should appear and no scan should start.
### L-026 — The WFD Device Information bits were misread

- The initial decoder rejected the reference TV's raw NetworkManager `WfdIEs`.
- **Root cause:** `wfd::ie` read subelement lengths little-endian and the device
  role from bits 1–2 of the first octet. The field is a big-endian 16-bit
  bitmap: role in bits 1:0 (`00` source, `01` primary sink, `11` dual-role),
  session availability in bits 5:4.
- **Evidence:** the TV advertises `00 0006 0011 1c44 0032` — primary sink,
  available, port 7236, 50 Mbit/s. Kept as a test fixture.

### L-027 — A system-wide P2P profile is refused

- **Symptom:** `AddAndActivateConnection2: Settings.PermissionDenied:
  Insufficient privileges`, retried three times with advice to toggle the TV.
- **Root cause:** a profile without `connection.permissions` needs
  `settings.modify.system` (an admin prompt). `USER`/`LOGNAME` can be empty in a
  service environment, so the owner must come from the real uid.
- **Fix:** a volatile, user-owned profile (`settings.modify.own`); the owner is
  resolved from `/proc/self/status` + `/etc/passwd`. `NotAuthorized` is never
  retried and never blamed on the sink.

### L-028 — Failure paths leaked the P2P group

- **Symptom:** after a failed cast the sink's group could stay up.
- **Root cause:** each failure branch called `disconnect_peer` by hand; `?`
  returns after group formation (sink address, media socket, TS file) did not.
- **Fix:** a guard tears down a group the session formed on every exit path,
  and leaves a pre-existing group alone. `session::tests` covers each path.
- **Signals:** `SIGINT`/`SIGTERM` now set the session stop flag (signal-hook)
  for both the CLI and `tessera-castd`; the session unwinds through the guard
  instead of terminating between destructors.
  `tests/e2e/cast_networkmanager.rs::sigterm_after_group_formation_leaves_the_group`
  verifies the group is deactivated after the signal.

## Diagnostic playbook

### Local, no hardware

```bash
# protocol and media unit tests
cargo nextest run -p tessera-cast

# NetworkManager radio, session, and two-process cast against a fake
# NetworkManager on a private bus (needs dbus-daemon; no radio, no TV)
cargo nextest run -p tessera-tests -E 'test(cast)'

# SIGTERM after group formation must deactivate the group
cargo nextest run -p tessera-tests -E 'test(sigterm_after_group_formation)'

# real source ↔ scripted sink over a socketpair/loopback
# (the test suite does this; for a manual run use two shells)
./target/debug/tessera-cast cast --no-radio --bind 127.0.0.1 --source pattern --max-frames 30
./target/debug/tessera-cast sink --connect 127.0.0.1:7236 --play

# inspect a TS/AAC
ffprobe -show_streams /tmp/ref.ts
ffmpeg -i /tmp/ref.ts -map 0:a -af volumedetect -f null -
ffmpeg -i /tmp/live.aac -af "silencedetect=noise=-50dB:d=0.05" -f null -
```

### A/B against a known-good muxer

Generate a reference TS with ffmpeg, then use the `--ts-file` diagnostic to send
that exact TS through the real RTSP/P2P/RTP/RTCP path:

```bash
ffmpeg -loop 1 -i /tmp/pattern.png -f lavfi -i "sine=frequency=660:duration=30" \
  -t 30 -c:v libx264 -profile:v baseline -pix_fmt yuv420p -r 30 -g 30 \
  -c:a aac -ar 48000 -ac 2 -b:a 128k -f mpegts /tmp/ref.ts

./target/debug/tessera-cast cast --peer 创维 --opening source \
  --video-formats "38 00 01 01 00000020 00000000 00000000 00 0000 0000 00 none none" \
  --ts-file /tmp/ref.ts --ts-seconds 30
```

- `ref.ts` continuous, `ours.ts` clicking → inspect the muxer/TS.
- both clicking → video/encoder/bitrate or the sink, not the audio capture.
- `--ts-file` keeps the handshake, P2P, RTP, RTCP, and pacing identical; that is
  the point.

The bring-up tree also accepts `TESSERA_CAST_DUMP_AUDIO=/path/aac` and
`TESSERA_CAST_DUMP_TS=/path/ts` for one live session. These are diagnostic
switches, not product features; remove or gate them once the media path is
settled.

### Live hardware

```bash
# Real NetworkManager station snapshot/scan and P2P discovery. These are
# ignored by default because they need a running service and radio.
cargo nextest run -p tessera-network-system --run-ignored only \
  -E 'test(live_)' --no-capture
cargo nextest run -p tessera-tests --run-ignored only \
  -E 'test(live_)' --no-capture

# The TV must be in Screen Mirroring; it exits after each session.
./target/debug/tessera-cast doctor
./target/debug/tessera-cast cast --peer 创维 --opening source \
  --source pattern --video-formats "<value>" \
  --audio --fps 10 --max-frames 300 --timeout 30
```

- Use a **60 s continuous tone** or start the tone after `sink accepted`; a
  16 s one-shot can miss the capture start.
- `wpctl status` / `wpctl set-mute @DEFAULT_AUDIO_SINK@ 0`; the default sink must
  not be muted.
- The trace (`SessionEvent::Trace`) contains the exact M1–M6/SETUP/PLAY bytes.
- `media: RTP <local>:19002 -> <sink>:19000` confirms the source port.
- `rtcp rr:` lines appear only if the sink sends receiver reports; the reference
  TV does not.
- The TV's RTSP/session may end with `reached frame limit`; that is normal.

### Radio and network

```bash
wpctl status
iw list | sed -n '/valid interface combinations/,/^$/p'
iw dev
```

Install `iw` if absent before claiming a concurrency diagnosis. A second
Wi-Fi adapter or Ethernet is the robust fix.

### Capturing a known-good phone source

- Rooted Android: push a static `tcpdump`, capture on `any`/`p2p-wlan0-0`
  while casting, pull the pcap.
- Windows PC as the source: Wireshark on the Microsoft Wi-Fi Direct Virtual
  Adapter; filter `tcp.port == 7236 || (udp.port >= 19000 && udp.port <= 19010)`.
- Linux known-good source: GNOME Network Displays (or `gst-rtsp-server-wfd`)
  plus `tcpdump` on the local interface.
- No-root phone: PCAPdroid may not see system WFD media; do not rely on it.
  The phone-cast audio test still answers whether the TV's sink audio works.
- Monitor mode on the laptop is not a solution for a WPA2 P2P group.

## Do-not-regress checklist

- [ ] Source is the RTSP server; sink connects; the source never dials 7236.
- [ ] A sink without a WFD port is castable.
- [ ] Session-less `TEARDOWN` is answered and the exchange continues.
- [ ] Source-driven M1–M6 is available for the reference Android sink.
- [ ] The SETUP trigger is in the **M5 body**, not a separate M7.
- [ ] `SETUP` 200 carries `Session` **and** `Transport` with `server_port`.
- [ ] RTP is sent from the P2P local IP and the advertised **19002**.
- [ ] `wfd_video_formats` is never invented; empty values are rejected.
- [ ] PAT/PMT every 100 ms; audio PES groups 8 AAC frames.
- [ ] TS tail adaptation reserves its overhead; every packet is 188 bytes.
- [ ] RTCP SR is sent from 19003 to 19001; RTCP RR is parsed if present.
- [ ] Audio is opt-in; the sink's AAC is echoed; no audio claim without
      `AudioActive`.
- [ ] Audio capture resolves the default sink; mute/volume is a test precondition.
- [ ] Startup tests use a signal that spans the capture start, not a one-shot.
- [ ] The test pattern's all-IDR video is not used to judge the desktop audio.
- [ ] Firewall verdicts use the live ruleset; otherwise `unverified`.
- [ ] No fake `connected`, no `pkill`, no compositor P2P ownership.
- [ ] The TV is re-enabled after each failed session.
- [ ] A/B one variable at a time; keep the exact commands and evidence.

## Open questions

1. **Audio clicks on the test pattern.** `ref.ts`/`ref_small.ts` are continuous
   or near-continuous; `ours_low.ts` (single-IDR video) is worse. The remaining
   few clicks appear tied to video content/encoder and the sink's decoder, not
   to AAC/TS/RTP. Validate the desktop VA-API P-frame path and, if needed,
   replace the all-IDR pattern asset with a P-frame sequence.
2. **Control Center audio.** The code/config supports it (`[cast] audio = true`),
   but the default is off and the reference sink was muted during one test.
   Confirm the UI path and show `CastSession.audio`.
3. **STA + P2P concurrency.** Confirm `managed` + `P2P` and `#channels` on
   target hardware with `iw list`; decide between Ethernet, a second adapter,
   or an adapter-selection config.
4. **Frame rate.** Recent diagnostics used `--fps 10`; the default is 30.
   Measure the desktop at 30 fps separately from the pattern test.
5. **SDT.** The reference TS has one; our first SDT worsened the sink. Revisit
   with a capture, not from the table name alone.

## References

- [Miracast source architecture](../../../explanation/miracast-source.md)
- [ADR-0192](../../../adr/0192-first-party-miracast-caster.md)
- [ADR-0191](../../../adr/0191-casting-p2p-belongs-to-the-system-wifi-authority.md)
- [Wi-Fi Alliance Miracast Specification v2.3](https://www.wi-fi.org/system/files/Miracast_Specification_v2.3.pdf)
- [Wi-Fi Display Technical Specification v2.1 (mirror)](https://raw.githubusercontent.com/wiki/albfan/miraclecast/files/Wi-Fi_Display_Technical_Specification_v2.1_0.pdf)
- [RTSP RFC 2326](https://www.rfc-editor.org/rfc/rfc2326)
- [RTP RFC 3550](https://www.rfc-editor.org/rfc/rfc3550)
- [RTP MPEG2-TS RFC 2250](https://www.rfc-editor.org/rfc/rfc2250)
- [RTP payload types RFC 3551](https://www.rfc-editor.org/rfc/rfc3551)
- [ITU-T H.222.0 / MPEG2-TS](https://www.itu.int/rec/T-REC-H.222.0)
- [ITU-T H.264](https://www.itu.int/rec/T-REC-H.264)
- [PipeWire](https://docs.pipewire.org/)
- [GNOME Network Displays](https://gitlab.gnome.org/GNOME/gnome-network-displays)
- [gst-rtsp-server-wfd](https://github.com/albfan/gst-rtsp-server-wfd)
- [miraclecast](https://github.com/albfan/miraclecast)

### RS 10 Ultra baseline (2026-12-19)

The 24 s desktop run on the existing 2.4 GHz group negotiated 1280×720
at 60 Hz, hardware H.264, 3 Mbit/s peak, audio off. The observer reported
visible stutter. The sender emitted 1,265 frames (52.7/s) with 24 intervals
over 1.5 periods. Twelve over-budget UDP send batches took 3.275 s in
aggregate, including 3.075 s beyond their budgets. The longest took
481.5 ms. This accounts for substantial delay before decoding. Receiver
frame drops and actual air loss remain unknown.

For a paired comparison, keep the scene and manual peak fixed, record
the P2P group frequency separately from the station, and compare sender
frame count, excess periods, RTCP reports if available, and visible stalls.
Verify a fresh Kestrel-managed interface per Kestrel ADR 0013. Treat a
successful M4 or a 5 GHz station association as insufficient evidence.

### RS 10 Ultra after reboot (2026-12-19, 18:21 +08)

The installed Kestrel requested automatic frequency. The laptop joined
as P2P client on channel 48 (5240 MHz, 80 MHz wide) while the station on
the same PHY stayed on channel 1 (2412 MHz). This confirms 5 GHz support
for this receiver. The group closed after the duration limit.

At the same 720p60 desktop settings, 3 Mbit/s peak and audio off, the
24 s run sent 1,385 frames (57.7/s). Six UDP batches exceeded one frame
period, with 1.103 s total excess and a 289.8 ms maximum batch time.
The observer still reported visible stutter. Sampled station counters
showed zero TX retries and failures, which cannot establish end-to-end
loss. Desktop content varied between trials. To isolate channel sharing,
repeat with the station and group on the same channel or with the station
disconnected in a planned offline test. Record both frequencies again.

### RS 10 Ultra transmit queue investigation (2026-12-19)

Both 24 s desktop runs used 720p60, a 3 Mbit/s peak and no audio.
The station stayed on 2412 MHz and the group on 5240 MHz. Desktop
content varied. The observer still reported stutter after the change.

| Sender | Frames | Frames over enqueue budget | Longest packet enqueue |
|---|---:|---:|---:|
| Blocking, instrumented | 1,375 | 8 | 285.1 ms |
| Nonblocking with AF41 | 1,384 | 9 | 255.5 ms |

Sampled the RTP socket's transmit memory and sender wait channel every
5 ms. All eight blocking events showed `sock_alloc_send_pskb` with
transmit memory reaching the 212,992-byte limit. The second run had
432 retry attempts and no samples in that kernel wait. A packet can still
wait in userspace for socket space. No RTCP receiver reports were logged.
A UDP loopback control using the second run's TS sizes, 1,316-byte
payload limit and nominal 60 Hz pacing delivered 5,123 synthetic packets
with zero retries and maximum enqueue time of 0.21 ms. This isolates
packet sizes and pacing only. It does not reproduce capture or the radio.

Two mDNS queries on the active station returned no matching DNS-SD
records. [MS-MICE discovery](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-mice/f6b2c820-ff11-4593-8b87-614868401a60)
uses `_display._tcp.local` with port 7250 and a container identifier.
Discovery remains inconclusive without a positive announcement or
receiver capability information. No station disconnection was performed.

### Synthetic motion and Wi-Fi Direct absence periods (2026-12-19)

The RS 10 Ultra was group owner at 5240 MHz. The computer retained its
2412 MHz station. Each 20 s run used the same moving lavfi scene, VA-API
VBR, no audio and no desktop capture. The observer saw stutter in all five.
These measurements precede the admission changes in ADR-0331.

| Mode | Peak Mbit/s | Pictures sent | Complete queue growth episodes ≥140 ms | Peak TX memory (bytes) |
|---|---:|---:|---:|---:|
| 720p30 | 3 | 599 | 14 | 208256 |
| 720p60 | 3 | 1198 | 12 | 208960 |
| 720p30 | 1.5 | 599 | 14 | 152064 |
| 720p60 | 1.5 | 1198 | 14 | 132864 |
| 1080p30 | 3 | 599 | 11 | 206400 |

In the last run, sampling cached beacon IEs with `iw dev <station> scan dump -b`
for the group's BSSID and frequency found twelve distinct one-shot P2P
Notice of Absence descriptors. Each announced 346000 µs. Decode P2P
attribute 0x0c as index and CTWindow bytes followed by descriptors of one
count byte and three little-endian u32 values (duration, interval, TSF start).
Deduplicate repeated cache reads. Compare relative start times across clocks.

| Observable | Start times in ms from its own first event |
|---|---|
| Announced absences | 0, 678, 1355, 2032, 2707, 3383, 4060, 10002, 10679, 11356, 12034, 12708 |
| TX memory increases | 0, 694, 1327, 2064, 2734, 3379, 4095, 10033, 10710, 11369, 12063 |

The local series uses 5 ms samples of the matching UDP socket's TX memory
in `/proc/net/udp`. Count nonzero, nondecreasing runs until a decrease.
The last increase was still in progress at shutdown. After aligning first
events the eleven complete starts agree within 35 ms, including the long
gap. These are cached announcements and local memory samples. Over-the-air
delivery, the reason for each absence, and receiver presentation were not
measured. The other four runs lack equivalent beacon evidence.

For another receiver, start with fresh discovery and its own M3. Record
the actual role and both frequencies, then compare the same motion source
on loopback and hardware. If discovery is empty, check Kestrel GetPeers
during Find, supplicant peer events and `iw event -t`. A successful Find
call alone does not establish that the peer is reachable. Keep the main
station associated. Avoid active Wi-Fi scans during media measurement.

## Live adaptation acceptance

Build the caster and helper together. Run the following checks before
using a receiver. The hardware harness requires GBM development headers. It
alternates synthetic linear DMA-BUF and padded mapped RGB input on
the local VA-API render node. It opens no display, microphone or radio.

```bash
cargo build --locked -p tessera-cast -p tessera-cast-capture
cargo nextest run --locked -p tessera-cast -E 'test(adaptation) | test(timing) | test(loopback_receiver_report)'
bash crates/tessera-cast-capture/tests/live-rate.sh
```

The harness must decode 120 pictures each at 720p60 High and 1080p30
Constrained Baseline through 4 → 2 → 1 → 4 Mbit/s. Verify that every
transition includes SPS, PPS and IDR. The loopback report should
reduce a 4 Mbit/s peak to 3. Keep the main station online.

For a release check, use the same build for the compositor, caster and
helper, plus a Portal that supports IPC 49. In an isolated session, check
a headless monitor and a virtual output separately. The monitor should
connect on the first attempt with mapped RGB. On a compatible render
node, verify that the virtual output keeps DMA-BUF. Change the demand
from 60 to 30 to 15 and back to 60. Check for stale pixels, failed
renegotiations, slot leaks and a failed destroy reply on teardown.
An idle virtual output can repeat the last image. Use moving content
to measure new frames.

For a repeatable transport check use each sink profile (`rs10` and
`redmi-a75`) with `--no-radio` on loopback. Set `TESSERA_CAST_DUMP_TS`
on the sender and `--dump-ts` on the receiver to different paths. Run
the sender with `--motion-kbps 3000 --max-frames 900` and let the sink
listen longer than the expected stream. A receiver duration cutoff can
truncate the last picture. Compare the files byte for byte, decode the
received file with `ffmpeg -v error -xerror -i received.ts -f null -`,
and check frame count, RTP loss and TS continuity. Separate first picture
startup time from subsequent frame intervals. This checks local transport
and decoding. A physical receiver is still required to measure display
timing and post-resume Wi-Fi Direct discovery.

With consent for a live desktop run, select automatic peak, scroll a
moving scene for at least 30 seconds and check the portal's stream cap
against the selected M4 timing. Check the active helper input and
`requested peak` transitions. Record the confirmed final peak, observed
loss, local socket wait and any fallback. Repeat with a fixed peak.
Expect no intentional skips on a receiver advertising control bitmap 00.
Compare an independent recording of the displays for actual presentation
gaps. Packet delivery alone cannot verify that the decoder displayed a
picture. The fixed synthetic motion diagnostic remains a control run.

At shutdown, inspect `RUST_LOG=info` for p50/p95/p99 in milliseconds
and exact maxima. Compare pending age and import cost on fresh pictures,
encode cost, socket waits and gaps between final UDP enqueues. Repeats
count separately. `enqueue_age` starts at Portal publication or helper
dequeue when no usable header exists. An age over three sampling periods
indicates stale local output. The output budget also reserves decoder
time. Neither measure includes delivery or display. Use the private
PipeWire test `screencast_fixed_cadence_preserves_the_original_slot_pool`
in Atrium to check pause and rate changes independently of the radio.
