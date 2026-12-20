//! Wi-Fi Display subelements shared by both P2P providers.

use super::DisplayCapabilities;
use crate::wfd::ie::{DeviceInformation, DeviceType, WfdIe};

/// The maximum throughput this source advertises, in Mbit/s.
const ADVERTISED_THROUGHPUT_MBPS: u16 = 50;

/// Decode a peer's `WfdIEs` into the port's capability vocabulary.
///
/// An empty list (a printer, most phones in idle) is `None`: no Display
/// interface at all, which the port keeps distinct from "display but no sink".
/// A list that does not decode is also `None`, with the reason logged, because
/// a peer whose advertisement cannot be read must not be offered as castable.
pub(super) fn display_from_wfd_ies(bytes: &[u8]) -> Option<DisplayCapabilities> {
    if bytes.is_empty() {
        return None;
    }
    let information = match WfdIe::decode_subelements(bytes) {
        Ok(ie) => ie.device_information()?,
        Err(error) => {
            log::warn!("radio: unreadable peer WFD IEs {bytes:02x?}: {error}");
            return None;
        }
    };
    let role = information.device_type();
    Some(DisplayCapabilities {
        source: role.is_source(),
        sink: role.is_sink(),
        port: information.control_port().filter(|port| *port != 0),
        // Audio/UIBC/content protection live in other subelements (extended
        // capability, content protection) that sinks rarely put in a probe
        // response; the session's M3/M4 exchange is where they are negotiated.
        has_audio: false,
        has_uibc: false,
        has_content_protection: false,
        max_throughput_mbps: information.max_throughput_mbps().filter(|v| *v != 0),
    })
}

/// The WFD IEs this source advertises during group formation: Device
/// Information only, role **source**, session available, our control port.
pub(super) fn source_wfd_ies(advertisement: &DisplayCapabilities) -> Vec<u8> {
    let role = if advertisement.sink {
        DeviceType::DualRole
    } else {
        DeviceType::Source
    };
    let information = DeviceInformation::from_role(role, true).with_endpoint(
        advertisement
            .port
            .unwrap_or(crate::firewall::WFD_CONTROL_PORT),
        ADVERTISED_THROUGHPUT_MBPS,
    );
    WfdIe {
        subelements: vec![information.subelement()],
    }
    .encode_subelements()
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The reference Skyworth A3F_99E, as NetworkManager reported it.
    const SKYWORTH: [u8; 9] = [0x00, 0x00, 0x06, 0x00, 0x11, 0x1c, 0x44, 0x00, 0x32];

    #[test]
    fn the_reference_tv_is_a_castable_sink() {
        let display = display_from_wfd_ies(&SKYWORTH).expect("a display peer");
        assert!(display.sink);
        assert!(!display.source);
        assert_eq!(display.port, Some(7236));
        assert_eq!(display.max_throughput_mbps, Some(50));
        assert!(display.can_receive_cast());
    }

    #[test]
    fn a_peer_without_wfd_ies_has_no_display_interface() {
        // The HP and Epson printers next to the TV report `WfdIEs: ay 0`.
        assert_eq!(display_from_wfd_ies(&[]), None);
    }

    #[test]
    fn an_unreadable_advertisement_is_not_offered_as_castable() {
        assert_eq!(display_from_wfd_ies(&[0x00, 0x00, 0x09, 0x00]), None);
        // Subelements without Device Information carry no role at all.
        assert_eq!(display_from_wfd_ies(&[0x07, 0x00, 0x02, 0x00, 0x01]), None);
    }

    #[test]
    fn a_source_peer_is_a_display_but_not_castable() {
        let phone = [0x00, 0x00, 0x06, 0x00, 0x10, 0x1c, 0x44, 0x00, 0x32];
        let display = display_from_wfd_ies(&phone).expect("display");
        assert!(display.source && !display.sink);
    }

    #[test]
    fn our_advertisement_is_a_source_with_our_port() {
        let ies = source_wfd_ies(&DisplayCapabilities::source_only(7236));
        assert_eq!(
            ies,
            vec![0x00, 0x00, 0x06, 0x00, 0x10, 0x1c, 0x44, 0x00, 0x32]
        );
        let decoded = display_from_wfd_ies(&ies).expect("decodes");
        assert!(decoded.source && !decoded.sink);
    }
}
