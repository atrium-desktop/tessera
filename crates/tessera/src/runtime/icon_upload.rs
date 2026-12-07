//! Spread a whole icon set's GPU upload across frames.
//!
//! An application-catalog rescan decodes every `.desktop` icon on a worker
//! thread, then hands the compositor ~100 decoded bitmaps at once. Uploading
//! them in one iteration put the whole cost on the frame thread: one frame
//! carried every `vkCreateImage` + staged upload the desktop owns, and the loop
//! missed its deadline for as long as it took. That is a periodic stutter —
//! one application-rescan interval apart — not a one-off, and it lands on the
//! same thread whose pacing is the product.
//!
//! This module is the missing seam: the set becomes a *plan* that uploads a
//! bounded number of textures per frame and is installed only once every one of
//! them exists. Two rules make it correct rather than merely slower:
//!
//! 1. **A published texture is never freed while chrome may point at it.** The
//!    in-flight plan owns its own partially built cache; the live cache is
//!    replaced only when the plan is complete. Uploading into the live cache and
//!    swapping at the end would leave components holding handles whose backing
//!    image the plan had already dropped.
//! 2. **The catalog is published with the textures, not before them.** Chrome
//!    draws from the most recently pushed `AppCatalog`, so the catalog and its
//!    `IconSet` must reach the shell in the same call.

use tessera_shell::catalog::{DecodedIcon, IconCache};

/// How many icon textures one frame may create.
///
/// Chosen so a worst-case catalog (a few hundred entries) settles within a
/// second or two of frames while no single frame carries more than a fraction
/// of a refresh interval's budget. Each upload is one small `vkCreateImage` plus
/// a staged copy — tens of microseconds — so this bounds a frame's icon cost to
/// low single-digit milliseconds even on a slow driver.
pub(super) const ICONS_PER_FRAME: usize = 8;

/// A whole catalog's icons, uploading [`ICONS_PER_FRAME`] at a time.
pub(super) struct IconUpload {
    decoded: Vec<DecodedIcon>,
    /// Uploaded so far. Owned here, private, and never published until the
    /// whole set exists — see the module docs.
    cache: IconCache,
    /// Index of the next entry to upload.
    next: usize,
}

impl IconUpload {
    /// Begin uploading `decoded`. Nothing is uploaded until the first
    /// [`Self::advance`].
    pub(super) fn new(decoded: Vec<DecodedIcon>) -> Self {
        Self {
            decoded,
            cache: IconCache::empty(),
            next: 0,
        }
    }

    /// The next batch to upload, or `None` when the set is complete.
    ///
    /// Split out from [`Self::advance`] so the stepping policy is a pure
    /// function of the plan's own state: it needs no GPU, and it is the part
    /// whose off-by-one would either stall the dock forever or overflow the
    /// batch.
    pub(super) fn next_batch(&self, budget: usize) -> Option<std::ops::Range<usize>> {
        if self.next >= self.decoded.len() {
            return None;
        }
        let end = self
            .next
            .saturating_add(budget.max(1))
            .min(self.decoded.len());
        Some(self.next..end)
    }

    /// Upload one batch's worth of textures. Returns `true` when the set is
    /// complete and [`Self::into_cache`] may publish it.
    pub(super) fn advance(&mut self, device: &optics_gfx::Device, budget: usize) -> bool {
        if let Some(range) = self.next_batch(budget) {
            self.cache
                .upload_range(device, &self.decoded, range.clone());
            self.next = range.end;
        }
        self.is_done()
    }

    /// Whether every icon is resident.
    pub(super) fn is_done(&self) -> bool {
        self.next >= self.decoded.len()
    }

    /// Take the completed cache. Only valid once [`Self::is_done`].
    pub(super) fn into_cache(self) -> IconCache {
        debug_assert!(
            self.is_done(),
            "an incomplete icon upload must not be published: its textures are the only \
             handles the catalog would name"
        );
        self.cache
    }

    /// Icons still waiting to upload. Diagnostic and test seam: the upload
    /// path itself only asks [`Self::next_batch`], so this never runs in a
    /// frame.
    #[cfg(test)]
    pub(super) fn remaining(&self) -> usize {
        self.decoded.len().saturating_sub(self.next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icons(n: usize) -> Vec<DecodedIcon> {
        (0..n)
            .map(|i| DecodedIcon {
                keys: vec![format!("k{i}")],
                width: 1,
                height: 1,
                bgra: vec![0, 0, 0, 255],
                overwrite: false,
            })
            .collect()
    }

    /// The plan must walk the set in bounded, contiguous, non-overlapping
    /// batches and reach completion exactly at the last element. The stepping
    /// policy is pure, so it is tested without a GPU.
    #[test]
    fn batches_are_bounded_contiguous_and_terminate() {
        let mut plan = IconUpload::new(icons(20));
        let mut seen = Vec::new();
        while let Some(range) = plan.next_batch(ICONS_PER_FRAME) {
            assert!(
                range.len() <= ICONS_PER_FRAME,
                "a batch may never exceed the per-frame budget: {range:?}"
            );
            assert_eq!(range.start, plan.next, "batches must not skip or repeat");
            // Simulate the upload so the loop terminates exactly like production.
            plan.next = range.end;
            seen.extend(range);
        }
        assert_eq!(seen, (0..20).collect::<Vec<_>>());
        assert!(plan.is_done());
        assert_eq!(plan.remaining(), 0);
    }

    /// A zero budget must still make progress. A plan that could stall would
    /// leave the dock on stale icons with no way out.
    #[test]
    fn a_zero_budget_still_advances() {
        let plan = IconUpload::new(icons(3));
        assert_eq!(plan.next_batch(0), Some(0..1));
    }

    /// An empty set is complete immediately, so a rescan that resolved no icons
    /// publishes an empty catalog instead of arming a plan that never finishes.
    #[test]
    fn an_empty_set_is_complete_immediately() {
        let plan = IconUpload::new(Vec::new());
        assert!(plan.is_done());
        assert_eq!(plan.next_batch(ICONS_PER_FRAME), None);
        assert_eq!(plan.remaining(), 0);
    }
}
