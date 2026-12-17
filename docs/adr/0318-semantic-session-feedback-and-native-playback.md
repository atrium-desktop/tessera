---
id: ADR-0318
title: "Semantic session feedback and native playback"
status: accepted
date: 2026-12-16
scope: runtime, audio, config
superseded_by: null
negative_knowledge: true
---

# 0318. Semantic session feedback and native playback

- Status: Accepted
- Date: 2026-12-16
- Amended by [ADR-0320](0320-workspace-sound-timing-and-settings.md) for workspace motion and Settings.

## Context and Problem Statement

The [audio subsystem](0216-audio-subsystem-owns-both-directions-and-capture-is-a-privacy-reading.md)
observes the graph and forwards device controls. A desktop sound is a new
playback stream. Its failure must have no bearing on whether a control
succeeded. The shell can be recreated or paint on several outputs. Replaying
sound on each presentation would turn one action into several audible events.

## Decision

The compositor owns session feedback. A completed volume change, a saved screenshot,
a new notification and a latched battery crossing each have a single semantic
source. They feed existing visual presentation and the sound policy at
the same decision point. The compositor can add another consumer without
changing widget APIs. Sound delivery has no authority over action receipts.

- `[INV-AUDIO-8]` Only a successful change of the published output volume
  or an unmute can preview a level. The sound server still decides actual
  gain and routing. The shell uses ordinary IPC, so an ordinary CLI volume
  change is treated the same way. Actor and internal volume requests are
  silent. Microphone activity, polling, redraw and default-route changes
  never trigger a preview. A route can unexpectedly move to public speakers.
- `[INV-AUDIO-9]` Notification IDs advance a high-water mark even when
  suppressed. A burst coalesces to the newest live post. Dismissal and
  expiry cannot re-announce an older entry. Notification sounds require
  explicit opt-in because senders can already play sounds and the queue
  has no per-sender sound preference. Battery events use the existing
  discharge latch. All cues respect do-not-disturb, including critical
  battery warnings. The visual barrier remains available.
- `[INV-AUDIO-10]` Preview sessions have no playback worker. A closed
  session gate or changed sound settings invalidate pending voices through
  a generation counter. Already submitted server buffers can finish.
  No request targets a device, unmutes it or changes the default.
- `[INV-AUDIO-11]` One worker owns the native PipeWire loop and a burst's
  Event stream. Each priority has one pending slot and one active voice.
  A new request replaces the pending request of its own class. A single
  nonblocking wake covers all three slots. The worker checks critical
  events first. An interaction burst cannot consume alert capacity.
  Higher active priorities suppress new lower ones. Overlap with a voice
  already playing uses saturating addition. Clips are mono 48 kHz PCM, at most one second.
  A single monotonic lateness budget of 180 ms starts at the event source
  and includes mailbox delay and connection time. A notification uses its
  post timestamp, a volume change or screenshot uses worker completion,
  and a battery event uses latch time. Playback discounts samples already
  rendered. Each stage preserves the same timestamp. Idle streams retire after 600 ms.
  A failed connection backs off for one second. Only fresh events retry.

- `[INV-AUDIO-12]` Screenshot feedback is opt-in and restricted to chrome
  and keybinding origins. Only a successful durable save under the current
  capture generation qualifies. Early clipboard delivery, IPC capture and
  failed writes cannot trigger it.

## Considered options and consequences

A shared FIFO allowed repeated interactions to crowd out battery alerts
and retained cancelled events until the worker caught up. Fixed-capacity
Crossbeam queues allow replacement without waiting for the worker or adding
unsafe code to the playback crate. Under load, a newer cue can replace a
pending workspace sound. A schedule ticket permits cancellation and carries
no guarantee of delivery. Preview and screenshot cooldowns remain separate
even though they share a sample.

A native client justifies a dedicated package under ADR-0159. It isolates
the binding, PCM mixer and scheduling from the design language, UI and
device control. It adds a build dependency and a shared library requirement.
A running server is optional. Per-event subprocesses add startup work and
provide no common cancellation or mixing boundary. A permanent silent stream
can prevent device suspension. Short bursts trade some cold latency for idle
power savings. The graph and session manager continue to own routing.

The design crate owns named cues and the Classic and Soft palettes. The
session precomputes both banks before the frame loop. This costs about
183 KiB of PCM and makes theme reload a bank selection with cancellation
of the previous generation. The playback library has no theme dependency.
An external theme format would require stable asset names, size and duration
limits, decoding off the frame thread and fallback for partial themes.
Revisit that contract when users need to install their own sounds.

Only explicit feedback has a sound. Generic clicks, workspace motion,
unlock, rejection and device transitions lack a demonstrated benefit
sufficient to justify ambient noise or disclosure of private activity.

Keep direct typed calls while a single session owns these consumers.
A global bus would make duplicate delivery, subscriber lifetime and order
harder to audit. Introduce a transport only when independent consumers need
a separate lifecycle. A haptic output needs a concrete device, seat ownership,
a user setting and a stop path on session loss. Define those together.

A shared event timestamp bounds stale playback. It cannot guarantee that
a frame and a sample reach the user together. A future synchronized effect
must measure presentation time and sink latency, handle interrupted motion
and use a fallback for reduced motion. Delaying cues from first paint would
drift under frame loss.

## Verification

Run `cargo test -p tessera-design -p tessera-audio -p tessera-config -p tessera`.
On a Linux host with WirePlumber 0.5+, PipeWire tools and Python 3,
run `dbus-run-session -- bash crates/tessera-audio/tests/playback.sh`.
The test starts playback before a private server exists, checks the virtual
default sink and measures immediate and scheduled bursts on its monitor.
