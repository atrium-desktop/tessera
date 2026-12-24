# tessera-avatar

`persona::Profile` resolves local account display names and initials.
Authentication belongs to the lock host and the security domain.

The `persona` feature supplies static portraits to Settings, Control Center
and the centered lock screen. They share the same photo selection, circular
crop and built-in silhouette. Settings prepares pixels on a worker thread.
The shell and lock host upload a texture on initial load and on file changes.

See the [persona reference](../../docs/reference/persona.md) for source order,
persistence and live reload.
