//! Foundational physical, geometric, color, identity, and buffer primitives for Tessera.
#![forbid(unsafe_code)]

pub mod accessibility;
pub mod color;
pub mod completion;
pub mod cursor_shape;
pub mod dmabuf;
pub mod edid;
pub mod geometry;
pub mod identity;
pub mod input;
pub mod stream;

pub use geometry::{
    ClosingGhostView, ContentType, MinimizeWarp, Point, PresentationHint, PresentationPolicy, Rect,
    ScanoutSource, Size, SnapshotAllocator, SurfaceBytes, SurfaceDmabuf, SurfaceGeometry,
    SurfacePixels, Transform, UploadStorage, logical_surface_extent,
};
pub use identity::*;
