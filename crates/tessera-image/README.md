# tessera-image

Image decoding and encoding kernels (PNG, JPEG, WebP, and animated GIF) for Tessera.

## Responsibilities

- Bounded, zero-panic-discipline raster decoding and encoding backed by system `libpng16`, `libturbojpeg`, `libwebp`, and an in-tree GIF decoder.
- Compiled at `opt-level = 2` even in `dev` builds ([ADR-0206](../../docs/adr/0206-pure-compositor-dependency-hygiene-and-build-parallelism.md)) so asset decoding and screenshot/capture encoding stay fast during local development.
