# tessera-audio

Bounded short-form native PipeWire audio playback for Tessera semantic session feedback ([ADR-0318](../../docs/adr/0318-semantic-session-feedback-and-native-playback.md)).

## Responsibilities

- Pre-decoded, bounded-duration PCM asset playback over `libpipewire` without blocking the compositor event loop.
- Explicit lifecycle and silence/unavailable fallback when PipeWire is absent.
- Strictly scoped to short-form UI/session feedback; host mixer control and capture privacy readings remain in the compositor's `audio` module ([ADR-0216](../../docs/adr/0216-audio-subsystem-owns-both-directions-and-capture-is-a-privacy-reading.md)).
