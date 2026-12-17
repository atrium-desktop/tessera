//! Retain each committed buffer independently of the client's wl_buffer.
use tessera_primitives::{SnapshotAllocator, SurfaceBytes, UploadStorage};

impl crate::Server {
    /// Install the renderer's optional snapshot storage provider.
    pub fn set_snapshot_allocator(&mut self, allocator: SnapshotAllocator) {
        self.state.snapshot_allocator = Some(allocator);
    }
}

pub(crate) enum Snapshot {
    Cpu(Vec<u8>),
    Upload(Box<dyn UploadStorage>),
}

impl Default for Snapshot {
    fn default() -> Self {
        Self::Cpu(Vec::new())
    }
}

impl From<Vec<u8>> for Snapshot {
    fn from(bytes: Vec<u8>) -> Self {
        Self::Cpu(bytes)
    }
}

impl std::ops::Deref for Snapshot {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Self::Cpu(bytes) => bytes,
            Self::Upload(storage) => storage.bytes(),
        }
    }
}

impl Snapshot {
    pub(crate) fn view(&self) -> SurfaceBytes<'_> {
        match self {
            Self::Cpu(bytes) => SurfaceBytes::Cpu(bytes),
            Self::Upload(storage) => SurfaceBytes::Upload(&**storage),
        }
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn repair(
        &mut self,
        len: usize,
        full: bool,
        allocator: Option<&SnapshotAllocator>,
        copy: impl FnOnce(&mut [u8]),
    ) {
        if self.len() == len
            && let Self::Upload(storage) = self
            && let Some(dst) = storage.try_write()
        {
            copy(dst);
            return;
        }

        // Promote only repeated full updates. Initial imports already need
        // texture creation. Never copy an old snapshot just to promote it.
        if full
            && self.len() == len
            && let Some(mut storage) = allocator.and_then(|allocate| allocate(len))
            && let Some(dst) = storage.try_write()
            && dst.len() == len
        {
            copy(dst);
            *self = Self::Upload(storage);
            return;
        }

        // A new commit may race a pending GPU read. Preserve all untouched
        // pixels on a partial repair, even if that requires a private copy.
        if let Self::Cpu(bytes) = self {
            bytes.resize(len, 0);
            copy(bytes);
        } else {
            let mut bytes = if full { vec![0; len] } else { self.to_vec() };
            copy(&mut bytes);
            *self = Self::Cpu(bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    struct Storage(Vec<u8>, Rc<Cell<bool>>);

    impl UploadStorage for Storage {
        fn bytes(&self) -> &[u8] {
            &self.0
        }

        fn try_write(&mut self) -> Option<&mut [u8]> {
            (!self.1.get()).then_some(&mut self.0)
        }
    }

    #[test]
    fn pending_upload_never_blocks_or_loses_earlier_damage() {
        let busy = Rc::new(Cell::new(false));
        let flag = busy.clone();
        let allocator: SnapshotAllocator =
            Box::new(move |len| Some(Box::new(Storage(vec![0; len], flag.clone()))));
        let mut pixels = Snapshot::default();
        pixels.repair(8, true, Some(&allocator), |dst| dst.fill(1));
        assert!(matches!(pixels.view(), SurfaceBytes::Cpu(_)));
        pixels.repair(8, true, Some(&allocator), |dst| dst.fill(2));
        assert!(matches!(pixels.view(), SurfaceBytes::Upload(_)));
        pixels.repair(8, false, Some(&allocator), |dst| dst[1] = 3);
        busy.set(true);
        pixels.repair(8, false, Some(&allocator), |dst| dst[6] = 4);
        assert!(matches!(pixels.view(), SurfaceBytes::Cpu(_)));
        assert_eq!(&*pixels, &[2, 3, 2, 2, 2, 2, 4, 2]);
        busy.set(false);
        pixels.repair(8, true, Some(&allocator), |dst| dst.fill(5));
        assert!(matches!(pixels.view(), SurfaceBytes::Upload(_)));
        pixels.repair(4, true, None, |dst| dst.fill(6));
        assert_eq!(&*pixels, &[6; 4]);
    }
}
