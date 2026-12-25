//! Bounded, player-provided artwork. Resolve only the selected player on the
//! MPRIS worker. Never issue network requests on behalf of a bus peer.

use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::{ffi::OsStrExt, fs::OpenOptionsExt};
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use base64::{Engine, engine::general_purpose::STANDARD};
use percent_encoding::percent_decode_str;
use tessera_assets::RasterImage;

const MAX_BYTES: u64 = 8 * 1024 * 1024;
const EXTENT: u32 = super::MEDIA_ART as u32 * 2;

/// Retain just one decoded cover, including a failed decode. Some players
/// overwrite the same path between tracks, so track its timestamp too.
#[derive(Default)]
pub(super) struct Artwork {
    uri: String,
    modified: Option<SystemTime>,
    image: Option<Arc<RasterImage>>,
}

impl Artwork {
    pub(super) fn resolve(&mut self, uri: &str) -> Option<Arc<RasterImage>> {
        if uri.is_empty() || uri.len() as u64 > MAX_BYTES * 4 / 3 + 128 {
            *self = Self::default();
            return None;
        }
        let path = local_path(uri);
        let modified = path
            .as_deref()
            .and_then(|p| p.metadata().ok()?.modified().ok());
        if self.uri != uri || self.modified != modified {
            self.image = read_art(uri, path.as_deref())
                .and_then(|bytes| tessera_assets::decode_cover(&bytes, EXTENT).ok())
                .map(Arc::new);
            uri.clone_into(&mut self.uri);
            self.modified = modified;
        }
        self.image.clone()
    }
}

fn local_path(uri: &str) -> Option<std::path::PathBuf> {
    let path = uri
        .strip_prefix("file://localhost/")
        .or_else(|| uri.strip_prefix("file:///"))
        .or_else(|| uri.strip_prefix("file:/").filter(|p| !p.starts_with('/')))?;
    let path = path.split(['?', '#']).next()?;
    let bytes = percent_decode_str(path).collect::<Vec<_>>();
    Some(Path::new("/").join(OsStr::from_bytes(&bytes)))
}

fn read_art(uri: &str, path: Option<&Path>) -> Option<Vec<u8>> {
    let bytes = if let Some(path) = path {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(path)
            .ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.len() > MAX_BYTES {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
        bytes
    } else {
        let (mime, encoded) = uri.strip_prefix("data:image/")?.split_once(";base64,")?;
        if !matches!(mime, "png" | "jpeg" | "webp" | "gif") {
            return None;
        }
        STANDARD.decode(encoded).ok()?
    };
    (bytes.len() as u64 <= MAX_BYTES).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn art_is_cached_and_missing_or_invalid_art_never_reuses_a_previous_cover() {
        let mut cache = Artwork::default();
        let uri = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        let art = cache.resolve(uri).unwrap();
        assert_eq!((art.width(), art.height()), (EXTENT, EXTENT));
        assert!(Arc::ptr_eq(&art, &cache.resolve(uri).unwrap()));
        assert!(cache.resolve("data:image/png;base64,AA==").is_none());
        assert!(cache.resolve("").is_none());
    }

    #[test]
    fn local_uris_decode_escapes_and_refuse_remote_hosts() {
        assert_eq!(
            local_path("file:///tmp/cover%20%231.png").unwrap(),
            Path::new("/tmp/cover #1.png")
        );
        assert_eq!(
            local_path("file://localhost/tmp/art").unwrap(),
            Path::new("/tmp/art")
        );
        assert!(local_path("file://remote/tmp/art").is_none());
        assert!(local_path("https://example.org/art").is_none());
    }
}
