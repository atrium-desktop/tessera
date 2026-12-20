//! The radio port: what a caster needs from a Wi-Fi Display P2P authority.
//!
//! The trait exists so the discovery and casting use cases can be driven by a
//! scripted authority in tests. Two production authorities implement it.
//!
//! - [`kestrel`] — the Kestrel orchestrator (`com.hihusky.Kestrel.P2P`);
//! - [`networkmanager`] — NetworkManager's `wifi-p2p` device, for hosts that run
//!   NetworkManager with wpa_supplicant.
//!
//! [`open_system`] picks one: Kestrel when a P2P-capable Kestrel device is
//! running, otherwise NetworkManager.
//!
//! Nothing here owns the station link: the wireless subsystem does that
//! ([ADR-0190](../docs/adr/0190-wireless-backends-are-selected-and-capability-declared.md)).
//! The caster owns only the **P2P role** — a role the authority exposes separately,
//! with its own device/session object.

mod advertisement;
pub mod kestrel;
pub mod networkmanager;

/// Failures shared by the two P2P providers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RadioError {
    BusUnavailable(String),
    NotAuthorized(String),
    Unsupported(String),
    InvalidArguments(String),
    Protocol(String),
}

impl std::fmt::Display for RadioError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BusUnavailable(reason) => write!(formatter, "system bus unavailable: {reason}"),
            Self::NotAuthorized(reason) => write!(formatter, "not authorized: {reason}"),
            Self::Unsupported(reason) => write!(formatter, "unsupported: {reason}"),
            Self::InvalidArguments(reason) => write!(formatter, "invalid arguments: {reason}"),
            Self::Protocol(reason) => write!(formatter, "unexpected answer: {reason}"),
        }
    }
}

impl std::error::Error for RadioError {}

/// A peer's WiFi Display capability advertisement.
///
/// Every field is optional-in-spirit: a peer may advertise a Display interface
/// without a usable port, and a peer may not advertise Display at all. The
/// distinction between "not a sink" and "we could not read it" is kept by
/// [`DiscoveredPeer::display`] being `Option`, never a zeroed struct.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayCapabilities {
    pub source: bool,
    pub sink: bool,
    pub port: Option<u16>,
    pub has_audio: bool,
    pub has_uibc: bool,
    pub has_content_protection: bool,
    /// Maximum average throughput from WFD Device Information, when supplied.
    pub max_throughput_mbps: Option<u16>,
}

impl DisplayCapabilities {
    /// What this caster advertises: a **source only**.
    /// This caster sends video and never advertises a receive capability.
    pub fn source_only(port: u16) -> Self {
        Self {
            source: true,
            sink: false,
            port: Some(port),
            has_audio: false,
            has_uibc: false,
            has_content_protection: false,
            max_throughput_mbps: None,
        }
    }

    /// Whether this peer can receive a cast.
    ///
    /// Only the **sink role** is required. Miracast makes the source the RTSP
    /// *server*: the source listens on its own control port (advertised in its
    /// WFD IE) and the sink connects to it. A sink therefore does not need to
    /// advertise a port of its own, and treating an absent `Port` as "not
    /// castable" rejects the ordinary case.
    pub fn can_receive_cast(&self) -> bool {
        self.sink
    }
}

/// A P2P peer the authority discovered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredPeer {
    /// The authority's object path, used to connect to this peer.
    pub path: String,
    /// A human name, when the peer supplies one.
    pub name: Option<String>,
    /// The peer's device address, when the authority reports it.
    pub device_address: Option<String>,
    /// `None` when the peer advertises no Display interface at all (most
    /// non-Miracast P2P peers), which is not the same as advertising no sink.
    pub display: Option<DisplayCapabilities>,
    /// Whether this peer is currently connected in a P2P group.
    pub connected: bool,
    /// The network interface for the P2P group, if connected.
    pub connected_interface: Option<String>,
    /// The IP address of the peer reported by the authority, if connected.
    pub connected_ip: Option<String>,
}

impl DiscoveredPeer {
    /// A one-line reason this peer cannot receive a cast, or `None` when it can.
    ///
    /// Naming the reason is the point: "not in the list", "no Display
    /// interface", and "display but no sink" have completely different causes.
    pub fn cast_blocker(&self) -> Option<&'static str> {
        match &self.display {
            None => Some("advertises no Wi-Fi Display capability"),
            Some(display) if !display.sink => Some("advertises itself as a source, not a sink"),
            Some(_) => None,
        }
    }
}

/// The radio operations a caster needs.
///
/// Each provider checks device readiness when opened. The system service
/// owns radio power. Discovery and group formation are explicit actions.
pub trait P2pRadio {
    /// The system authority behind this radio, for traces and errors.
    fn authority(&self) -> &'static str {
        "scripted"
    }

    /// Register this caster as a WiFi Display source.
    fn register_source(&self, advertisement: DisplayCapabilities) -> Result<(), RadioError>;

    /// Remove this connection's display-service registration.
    fn unregister_source(&self) -> Result<(), RadioError>;

    /// Begin P2P discovery.
    fn request_discovery(&self) -> Result<(), RadioError>;

    /// The P2P peers currently known to the authority.
    fn peers(&self) -> Result<Vec<DiscoveredPeer>, RadioError>;

    /// Form a P2P group with the chosen peer.
    fn form_group(&self, peer_path: &str) -> Result<(), RadioError>;

    /// Disconnect an active P2P group with the chosen peer.
    fn disconnect_peer(&self, peer_path: &str) -> Result<(), RadioError>;
}

/// Try running providers in priority order. Open a single ready radio and
/// keep the reason for each absence when neither can serve the request.
fn open_preferred<T>(
    kestrel: impl FnOnce() -> Result<T, RadioError>,
    networkmanager: impl FnOnce() -> Result<T, RadioError>,
) -> Result<T, RadioError> {
    let first = match kestrel() {
        Ok(radio) => return Ok(radio),
        Err(error) => error,
    };
    match networkmanager() {
        Ok(radio) => Ok(radio),
        Err(second) => match (first, second) {
            (RadioError::Unsupported(k), RadioError::Unsupported(n)) => {
                Err(RadioError::Unsupported(format!(
                    "no Wi-Fi Display P2P authority: Kestrel: {k}; NetworkManager: {n}"
                )))
            }
            (RadioError::Unsupported(_), error) | (error, _) => Err(error),
        },
    }
}

/// Open a ready device without D-Bus-activating a radio manager.
pub fn open_system() -> Result<Box<dyn P2pRadio>, RadioError> {
    open_preferred(
        || {
            kestrel::KestrelRadio::open().map(|radio| {
                log::info!("radio: Kestrel P2P device {}", radio.device());
                Box::new(radio) as Box<dyn P2pRadio>
            })
        },
        || {
            networkmanager::NmRadio::open().map(|radio| {
                log::info!("radio: NetworkManager wifi-p2p device {}", radio.device());
                Box::new(radio) as Box<dyn P2pRadio>
            })
        },
    )
}

/// Sort peers for display: castable peers first, then by name, then by path.
///
/// Deterministic output matters because a trace of two runs must be comparable,
/// and because an operator picks a peer from the list by position.
pub fn sort_peers(peers: &mut [DiscoveredPeer]) {
    peers.sort_by(|left, right| {
        let left_castable = left.cast_blocker().is_none();
        let right_castable = right.cast_blocker().is_none();
        right_castable
            .cmp(&left_castable)
            .then_with(|| {
                left.name
                    .as_deref()
                    .unwrap_or("")
                    .cmp(right.name.as_deref().unwrap_or(""))
            })
            .then_with(|| left.path.cmp(&right.path))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(
        path: &str,
        name: Option<&str>,
        display: Option<DisplayCapabilities>,
    ) -> DiscoveredPeer {
        DiscoveredPeer {
            path: path.to_owned(),
            name: name.map(str::to_owned),
            device_address: None,
            display,
            connected: false,
            connected_interface: None,
            connected_ip: None,
        }
    }

    #[test]
    fn a_source_advertisement_never_offers_a_sink() {
        let advertisement = DisplayCapabilities::source_only(19_000);
        assert!(advertisement.source);
        assert!(!advertisement.sink);
        assert_eq!(advertisement.port, Some(19_000));
        assert!(
            !advertisement.can_receive_cast(),
            "a source does not receive"
        );
    }

    #[test]
    fn each_peer_blocker_names_its_own_cause() {
        assert_eq!(
            peer("/p/1", None, None).cast_blocker(),
            Some("advertises no Wi-Fi Display capability")
        );
        let source_only = DisplayCapabilities {
            source: true,
            sink: false,
            port: Some(7236),
            has_audio: false,
            has_uibc: false,
            has_content_protection: false,
            max_throughput_mbps: None,
        };
        assert_eq!(
            peer("/p/2", None, Some(source_only)).cast_blocker(),
            Some("advertises itself as a source, not a sink")
        );
        let no_port = DisplayCapabilities {
            source: false,
            sink: true,
            port: None,
            has_audio: false,
            has_uibc: false,
            has_content_protection: false,
            max_throughput_mbps: None,
        };
        assert_eq!(
            peer("/p/3", None, Some(no_port)).cast_blocker(),
            None,
            "a sink without an advertised port is still castable: the source is the RTSP server"
        );
        let zero_port = DisplayCapabilities {
            port: Some(0),
            ..no_port
        };
        assert_eq!(
            peer("/p/4", None, Some(zero_port)).cast_blocker(),
            None,
            "the sink's advertised port is informational, not a precondition"
        );
    }

    #[test]
    fn a_real_sink_has_no_blocker() {
        let sink = DisplayCapabilities {
            source: false,
            sink: true,
            port: Some(7236),
            has_audio: true,
            has_uibc: true,
            has_content_protection: false,
            max_throughput_mbps: None,
        };
        let peer = peer("/p/1", Some("TV"), Some(sink));
        assert!(peer.cast_blocker().is_none());
        assert!(sink.can_receive_cast());
    }

    #[test]
    fn peers_sort_castable_first_then_by_name_then_by_path() {
        let sink = DisplayCapabilities {
            source: false,
            sink: true,
            port: Some(7236),
            has_audio: false,
            has_uibc: false,
            has_content_protection: false,
            max_throughput_mbps: None,
        };
        let mut peers = vec![
            peer("/p/z", Some("Zeta"), Some(sink)),
            peer("/p/a", None, None),
            peer("/p/b", Some("Beta"), Some(sink)),
            peer("/p/0", None, Some(sink)),
        ];
        sort_peers(&mut peers);
        let order: Vec<&str> = peers.iter().map(|peer| peer.path.as_str()).collect();
        assert_eq!(
            order,
            vec!["/p/0", "/p/b", "/p/z", "/p/a"],
            "castable first (unnamed, then Beta, then Zeta), then the non-castable"
        );
    }

    #[test]
    fn a_ready_kestrel_short_circuits_the_networkmanager_probe() {
        assert_eq!(
            open_preferred(|| Ok("Kestrel"), || panic!("unexpected probe")),
            Ok("Kestrel")
        );
        assert_eq!(
            open_preferred(
                || Err(RadioError::Unsupported("no P2P".into())),
                || Ok("NM")
            ),
            Ok("NM")
        );
    }

    #[test]
    fn missing_devices_and_an_unverified_radio_are_distinct() {
        let missing = || Err::<(), _>(RadioError::Unsupported("no device".into()));
        let error = open_preferred(missing, missing).unwrap_err().to_string();
        assert!(error.contains("Kestrel") && error.contains("NetworkManager"));
        let denied = || Err(RadioError::NotAuthorized("policy".into()));
        assert_eq!(open_preferred(missing, denied), denied());
        assert_eq!(open_preferred(denied, missing), denied());
    }

    #[test]
    fn sorting_is_stable_across_runs() {
        let sink = DisplayCapabilities {
            source: false,
            sink: true,
            port: Some(1),
            has_audio: false,
            has_uibc: false,
            has_content_protection: false,
            max_throughput_mbps: None,
        };
        let make = || {
            vec![
                peer("/p/2", Some("Same"), Some(sink)),
                peer("/p/1", Some("Same"), Some(sink)),
                peer("/p/3", None, None),
            ]
        };
        let mut first = make();
        sort_peers(&mut first);
        let mut second = make();
        sort_peers(&mut second);
        assert_eq!(first, second);
        assert_eq!(first[0].path, "/p/1", "equal names fall back to the path");
    }
}
