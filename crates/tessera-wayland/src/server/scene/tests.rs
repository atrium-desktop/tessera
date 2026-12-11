use super::{
    BACKGROUND_FRAME_CALLBACK_INTERVAL_MS, PresentedSurfaces, background_frame_callback_due,
    cursor_surface_position, presented_fields, surface_receives_output_frame_callback,
};
use tessera_desktop::transition::WindowTransition;
use tessera_desktop::window::WindowId;
use tessera_primitives::Point;

/// The presented event's two 64-bit values are split into high/low `uint`s
/// in wire order, the nanosecond remainder is preserved, and no capability
/// flag is claimed.
#[test]
fn presented_event_splits_timestamp_and_sequence() {
    let now_ns = (0x1_0000_0002u64) * 1_000_000_000 + 123_456_789;
    let seq = 0x3_0000_0004u64;
    assert_eq!(
        presented_fields(now_ns, 16_666_666, seq),
        [1, 2, 123_456_789, 16_666_666, 3, 4, 0],
    );
    // The unknown-refresh and zero-sequence case stays a well-formed event.
    assert_eq!(presented_fields(0, 0, 0), [0, 0, 0, 0, 0, 0, 0]);
}

#[test]
fn popup_and_subsurface_follow_the_toplevel_to_its_presented_output() {
    let mut server = crate::Server::new_without_listener().unwrap();
    let secondary = server.state.workspaces.add_output("SECOND");
    let workspace = server
        .state
        .workspaces
        .current_workspace(secondary)
        .unwrap();
    let resource = std::ptr::dangling_mut::<crate::ffi::wl_resource>();
    let mut root = Box::new(crate::SurfaceRec::new(resource));
    root.xdg_toplevel = resource;
    root.window.id = WindowId(7);
    server
        .state
        .workspaces
        .place_toplevel(workspace, root.window.id);
    let mut popup = Box::new(crate::SurfaceRec::new(resource));
    popup.popup_parent = root.as_mut();
    let mut child = Box::new(crate::SurfaceRec::new(resource));
    child.parent = popup.as_mut();
    for surface in [root.as_ref(), popup.as_ref(), child.as_ref()] {
        assert!(server.surface_in_presented_outputs(surface, Some(&["SECOND"])));
        assert!(!server.surface_in_presented_outputs(surface, Some(&["OTHER"])));
        assert!(server.surface_in_presented_outputs(surface, None));
    }
}

#[test]
fn cursor_surface_override_preserves_trigger_position_and_hotspot() {
    assert_eq!(
        cursor_surface_position((120.6, 79.4), Point { x: 7, y: 11 }, Point { x: 2, y: -3 },),
        Point { x: 116, y: 65 },
    );
}

#[test]
fn hidden_frame_callback_heartbeat_is_rate_limited_and_wrap_safe() {
    assert!(!background_frame_callback_due(
        BACKGROUND_FRAME_CALLBACK_INTERVAL_MS - 1,
        0,
    ));
    assert!(background_frame_callback_due(
        BACKGROUND_FRAME_CALLBACK_INTERVAL_MS,
        0,
    ));
    let previous = u32::MAX - 200;
    assert!(!background_frame_callback_due(700, previous));
    assert!(background_frame_callback_due(800, previous));
}

#[test]
fn nothing_presented_enumerates_no_surface() {
    // [INV-ARCH-84]: a cursor-only commit or a no-damage cycle drives no
    // frame that samples client content, so it must complete no
    // `wp_presentation_feedback` at all. `enumerated() == None` is what
    // makes `complete_presentation_feedback` skip every surface.
    assert!(PresentedSurfaces::Nothing.enumerated().is_none());
}

#[test]
fn sampled_presentation_completes_only_the_sampled_surfaces() {
    // Two surfaces, a resource id base and a sampled set naming only the
    // first. The predicate must complete the first and leave the second
    // queued: reporting `presented` for a surface the frame never sampled
    // would fabricate a presentation timestamp.
    let base = std::ptr::dangling_mut::<crate::ffi::wl_resource>() as usize;
    let first = base;
    let second = base + 0x40;
    let ids = [first];

    let sampled = PresentedSurfaces::Sampled {
        ids: &ids,
        drew_preview_sources: false,
    };
    let (enumerated, preview_sources) = sampled.enumerated().expect("sampled is enumerated");
    assert!(!preview_sources);
    assert!(enumerated.contains(&first), "the sampled surface completes");
    assert!(
        !enumerated.contains(&second),
        "an unsampled surface must stay queued, not be reported presented"
    );
}

#[test]
fn preview_sources_force_the_conservative_all_surfaces_fallback() {
    // A frame that drew overview thumbnails or switcher cards sampled
    // surfaces the caller cannot enumerate, so every visible surface
    // completes rather than stranding the ones outside the id list.
    let ids = [0usize];
    let sampled = PresentedSurfaces::Sampled {
        ids: &ids,
        drew_preview_sources: true,
    };
    let (_, preview_sources) = sampled.enumerated().expect("sampled is enumerated");
    assert!(
        preview_sources,
        "drew_preview_sources must disable the id filter"
    );
    // `All` reports the same conservative answer without naming ids.
    let (all_ids, all_preview) = PresentedSurfaces::All
        .enumerated()
        .expect("All is enumerated");
    assert!(all_preview && all_ids.is_empty());
}

#[test]
fn minimized_surface_is_callback_visible_only_during_an_active_transition() {
    let mut surface = Box::new(crate::SurfaceRec::new(std::ptr::dangling_mut::<
        crate::ffi::wl_resource,
    >()));
    surface.mapped = true;
    surface.xdg_toplevel = surface.resource;
    surface.window.id = WindowId(7);
    surface.window.minimized = true;
    let visible = std::collections::HashSet::from([surface.window.id]);
    let occluded = std::collections::HashSet::new();

    surface.window.transition = Some(WindowTransition {
        from: tessera_primitives::Rect::new(0, 0, 100, 100),
        started_ms: 10,
        duration_ms: 100,
        easing: tessera_desktop::transition::Easing::EaseOutCubic,
        effect: None,
    });
    assert!(unsafe {
        surface_receives_output_frame_callback(surface.as_mut(), &visible, &occluded, false, 50)
    });
    assert!(!unsafe {
        surface_receives_output_frame_callback(surface.as_mut(), &visible, &occluded, false, 110)
    });
}
