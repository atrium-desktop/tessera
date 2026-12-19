# tessera-cast-capture

Zero-copy PipeWire DMA-BUF to VA-API H.264 capture helper binary for
`tessera-cast`.

`src/main.rs` is a thin Rust entry point that forwards CLI arguments into the
C11 capture pipeline (`src/capture.c`). It is built as a standalone companion
binary (`tessera-cast-capture`) and never linked into the compositor.

## Related Documentation

- [Miracast Source Design](../../docs/explanation/miracast-source.md)
- [tessera-cast Reference](../../docs/reference/tessera-cast.md)
