# tessera-avatar

`tessera-avatar` owns the persona domain for tessera shell surfaces:
local account defaults, and — behind the `persona` feature — the shared
still/VRM portrait, motion playback, and hot-reload pipeline
(ADR-0080, ADR-0096, ADR-0097).

## Responsibilities

- The lightweight `persona::Profile` contract (available without features).
- Portrait discovery from XDG portrait directories (via `tessera-launch-services`'
  XDG base-directory resolution).
- VRM/still portrait texture upload through the compositor's gfx device.
- Motion library playback, semantic triggers, and transactional hot reload.

## Non-goals

- No authentication: security principals stay in `tessera-authority` and the
  lock-screen boundary.
- No host process: consumers (Control Center, lock host) own the runtime and
  pass in the borrowed gfx device.

## Settings portrait selection

`PortraitConfig::current()` checks the current user's
`$XDG_DATA_HOME/tessera/avatars/selected-portrait` at load time, including
on watcher reloads. Settings atomically replaces this private file with a
512-pixel square PNG or a `vrm:<sha256>` reference to a managed profile.
The legacy three-byte `vrm` preference still selects the first available model.
A managed profile in `profiles/<sha256>/` contains the model, motions and
`presentation.json`. Its key is the model content digest. Named bindings use
clip stems. Camera offsets and zoom are relative to the model height, and
yaw and pitch use degrees. The editor stages files in a private temporary
directory and validates them with the same renderer used by the consumers
before saving. The importer accepts binary VRM files up to 128 MiB and
binary VRMA files up to 32 MiB per clip.
Automatic mode removes the override. The existing photo and model candidates
remain available as fallbacks. Explicit `PortraitConfig::new` lists keep their
own order and cannot write user preferences.

The core package installs the CC0 VRoid Studio HairSample_Female model,
its source notice and two original VRMA clips under
`/usr/share/tessera/avatars/default/`. Automatic discovery uses this bundle
after personal portraits. Selecting 3D tries all models before photos.
Debug builds also search the source tree after the XDG data locations.

Personal models belong in `$XDG_DATA_HOME/tessera/avatars/avatar.vrm`.
Place looping clips in `motions/idle/` and one-shot clips in
`motions/actions/` beside that model. The centered lock screen requests
`greeting.vrma`. Each model uses its own motion library. A legacy
`avatar.vrma` serves as the idle clip when the motion library is absent.
