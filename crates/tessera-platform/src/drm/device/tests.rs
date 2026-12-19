use super::*;

mod scanout_cache_tests {
    use super::*;

    fn key(epoch: u64, slot: u32, inode: u64) -> CompositeFbKey {
        CompositeFbKey {
            epoch,
            slot,
            identity: DmabufIdentity { device: 7, inode },
            width: 3072,
            height: 1920,
            stride: 12_288,
            fourcc: DrmFourcc::Xrgb8888 as u32,
            modifier: u64::from(DrmModifier::Linear),
        }
    }

    #[test]
    fn dmabuf_identity_is_stable_across_duplicated_fds() {
        let first = std::fs::File::open("/dev/null").unwrap();
        let duplicate = first.try_clone().unwrap();
        assert_eq!(
            dmabuf_identity(first.as_fd()).unwrap(),
            dmabuf_identity(duplicate.as_fd()).unwrap()
        );
    }

    /// [INV-ARCH-70]: the shared framebuffer cache (compositor and client)
    /// must evict into a bounded working set. An entry is only reapable once it
    /// is both unreferenced and unreusable, which is what keeps a swapchain
    /// rotation a cache hit while an evicted entry is still in flight.
    #[test]
    fn test_inv_arch_70_scanout_cache_reaps_only_unreferenced_unreusable_entries() {
        assert!(
            !composite_fb_reapable(true, 0),
            "reusable entries must persist"
        );
        assert!(
            !composite_fb_reapable(false, 1),
            "an in-flight reference must pin the entry"
        );
        assert!(!composite_fb_reapable(true, 3));
        assert!(composite_fb_reapable(false, 0));
    }

    /// A client direct-scanout cache key must distinguish any two frames whose
    /// backing layout differs; a partial key would alias two distinct buffers
    /// onto one KMS framebuffer.
    #[test]
    fn client_fb_key_discriminates_layout() {
        let base = ClientFbKey {
            identity: DmabufIdentity {
                device: 7,
                inode: 3,
            },
            width: 1920,
            height: 1080,
            stride: 7680,
            offset: 0,
            extra_layout: [(0, 0); 3],
            fourcc: DrmFourcc::Argb8888 as u32,
            modifier: u64::from(DrmModifier::Linear),
        };
        assert_ne!(base, ClientFbKey { offset: 64, ..base });
        assert_ne!(
            base,
            ClientFbKey {
                stride: 4096,
                ..base
            }
        );
        assert_ne!(
            base,
            ClientFbKey {
                identity: DmabufIdentity {
                    device: 7,
                    inode: 4
                },
                ..base
            }
        );
    }

    #[test]
    fn cache_key_rejects_same_slot_with_new_storage() {
        let original = key(4, 1, 100);
        assert!(!composite_fb_slot_conflicts(original, original));
        assert!(composite_fb_slot_conflicts(original, key(4, 1, 101)));
        assert!(!composite_fb_slot_conflicts(original, key(4, 2, 101)));
        // Epoch invalidation handles old-surface entries globally; a key from
        // another epoch must not evict the candidate slot in the new epoch.
        assert!(!composite_fb_slot_conflicts(original, key(5, 1, 101)));
    }

    #[test]
    fn test_inv_arch_172_opaque_and_alpha_fourcc_of_one_dmabuf_coexist() {
        // Toggling Primary between `XRGB`/`ARGB` for underlay hole-punching must
        // reuse one imported dma-buf with two cached framebuffers instead of
        // reallocating or evicting the other (ADR-0277, `[INV-ARCH-172]`).
        let opaque = key(4, 1, 100);
        let mut alpha = opaque;
        alpha.fourcc = DrmFourcc::Argb8888 as u32;
        assert_ne!(opaque, alpha, "the alpha twin is a distinct cache entry");
        assert!(
            !composite_fb_slot_conflicts(opaque, alpha),
            "XRGB and ARGB of one dma-buf must coexist in the framebuffer cache"
        );
        // A genuinely different slot or storage still conflicts.
        assert!(composite_fb_slot_conflicts(opaque, key(4, 1, 101)));
    }

    #[test]
    fn invalidated_cache_entry_waits_for_last_scanout_reference() {
        assert!(!composite_fb_reapable(true, 0));
        assert!(!composite_fb_reapable(false, 1));
        assert!(composite_fb_reapable(false, 0));
    }

    #[test]
    fn scanout_requires_in_fence_support_only_for_explicit_acquire_fences() {
        // An implicit-sync buffer does not need the optional plane property.
        assert!(scanout_acquire_fence_supported(false, false));
        // An explicit producer fence is safe only when every selected primary
        // plane can import it into the same atomic commit.
        assert!(scanout_acquire_fence_supported(true, true));
        assert!(!scanout_acquire_fence_supported(true, false));
    }

    #[test]
    fn direct_client_scanout_allows_empty_overlay_list_for_atomic_teardown() {
        assert!(overlays_commit_allowed(
            PrimaryPlaneSource::DirectClient,
            &[],
            &[0]
        ));
        assert!(!overlays_commit_allowed(
            PrimaryPlaneSource::DirectClient,
            &[0],
            &[0]
        ));
    }
}

mod target_cache_tests {
    use super::target_composite_epoch;

    #[test]
    fn mirror_targets_use_distinct_cache_epochs() {
        assert!(target_composite_epoch("HDMI-A-1") & (1 << 63) != 0);
        assert_ne!(
            target_composite_epoch("HDMI-A-1"),
            target_composite_epoch("DP-1")
        );
        assert_ne!(
            target_composite_epoch("HDMI-A-1"),
            target_composite_epoch("HDMI-A-2")
        );
    }
}
