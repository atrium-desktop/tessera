//! The observing layer: the only place that touches the OS, a bus, or a
//! subprocess. It produces [`Verdict`]s and never interprets them; the meaning
//! lives in [`crate::probe`].
//!
//! Every observation is **read-only**. The probe must be safe to run on a live
//! session at any time, so nothing here writes a property, enables an adapter,
//! or starts a scan.

use crate::probe::{CastReport, PipelineReport, RadioReport, Verdict};
use crate::radio::RadioError;

fn radio_verdict(result: Result<bool, RadioError>) -> Verdict<()> {
    match result {
        Ok(true) => Verdict::Observed(()),
        Ok(false) | Err(RadioError::Unsupported(_)) => Verdict::Absent,
        Err(error) => Verdict::Unverified(error.to_string()),
    }
}

/// Observe both halves of the Miracast capability.
///
/// A failure to reach the session bus degrades only the pipeline verdicts that
/// need it; a failure to reach the system bus degrades only the radio verdicts.
/// Neither is promoted into a capability.
pub fn probe() -> CastReport {
    CastReport {
        radio: probe_radio(),
        pipeline: probe_pipeline(),
        inbound: crate::firewall::observe(crate::firewall::WFD_CONTROL_PORT),
    }
}

fn probe_radio() -> RadioReport {
    RadioReport {
        kestrel_p2p: radio_verdict(crate::radio::kestrel::observe_p2p_device()),
        networkmanager_p2p: radio_verdict(crate::radio::networkmanager::observe_p2p_device()),
    }
}
fn probe_pipeline() -> PipelineReport {
    PipelineReport {
        h264_encoder: observe_h264_encoder(),
        pipewire: observe_pipewire(),
        screencast_portal: observe_screencast_portal(),
    }
}

/// Ask `vainfo` for an H.264 encode entry point.
///
/// `vainfo` is the distribution-standard reporter for VA-API configurations and
/// reports entry points per driver; without it the verdict is unknown, never
/// assumed. Reading the driver's `.so` files would say only that a *driver* is
/// installed, not that an encode entry point exists, so it is deliberately not
/// used as a substitute.
fn observe_h264_encoder() -> Verdict<()> {
    let output = match std::process::Command::new("vainfo").output() {
        Ok(output) => output,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Verdict::Unverified("vainfo is not installed".into());
        }
        Err(error) => return Verdict::Unverified(format!("vainfo failed to run: {error}")),
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let encoder = stdout
        .lines()
        .any(|line| line.contains("VAProfileH264") && line.contains("VAEntrypointEncSlice"));
    // A driver that initializes but exposes no H.264 encode entry point is a
    // definite absence; `vainfo` also exits non-zero when nothing initializes.
    if encoder {
        Verdict::Observed(())
    } else {
        Verdict::Absent
    }
}

/// Whether a PipeWire daemon socket exists in the runtime directory.
fn observe_pipewire() -> Verdict<()> {
    let runtime = match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) => std::path::PathBuf::from(dir),
        None => return Verdict::Unverified("XDG_RUNTIME_DIR is not set".into()),
    };
    if runtime.join("pipewire-0").exists() {
        Verdict::Observed(())
    } else {
        Verdict::Absent
    }
}

/// Whether the session bus offers the desktop portal, which is how the caster
/// obtains a virtual source without a compositor scope.
fn observe_screencast_portal() -> Verdict<()> {
    let session = match tessera_dbus::Connection::session() {
        Ok(connection) => connection,
        Err(error) => return Verdict::Unverified(format!("session bus unavailable: {error}")),
    };
    // Asking the bus rather than activating the portal keeps the probe inert.
    match session.name_has_owner("org.freedesktop.portal.Desktop") {
        Ok(true) => Verdict::Observed(()),
        Ok(false) => Verdict::Absent,
        Err(error) => Verdict::Unverified(format!("session bus query failed: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_service_reads_as_absent_and_a_refusal_reads_as_unknown() {
        assert_eq!(radio_verdict(Ok(false)), Verdict::Absent);
        assert_eq!(radio_verdict(Ok(true)), Verdict::Observed(()));
        assert_eq!(
            radio_verdict(Err(RadioError::Unsupported("no device".into()))),
            Verdict::Absent
        );
        for error in [
            RadioError::NotAuthorized("denied".into()),
            RadioError::Protocol("odd".into()),
            RadioError::BusUnavailable("no socket".into()),
        ] {
            assert!(matches!(radio_verdict(Err(error)), Verdict::Unverified(_)));
        }
    }
}
