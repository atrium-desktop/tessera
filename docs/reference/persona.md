# Persona

`tessera_avatar::persona::Profile` resolves the effective user's account name,
display name, initials and group labels. These fields are for presentation only.
The optional `persona` feature adds static photo support.

## Portrait selection

Settings, Control Center and the centered lock screen use the first decodable
image in this order.

1. The Settings override at `$XDG_DATA_HOME/tessera/avatars/selected-portrait`.
2. `face.png`, `face.jpg`, `face.webp`, then `face` in that same directory.
3. `~/.face`, then `~/.face.icon`.
4. A built-in blue disc with a light silhouette.

The default data home is `~/.local/share`. Settings atomically saves a
512-pixel square PNG. **Automatic portrait** removes only this override.
Original photos remain intact. Unreadable selections are skipped at startup.

## Rendering and reload

The portrait pipeline crops the first decoded frame to a square and applies a
circular mask. The host uploads one 256 × 256 RGBA texture. Portraits never
request animation frames.

Control Center and the centered lock screen watch the selection and photo
paths. A change triggers a debounced reload. A partial write keeps the last
usable portrait during bounded retries. Removing all photos restores the
built-in portrait. Initials remain available if texture upload fails.
