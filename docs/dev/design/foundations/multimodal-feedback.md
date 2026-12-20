# Multimodal Feedback

Status: **Partial**.

Tessera implements [system sounds](../../../reference/config.md#system-sounds)
through a shared session policy. Haptic feedback remains unimplemented.

## Feedback channels

| Channel | Appropriate use | Constraint |
|--------|-----------------|------------|
| Visual | Primary state, progress, result, and recovery | Must remain sufficient when audio and haptics are unavailable. |
| Sound | Time-sensitive confirmation, warning, or background completion | Must respect user volume, mute, and do-not-disturb policy. |
| Haptic | Direct manipulation confirmation on hardware that supports it | Must be optional and never the only carrier of meaning. |

## Semantic events

The compositor's `runtime::feedback` module tracks volume changes, previews,
notifications, Wi-Fi and Bluetooth links, saved screenshots and battery
warnings. It selects a cue according to user preferences and session state.
Initial network snapshots and service recovery establish a silent baseline.

`tessera-design::sound` defines the Classic and Soft cue banks.
`tessera-audio` handles bounded PipeWire playback. Playback failure leaves
the visual result available. See [ADR-0318](../../../adr/0318-semantic-session-feedback-and-native-playback.md).

## Rules

- Provide a silent experience with no loss of function or state awareness.
- Do not play a sound for routine hover, focus movement, or repeated live
  updates.
- Rate-limit recurring warnings and coalesce bursts from the same source.
- Do not use startling feedback for expected validation errors.
- Respect session lock, privacy, do-not-disturb, and output-device changes.
- Stop or transfer continuous feedback when ownership of the interaction
  changes.
- Test without an audio device and on hardware with no haptic capability.

See [State and Feedback](../patterns/state-and-feedback.md) for the visible
part of the same event contract.
