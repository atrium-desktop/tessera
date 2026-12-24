//! Wire feedback for a superseded buffer, multiple requests on one commit and sequence carry.

use super::*;

fn setup() -> (Server, WireClient, u32, u32, u32, u32) {
    let mut server = Server::new_without_listener().unwrap();
    server.set_outputs(vec![test_output()]);
    let mut client = WireClient::connect(&mut server);
    let registry = client.send_get_registry();
    let mut globals = Vec::new();
    client
        .roundtrip(&mut server, registry, &mut globals)
        .unwrap();
    let global = |name| globals.iter().find(|g| g.interface == name).unwrap();
    let compositor = client.send_bind(registry, global("wl_compositor"));
    let presentation = client.send_bind(registry, global("wp_presentation"));
    let pixels = client.send_bind(registry, global("wp_single_pixel_buffer_manager_v1"));
    let wm = client.send_bind(registry, global("xdg_wm_base"));
    let surface = client.alloc_id();
    client.send(compositor, 0, &words(&[surface]));
    let xdg = client.alloc_id();
    client.send(wm, 2, &words(&[xdg, surface]));
    let toplevel = client.alloc_id();
    client.send(xdg, 1, &words(&[toplevel]));
    let mut app_id = Vec::new();
    WireClient::encode_string(&mut app_id, "example.pacing");
    client.send(toplevel, 3, &app_id); // xdg_toplevel.set_app_id
    client.send(surface, 6, &[]); // Initial bufferless commit.
    client
        .roundtrip(&mut server, registry, &mut Vec::new())
        .unwrap();
    let serial = client
        .object_events
        .iter()
        .find(|(id, op, _)| *id == xdg && *op == 0)
        .unwrap()
        .2
        .clone();
    client.send(xdg, 4, &serial);
    (server, client, registry, surface, presentation, pixels)
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_ne_bytes()).collect()
}

#[test]
fn presentation_wire_reports_only_sampled_buffers_and_preserves_sequence_carry() {
    let (mut server, mut client, registry, surface, presentation, pixels) = setup();
    let request_feedback = |client: &mut WireClient| {
        let id = client.alloc_id();
        client.send(presentation, 1, &words(&[surface, id]));
        id
    };
    let attach = |client: &mut WireClient, red| {
        let buffer = client.alloc_id();
        client.send(pixels, 1, &words(&[buffer, red, 0, 0, u32::MAX]));
        client.send(surface, 1, &words(&[buffer, 0, 0]));
        client.send(surface, 6, &[]);
    };
    let replaced = request_feedback(&mut client);
    let callback = client.alloc_id();
    client.send(surface, 3, &words(&[callback]));
    attach(&mut client, 0);
    let first = request_feedback(&mut client);
    let same_commit = request_feedback(&mut client);
    attach(&mut client, u32::MAX);
    client
        .roundtrip(&mut server, registry, &mut Vec::new())
        .unwrap();
    assert!(client.object_events.contains(&(replaced, 2, Vec::new())));
    server.state.presentation_seq = u64::from(u32::MAX);
    server.send_frame_callbacks(100, PresentedSurfaces::Nothing);
    server.send_frame_callbacks_on_outputs(101, PresentedSurfaces::All, Some(&["DP-absent"]));
    client
        .roundtrip(&mut server, registry, &mut Vec::new())
        .unwrap();
    assert!(
        !client
            .object_events
            .iter()
            .any(|(id, _, _)| *id == first || *id == same_commit)
    );
    assert!(
        client
            .object_events
            .iter()
            .any(|(id, op, _)| *id == callback && *op == 0)
    );
    server.send_frame_callbacks_with_output_samples(
        102,
        PresentedSurfaces::All,
        Some(&["DP-1"]),
        &|connector| {
            assert_eq!(connector, "DP-1");
            std::num::NonZeroU64::new(91)
        },
        None,
    );
    // Feedback for a subsequent bufferless commit can describe the retained content.
    let carried = request_feedback(&mut client);
    client.send(surface, 6, &[]);
    client
        .roundtrip(&mut server, registry, &mut Vec::new())
        .unwrap();
    server.send_frame_callbacks(103, PresentedSurfaces::All);
    client
        .roundtrip(&mut server, registry, &mut Vec::new())
        .unwrap();
    let mut stamps = Vec::new();
    for (id, high, low) in [
        (first, 0, u32::MAX),
        (same_commit, 0, u32::MAX),
        (carried, 1, 0),
    ] {
        let events: Vec<_> = client
            .object_events
            .iter()
            .filter(|(obj, _, _)| *obj == id)
            .collect();
        assert_eq!(events.len(), 1);
        let (_, opcode, bytes) = events[0];
        assert_eq!(*opcode, 1); // wp_presentation_feedback.presented
        let fields: Vec<_> = bytes
            .chunks_exact(4)
            .map(|w| u32::from_ne_bytes(w.try_into().unwrap()))
            .collect();
        assert_eq!(&fields[3..], &[16_666_666, high, low, 0]);
        let stamp = ((u64::from(fields[0]) << 32 | u64::from(fields[1])) * 1_000_000_000)
            + u64::from(fields[2]);
        stamps.push(stamp);
    }
    assert!(stamps[0] > 0);
    assert_eq!(
        stamps[0], stamps[1],
        "same commit must receive one presentation time"
    );
    assert!(stamps[2] >= stamps[1]);
}

#[test]
fn flip_feedback_survives_replacement_and_retirement_is_not_presentation() {
    use tessera_primitives::completion::{FlipSignal, FlipStamp};
    let (mut server, mut client, registry, surface, presentation, pixels) = setup();
    let mut globals = Vec::new();
    let registry2 = client.send_get_registry();
    client
        .roundtrip(&mut server, registry2, &mut globals)
        .unwrap();
    let output = globals.iter().find(|g| g.interface == "wl_output").unwrap();
    let outputs = [
        client.send_bind(registry2, output),
        client.send_bind(registry2, output),
    ];
    let submit = |server: &mut Server, client: &mut WireClient, red| {
        let id = client.alloc_id();
        client.send(presentation, 1, &words(&[surface, id]));
        let cb = client.alloc_id();
        client.send(surface, 3, &words(&[cb]));
        let buffer = client.alloc_id();
        client.send(pixels, 1, &words(&[buffer, red, 0, 0, u32::MAX]));
        client.send(surface, 1, &words(&[buffer, 0, 0]));
        client.send(surface, 6, &[]);
        client.roundtrip(server, registry, &mut Vec::new()).unwrap();
        let (signal, receipt) = FlipSignal::pending();
        server.send_frame_callbacks_with_output_samples(
            104,
            PresentedSurfaces::All,
            Some(&["DP-1"]),
            &|_| None,
            Some(&mut |connector| {
                assert_eq!(connector, "DP-1");
                Some(receipt.clone())
            }),
        );
        server.resolve_presentation_feedback();
        client.roundtrip(server, registry, &mut Vec::new()).unwrap();
        assert!(
            client
                .object_events
                .iter()
                .any(|(obj, op, _)| *obj == cb && *op == 0)
        );
        assert!(!client.object_events.iter().any(|(obj, _, _)| *obj == id));
        (id, signal)
    };
    let (first, flip) = submit(&mut server, &mut client, 0);
    let (second, retire) = submit(&mut server, &mut client, u32::MAX);
    flip.presented(FlipStamp {
        monotonic_ns: 3_000_000_042,
        sequence: (1 << 32) + 5,
        hardware_clock: true,
        vsync: true,
        variable_refresh: false,
    });
    retire.retired();
    server.resolve_presentation_feedback();
    server.resolve_presentation_feedback();
    client
        .roundtrip(&mut server, registry, &mut Vec::new())
        .unwrap();
    let events: Vec<_> = client
        .object_events
        .iter()
        .filter(|(obj, _, _)| *obj == first || *obj == second)
        .cloned()
        .collect();
    assert_eq!(
        events,
        vec![
            (first, 0, words(&[outputs[0]])),
            (first, 0, words(&[outputs[1]])),
            (first, 1, words(&[0, 3, 42, 16_666_666, 1, 5, 7])),
            (second, 2, vec![])
        ]
    );
    let (_, late) = submit(&mut server, &mut client, 0);
    drop(client);
    server.dispatch();
    late.presented(Default::default());
    server.resolve_presentation_feedback();
}
