//! Tessera's chrome glyph set (ADR-0262).
//!
//! Since Optics v0.0.88 (Optics ADR-0174) optics-ui bundles no icon pack:
//! only the four chevrons and check mark stay built in (`optics_ui::Icon`),
//! and every other glyph is vector geometry the host registers on each
//! `optics_ui` context. Tessera owns the glyphs its chrome draws here, as
//! precompiled 24×24 path commands (`glyphs`), so nothing parses SVG at
//! runtime.
//!
//! Registration is per context and must happen before anything else
//! registers icons on it: [`install`] registers every [`Glyph`] in
//! declaration order right after the context is created. A fresh registry
//! hands out slots sequentially, so every context Tessera installs into
//! assigns the same ids, and [`Glyph::id`] can resolve a glyph without a
//! handle to the context. [`install`] verifies that and reports a context
//! whose ids diverge rather than letting it draw the wrong glyphs.

mod glyphs;

use std::sync::OnceLock;

use optics_ui::sys::optics_ui_icon_id;
use optics_ui::{IconId, IconPath, Ui, VectorIcon};

/// A Tessera chrome glyph. Declaration order is registration order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum Glyph {
    AlertTriangle,
    BatteryCharging,
    Bell,
    BellOff,
    Bluetooth,
    Cast,
    Crop,
    Edit,
    Eye,
    Grid,
    Headphones,
    Image,
    Info,
    Key,
    Layout,
    Lock,
    Mic,
    MicOff,
    Monitor,
    Moon,
    MousePointer,
    Pause,
    Play,
    Power,
    RefreshCw,
    RotateCw,
    Search,
    Settings,
    Shield,
    SkipBack,
    SkipForward,
    Sliders,
    Speaker,
    Sun,
    Users,
    Volume1,
    Volume2,
    VolumeX,
    Wifi,
    X,
    Zap,
    /// The Bluetooth rune struck through: the radio-off mark (ADR-0175).
    BluetoothOff,
    /// A keyboard with three illumination rays: the keyboard backlight.
    KeyboardBacklight,
    /// A macOS-style application window frame with titlebar and traffic-light dots.
    AppWindow,
    /// Steaming cup.
    Coffee,
    /// A split disc for light and dark appearance.
    Appearance,
    /// Compact filled padlock for secured Wi-Fi networks.
    NetworkLock,
    /// Crossed-out eye for hiding sensitive input (e.g. passwords).
    EyeOff,
    /// Battery outline without a charging bolt (unplugged / on battery).
    Battery,
    /// Upright-slanted filled lightning bolt embedded inside a charging battery gauge.
    ChargingBolt,
    /// Uniform stroke-expanded knockout halo behind [`Glyph::ChargingBolt`].
    ChargingBoltHalo,
}

impl Glyph {
    /// Every glyph, in registration order.
    pub const ALL: [Glyph; 51] = [
        Glyph::AlertTriangle,
        Glyph::BatteryCharging,
        Glyph::Bell,
        Glyph::BellOff,
        Glyph::Bluetooth,
        Glyph::Cast,
        Glyph::Crop,
        Glyph::Edit,
        Glyph::Eye,
        Glyph::Grid,
        Glyph::Headphones,
        Glyph::Image,
        Glyph::Info,
        Glyph::Key,
        Glyph::Layout,
        Glyph::Lock,
        Glyph::Mic,
        Glyph::MicOff,
        Glyph::Monitor,
        Glyph::Moon,
        Glyph::MousePointer,
        Glyph::Pause,
        Glyph::Play,
        Glyph::Power,
        Glyph::RefreshCw,
        Glyph::RotateCw,
        Glyph::Search,
        Glyph::Settings,
        Glyph::Shield,
        Glyph::SkipBack,
        Glyph::SkipForward,
        Glyph::Sliders,
        Glyph::Speaker,
        Glyph::Sun,
        Glyph::Users,
        Glyph::Volume1,
        Glyph::Volume2,
        Glyph::VolumeX,
        Glyph::Wifi,
        Glyph::X,
        Glyph::Zap,
        Glyph::BluetoothOff,
        Glyph::KeyboardBacklight,
        Glyph::AppWindow,
        Glyph::Coffee,
        Glyph::Appearance,
        Glyph::NetworkLock,
        Glyph::EyeOff,
        Glyph::Battery,
        Glyph::ChargingBolt,
        Glyph::ChargingBoltHalo,
    ];

    /// The Bluetooth glyph for a radio that is on (`true`) or off.
    #[must_use]
    pub fn bluetooth(enabled: bool) -> Glyph {
        if enabled {
            Glyph::Bluetooth
        } else {
            Glyph::BluetoothOff
        }
    }

    /// The optics-ui icon id this glyph was registered under, or
    /// [`IconId::NONE`] (draws nothing) before [`install`] ran.
    #[must_use]
    pub fn id(self) -> IconId {
        IDS.get().map_or(IconId::NONE, |ids| ids[self as usize])
    }

    fn commands(self) -> &'static [glyphs::Cmd] {
        match self {
            Glyph::AlertTriangle => glyphs::ALERT_TRIANGLE,
            Glyph::BatteryCharging => glyphs::BATTERY_CHARGING,
            Glyph::Bell => glyphs::BELL,
            Glyph::BellOff => glyphs::BELL_OFF,
            Glyph::Bluetooth => glyphs::BLUETOOTH,
            Glyph::Cast => glyphs::CAST,
            Glyph::Crop => glyphs::CROP,
            Glyph::Edit => glyphs::EDIT,
            Glyph::Eye => glyphs::EYE,
            Glyph::Grid => glyphs::GRID,
            Glyph::Headphones => glyphs::HEADPHONES,
            Glyph::Image => glyphs::IMAGE,
            Glyph::Info => glyphs::INFO,
            Glyph::Key => glyphs::KEY,
            Glyph::Layout => glyphs::LAYOUT,
            Glyph::Lock => glyphs::LOCK,
            Glyph::Mic => glyphs::MIC,
            Glyph::MicOff => glyphs::MIC_OFF,
            Glyph::Monitor => glyphs::MONITOR,
            Glyph::Moon => glyphs::MOON,
            Glyph::MousePointer => glyphs::MOUSE_POINTER,
            Glyph::Pause => glyphs::PAUSE,
            Glyph::Play => glyphs::PLAY,
            Glyph::Power => glyphs::POWER,
            Glyph::RefreshCw => glyphs::REFRESH_CW,
            Glyph::RotateCw => glyphs::ROTATE_CW,
            Glyph::Search => glyphs::SEARCH,
            Glyph::Settings => glyphs::SETTINGS,
            Glyph::Shield => glyphs::SHIELD,
            Glyph::SkipBack => glyphs::SKIP_BACK,
            Glyph::SkipForward => glyphs::SKIP_FORWARD,
            Glyph::Sliders => glyphs::SLIDERS,
            Glyph::Speaker => glyphs::SPEAKER,
            Glyph::Sun => glyphs::SUN,
            Glyph::Users => glyphs::USERS,
            Glyph::Volume1 => glyphs::VOLUME_1,
            Glyph::Volume2 => glyphs::VOLUME_2,
            Glyph::VolumeX => glyphs::VOLUME_X,
            Glyph::Wifi => glyphs::WIFI,
            Glyph::X => glyphs::X,
            Glyph::Zap => glyphs::ZAP,
            Glyph::BluetoothOff => glyphs::BLUETOOTH_OFF,
            Glyph::KeyboardBacklight => glyphs::KEYBOARD_BACKLIGHT,
            Glyph::AppWindow => glyphs::APP_WINDOW,
            Glyph::Coffee => glyphs::COFFEE,
            Glyph::Appearance => glyphs::APPEARANCE,
            Glyph::NetworkLock => glyphs::NETWORK_LOCK,
            Glyph::EyeOff => glyphs::EYE_OFF,
            Glyph::Battery => glyphs::BATTERY,
            Glyph::ChargingBolt | Glyph::ChargingBoltHalo => glyphs::CHARGING_BOLT,
        }
    }
}

impl From<Glyph> for IconId {
    fn from(glyph: Glyph) -> Self {
        glyph.id()
    }
}

impl From<Glyph> for optics_ui_icon_id {
    fn from(glyph: Glyph) -> Self {
        glyph.id().raw()
    }
}

/// Ids assigned by the first context [`install`] registered into.
static IDS: OnceLock<[IconId; Glyph::ALL.len()]> = OnceLock::new();

/// Why [`install`] could not make [`Glyph::id`] valid for a context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallError {
    /// optics-ui rejected a glyph's geometry or ran out of memory.
    Rejected(Glyph),
    /// The context assigned a different id than earlier contexts did: it
    /// already had icons registered before [`install`] ran.
    Diverged {
        glyph: Glyph,
        expected: u32,
        actual: u32,
    },
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected(glyph) => write!(f, "optics-ui rejected the {glyph:?} glyph"),
            Self::Diverged {
                glyph,
                expected,
                actual,
            } => write!(
                f,
                "{glyph:?} registered as icon {actual:#x}, expected {expected:#x}: \
                 install glyphs before registering any other icon"
            ),
        }
    }
}

impl std::error::Error for InstallError {}

/// Build a single [`IconPath`] from the command encoding in [`glyphs`].
fn build_path(commands: &[glyphs::Cmd]) -> IconPath {
    commands
        .iter()
        .fold(IconPath::new(), |path, &(kind, p)| match kind {
            0 => path.move_to(p[0], p[1]),
            1 => path.line_to(p[0], p[1]),
            2 => path.cubic_to(p[0], p[1], p[2], p[3], p[4], p[5]),
            3 => path.quad_to(p[0], p[1], p[2], p[3]),
            4 => path.close(),
            5 => path.circle(p[0], p[1], p[2]),
            _ => path.rect(p[0], p[1], p[2], p[3]),
        })
}

/// Build a foreground path from the command encoding in [`glyphs`].
fn vector_icon(glyph: Glyph) -> VectorIcon {
    let commands = glyph.commands();
    match glyph {
        Glyph::NetworkLock
        | Glyph::Play
        | Glyph::Pause
        | Glyph::SkipBack
        | Glyph::SkipForward
        | Glyph::ChargingBolt => VectorIcon::new().fill(build_path(commands)),
        Glyph::ChargingBoltHalo => {
            // Fill + 2/24 stroke produces a uniform outward knockout moat
            // around every edge, including the bolt's narrow center waist.
            VectorIcon::new()
                .fill(build_path(commands))
                .stroke(build_path(commands))
        }
        Glyph::Wifi => {
            // Two concentric 2/24 stroke arcs with round end caps plus a
            // filled signal dot so the weight and optical height match the
            // rest of the stroke icon set without crowding at 15 px.
            let mut arcs = IconPath::new();
            let mut fills = IconPath::new();
            for &(kind, p) in commands {
                match kind {
                    0 => {
                        arcs = arcs.move_to(p[0], p[1]);
                        fills = fills.circle(p[0], p[1], 1.0);
                    }
                    2 => {
                        arcs = arcs.cubic_to(p[0], p[1], p[2], p[3], p[4], p[5]);
                        fills = fills.circle(p[4], p[5], 1.0);
                    }
                    5 => fills = fills.circle(p[0], p[1], p[2]),
                    _ => {}
                }
            }
            VectorIcon::new().stroke(arcs).fill(fills)
        }
        Glyph::Appearance => VectorIcon::new()
            .fill(build_path(commands))
            .stroke(IconPath::new().circle(12.0, 12.0, 9.0)),
        Glyph::BellOff | Glyph::MicOff | Glyph::Coffee | Glyph::EyeOff => {
            // Optics strokes have flat caps. Close open ends with half-stroke
            // discs in the same foreground, including at the mute cut.
            let mut caps = IconPath::new();
            for (index, &(kind, p)) in commands.iter().enumerate() {
                let end = commands.get(index + 1).is_none_or(|cmd| cmd.0 == 0);
                let at = match kind {
                    0 => 0,
                    1..=3 if end => match kind {
                        2 => 4,
                        3 => 2,
                        _ => 0,
                    },
                    _ => continue,
                };
                caps = caps.circle(p[at], p[at + 1], 1.0);
            }
            VectorIcon::new().stroke(build_path(commands)).fill(caps)
        }
        _ => VectorIcon::new().stroke(build_path(commands)),
    }
}

/// Register every [`Glyph`] on a freshly created `ui` context.
///
/// Call it once per context, before anything else registers an icon there.
pub fn install(ui: &mut Ui) -> Result<(), InstallError> {
    let mut ids = [IconId::NONE; Glyph::ALL.len()];
    for glyph in Glyph::ALL {
        ids[glyph as usize] = ui
            .register_icon(&vector_icon(glyph))
            .ok_or(InstallError::Rejected(glyph))?;
    }
    let expected = IDS.get_or_init(|| ids);
    for glyph in Glyph::ALL {
        let (want, got) = (expected[glyph as usize], ids[glyph as usize]);
        if want != got {
            return Err(InstallError::Diverged {
                glyph,
                expected: want.raw().0,
                actual: got.raw().0,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_lists_every_glyph_in_declaration_order() {
        for (index, glyph) in Glyph::ALL.iter().enumerate() {
            assert_eq!(
                *glyph as usize, index,
                "{glyph:?} is out of order in Glyph::ALL"
            );
            assert!(!glyph.commands().is_empty(), "{glyph:?} has no geometry");
        }
    }

    #[test]
    fn glyph_commands_stay_inside_the_icon_box() {
        for glyph in Glyph::ALL {
            for &(kind, params) in glyph.commands() {
                assert!(kind <= 6, "{glyph:?} has unknown command kind {kind}");
                for value in params {
                    assert!(
                        value.is_finite() && (-1.0..=25.0).contains(&value),
                        "{glyph:?} has a coordinate outside the 24x24 box: {value}"
                    );
                }
            }
        }
    }
}
