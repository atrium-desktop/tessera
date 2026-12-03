//! End-to-end checks for the multi-GPU output contract (ADR-0276) across the
//! IPC boundary: a foreign-output scanout device id and its `foreign` flag must
//! survive projection into the protocol `OutputInfo`, and VRR/scanout fields
//! must stay consistent with the model they came from.

use tessera_desktop::output::{
    OutputInfo, OutputKind, OutputRole, OutputRoleSource, OutputScanoutDevice, OutputVrr,
};
use tessera_protocol::OutputVrrStatus;
use tessera_protocol::schema::OutputInfo as ProtoOutputInfo;

fn output(connector: &str, origin_x: i32, dev_id: u64, foreign: bool) -> OutputInfo {
    OutputInfo {
        connector: connector.into(),
        geometry: tessera_desktop::output::OutputGeometry {
            mode: tessera_desktop::output::OutputMode {
                width: 1920,
                height: 1080,
                refresh_mhz: 60_000,
            },
            scale: tessera_desktop::output::Scale::IDENTITY,
            transform: tessera_primitives::Transform::Normal,
            logical_origin: tessera_primitives::Point { x: origin_x, y: 0 },
            logical_size_override: None,
        },
        kind: OutputKind::External,
        available_modes: Vec::new(),
        color_caps: Default::default(),
        role: OutputRole::Extend,
        role_source: OutputRoleSource::Auto,
        vrr: OutputVrr { capable: true },
        scanout_device: OutputScanoutDevice { dev_id, foreign },
    }
}

#[test]
fn foreign_output_scanout_identity_and_vrr_survive_protocol_projection() {
    let outputs = vec![
        output("eDP-1", 0, 0xE200, false),
        output("HDMI-A-1", 1920, 0xE201, true),
    ];
    let engaged = std::collections::BTreeMap::from([
        ("eDP-1".to_owned(), false),
        ("HDMI-A-1".to_owned(), true),
    ]);
    let projected: Vec<ProtoOutputInfo> = ProtoOutputInfo::project_with_vrr(&outputs, &engaged);
    assert_eq!(projected.len(), 2);
    // Projection sorts by connector name: "HDMI-A-1" precedes "eDP-1".
    let by_connector = |connector: &str| {
        projected
            .iter()
            .find(|output| output.connector == connector)
            .expect("projected output")
    };

    // A capable but disengaged output reports `capable` with `engaged = false`,
    // and keeps its own scanout device with `foreign: false`.
    let local = by_connector("eDP-1");
    let local_json = serde_json::to_string(local).expect("serialize local output");
    assert!(
        local_json.contains(r#""scanout_device":{"dev_id":57856,"foreign":false}"#),
        "local scanout ownership is explicit on the wire: {local_json}"
    );
    assert_eq!(
        local.vrr,
        OutputVrrStatus {
            capable: true,
            engaged: false,
        }
    );
    assert_eq!(local.scanout_device.dev_id, 0xE200);
    assert!(!local.scanout_device.foreign);

    // The foreign monitor carries its own scanout device and engaged VRR.
    let foreign = by_connector("HDMI-A-1");
    assert_eq!(
        foreign.vrr,
        OutputVrrStatus {
            capable: true,
            engaged: true,
        }
    );
    assert_eq!(
        foreign.geometry.as_ref().map(|g| g.logical_origin.x),
        Some(1920)
    );

    // Round-trip through the wire shape keeps the device id and foreign flag.
    let json = serde_json::to_string(foreign).expect("serialize foreign output");
    assert!(
        json.contains(r#""scanout_device":{"dev_id":57857,"foreign":true}"#),
        "foreign scanout ownership must reach IPC: {json}"
    );
    let decoded: ProtoOutputInfo = serde_json::from_str(&json).expect("deserialize output");
    assert_eq!(decoded.vrr, foreign.vrr);
    assert_eq!(decoded.connector, "HDMI-A-1");
    assert_eq!(decoded.scanout_device.dev_id, 0xE201);
    assert!(decoded.scanout_device.foreign);
}
