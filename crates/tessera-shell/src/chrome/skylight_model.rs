//! What the Skylight HUD reads and how it draws it (ADR-0312).
//!
//! The HUD has one body at its Hot Zone mount that appears in two forms: a
//! **moment**, a single reading raised by a change (the old system OSD, a
//! workspace switch), and the **card**, a summary opened on demand. This
//! module holds the model both forms read, the geometry that places them
//! against the mount, and the marks they draw. Privacy state is not here: it
//! belongs to the always-on [`super::PrivacyIndicator`] (ADR-0313), which sits
//! beside the HUD's largest form.

use optics_ui::{Align, Color, CornerRadii, Frame, LabelOpts, LayoutOpts, Rect};
use tessera_design::icons::Glyph;
use tessera_design::{Design, SettingsColors, materials};
use tessera_desktop::dock::DockPosition;
use tessera_desktop::hot_zone::{Corner, HotZoneBinding, HotZonePlace, edge_center_for_offset};
use tessera_desktop::system::{
    BatteryTime, BluetoothKind, NetworkState, SystemStatus, WifiLinkState,
};
use tessera_desktop::workspace::{OutputSnapshot, WorkspaceSnapshot};
use tessera_i18n::{Localizer, Message};

use crate::component::{OsdKind, OsdParams};

/// Distance from the mounted edge to the body, and the least distance kept
/// from every other edge (logical px). Clears the 6 px Hot Zone tab.
pub(super) const EDGE_INSET: f32 = 10.0;

const CARD_W: f32 = 296.0;
pub(super) const CARD_PAD: f32 = 14.0;
pub(super) const CARD_TIME_H: f32 = 30.0;
pub(super) const CARD_LINE_H: f32 = 16.0;
pub(super) const CARD_DOTS_H: f32 = 18.0;
pub(super) const CARD_ICON: f32 = 15.0;
pub(super) const CARD_ICON_GAP: f32 = 10.0;

const MOMENT_W: f32 = 260.0;
pub(super) const MOMENT_PAD: f32 = 12.0;
pub(super) const MOMENT_GLYPH: f32 = 18.0;
pub(super) const MOMENT_TITLE_H: f32 = 20.0;
pub(super) const MOMENT_DETAIL_H: f32 = 16.0;
pub(super) const MOMENT_BAR_H: f32 = 6.0;
pub(super) const MOMENT_BAR_GAP: f32 = 8.0;

const GAUGE_NUB: f32 = 2.0;
pub(super) const GAUGE_W: f32 = 24.0;
pub(super) const GAUGE_SPAN: f32 = GAUGE_W + GAUGE_NUB;
pub(super) const GAUGE_H: f32 = 12.0;

pub(super) const DOT: f32 = 6.0;
pub(super) const DOT_GAP: f32 = 6.0;
/// More workspaces than this read as `3/9` instead of dots.
pub(super) const MAX_DOTS: usize = 9;

/// A held battery at or above this level reads as charged, not plugged in.
const CHARGED_BATTERY: u8 = 95;

/// The semantic color of one reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tone {
    Normal,
    /// Present but not working: a radio that is off or without a link.
    Dim,
    Success,
    Warning,
    Critical,
}

impl Tone {
    pub(super) fn color(self, design: &Design) -> Color {
        let status = SettingsColors::for_design(design, design.contrast);
        match self {
            Tone::Normal => design.colors.menu_text,
            Tone::Dim => design.colors.menu_text.with_alpha(110),
            Tone::Success => status.success,
            Tone::Warning => status.warning,
            Tone::Critical => status.critical,
        }
    }
}

/// One status mark: an icon in the card's row or a moment's leading glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Mark(pub(super) Glyph, pub(super) Tone);

/// The battery as the card reads it.
///
/// Whether a level is *low* is the `[battery] warn_at` policy, which the
/// compositor owns and reports as a moment (or the barrier); the card never
/// keeps a second threshold of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BatteryReading {
    pub(super) percent: u8,
    pub(super) charging: bool,
    pub(super) tone: Tone,
    /// What the level means: time left, time to full, charged, plugged in.
    pub(super) caption: String,
}

/// Everything the card draws, derived from the host snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Readings {
    /// Current workspace (1-based) and workspace count.
    pub(super) workspace: (usize, usize),
    /// The card's status icons, most urgent first.
    pub(super) icons: Vec<Mark>,
    pub(super) battery: Option<BatteryReading>,
}

impl Default for Readings {
    fn default() -> Self {
        Readings {
            workspace: (1, 1),
            icons: Vec::new(),
            battery: None,
        }
    }
}

/// The output the HUD is drawn on, in the workspace model.
///
/// Chrome lives on the first output the server reports (ADR-0297); the
/// workspace model keeps its own output order, so the two are matched by
/// connector. Before the first status names the outputs, the model's first
/// output stands in.
pub(super) fn chrome_output<'a>(
    status: &SystemStatus,
    workspaces: &'a WorkspaceSnapshot,
) -> Option<&'a OutputSnapshot> {
    match status.display.outputs.first() {
        Some(chrome) => workspaces
            .outputs
            .iter()
            .find(|output| output.connector == chrome.connector),
        None => workspaces.outputs.first(),
    }
}

impl Readings {
    pub(super) fn derive(
        status: &SystemStatus,
        workspaces: &WorkspaceSnapshot,
        i18n: &Localizer,
    ) -> Self {
        let workspace = chrome_output(status, workspaces).map_or((1, 1), |output| {
            let total = output.workspaces.len().max(1);
            let current = output
                .current
                .and_then(|id| output.workspaces.iter().position(|ws| ws.id == id))
                .map_or(1, |i| i + 1);
            (current, total)
        });

        let battery = status.battery.map(|battery| {
            let plugged = battery.charging || !status.power.on_battery;
            let caption = match (battery.charging, plugged, battery.time) {
                (_, _, BatteryTime::Estimating) => i18n.text(Message::BatteryEstimating).to_owned(),
                (true, _, BatteryTime::Minutes(minutes)) => i18n.battery_time_to_full(minutes),
                (true, _, BatteryTime::Unknown) => i18n.text(Message::Charging).to_owned(),
                (false, true, _) if battery.percent >= CHARGED_BATTERY => {
                    i18n.text(Message::BatteryCharged).to_owned()
                }
                (false, true, _) => i18n.text(Message::BatteryPluggedIn).to_owned(),
                (false, false, BatteryTime::Minutes(minutes)) => i18n.battery_time_left(minutes),
                (false, false, BatteryTime::Unknown) => i18n.text(Message::Battery).to_owned(),
            };
            BatteryReading {
                percent: battery.percent,
                charging: battery.charging,
                tone: if battery.charging {
                    Tone::Success
                } else {
                    Tone::Normal
                },
                caption,
            }
        });

        let mut icons = Vec::new();
        // Wired is the normal state of a desktop and says nothing.
        if status.network != NetworkState::Wired
            && let Some(enabled) = status.wifi_enabled
        {
            let tone = if enabled && status.wifi_state == WifiLinkState::Connected {
                Tone::Normal
            } else {
                Tone::Dim
            };
            icons.push(Mark(Glyph::Wifi, tone));
        }
        // Bluetooth earns a place only while it carries something.
        if status.bluetooth_enabled == Some(true) {
            let mut connected = status
                .bluetooth_devices
                .iter()
                .filter(|device| device.connected)
                .peekable();
            if connected.peek().is_some() {
                let glyph = if connected.any(|d| d.kind == BluetoothKind::Audio) {
                    Glyph::Headphones
                } else {
                    Glyph::Bluetooth
                };
                icons.push(Mark(glyph, Tone::Normal));
            }
        }
        if status.volume.is_some() && status.muted {
            icons.push(Mark(Glyph::VolumeX, Tone::Normal));
        }
        if status.do_not_disturb {
            icons.push(Mark(Glyph::Moon, Tone::Normal));
        }

        Readings {
            workspace,
            icons,
            battery,
        }
    }
}

/// What one moment says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MomentBody {
    /// A reading from the host or the compositor (the former system OSD).
    Reading(OsdParams),
    /// The workspace the user just switched to: drawn from the live
    /// snapshot, so a burst of switches shows where they landed.
    Workspace,
}

impl MomentBody {
    /// The leading mark of a moment. A radio's glyph follows its live state,
    /// which the reading's headline names but does not carry.
    pub(super) fn mark(&self, status: &SystemStatus) -> Mark {
        match self {
            MomentBody::Reading(params) => {
                let tone = if params.critical {
                    Tone::Critical
                } else {
                    Tone::Normal
                };
                let glyph = match params.kind {
                    OsdKind::Battery => {
                        return Mark(
                            Glyph::AlertTriangle,
                            if params.critical {
                                Tone::Critical
                            } else {
                                Tone::Warning
                            },
                        );
                    }
                    OsdKind::Wireless if status.wifi_enabled == Some(false) => {
                        return Mark(Glyph::Wifi, Tone::Dim);
                    }
                    OsdKind::Wireless => Glyph::Wifi,
                    OsdKind::Bluetooth => Glyph::bluetooth(status.bluetooth_enabled != Some(false)),
                    OsdKind::Output => Glyph::Speaker,
                    OsdKind::Volume if params.level == Some(0) => Glyph::VolumeX,
                    OsdKind::Volume => Glyph::Volume2,
                    OsdKind::Brightness => Glyph::Sun,
                };
                Mark(glyph, tone)
            }
            MomentBody::Workspace => Mark(Glyph::Grid, Tone::Normal),
        }
    }

    /// The headline.
    pub(super) fn title(&self, readings: &Readings, i18n: &Localizer) -> String {
        match self {
            MomentBody::Reading(params) => params.title.clone(),
            MomentBody::Workspace => {
                i18n.skylight_workspace_position(readings.workspace.0, readings.workspace.1)
            }
        }
    }

    pub(super) fn detail(&self) -> Option<&str> {
        match self {
            MomentBody::Reading(params) => params.detail.as_deref(),
            MomentBody::Workspace => None,
        }
    }

    /// A level drawn as a bar, `0..=100`.
    pub(super) fn level(&self) -> Option<u8> {
        match self {
            MomentBody::Reading(params) if params.kind.is_level() => params.level,
            _ => None,
        }
    }
}

/// Where the HUD sits: the mounted perimeter place and its coordinate along
/// that edge. With no mount it sits top centre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Anchor {
    place: HotZonePlace,
    along: f32,
}

impl Anchor {
    pub(super) fn place_kind(self) -> HotZonePlace {
        self.place
    }

    pub(super) fn resolve(mount: Option<HotZoneBinding>, display: (f32, f32)) -> Self {
        let Some(binding) = mount else {
            return Anchor {
                place: HotZonePlace::edge_center(DockPosition::Top),
                along: display.0 * 0.5,
            };
        };
        let along = match binding.place {
            HotZonePlace::Edge { edge, at } => {
                let length = match edge {
                    DockPosition::Left | DockPosition::Right => display.1,
                    DockPosition::Top | DockPosition::Bottom => display.0,
                };
                edge_center_for_offset(length, at).unwrap_or(length * 0.5)
            }
            HotZonePlace::Corner { .. } => 0.0,
        };
        Anchor {
            place: binding.place,
            along,
        }
    }

    /// A `size` box placed against this anchor, inside the output.
    pub(super) fn place(self, size: (f32, f32), display: (f32, f32)) -> Rect {
        let (w, h) = size;
        let (dw, dh) = display;
        let (x, y) = match self.place {
            HotZonePlace::Edge {
                edge: DockPosition::Top,
                ..
            } => (self.along - w * 0.5, EDGE_INSET),
            HotZonePlace::Edge {
                edge: DockPosition::Bottom,
                ..
            } => (self.along - w * 0.5, dh - EDGE_INSET - h),
            HotZonePlace::Edge {
                edge: DockPosition::Left,
                ..
            } => (EDGE_INSET, self.along - h * 0.5),
            HotZonePlace::Edge {
                edge: DockPosition::Right,
                ..
            } => (dw - EDGE_INSET - w, self.along - h * 0.5),
            HotZonePlace::Corner {
                corner: Corner::TopLeft,
            } => (EDGE_INSET, EDGE_INSET),
            HotZonePlace::Corner {
                corner: Corner::TopRight,
            } => (dw - EDGE_INSET - w, EDGE_INSET),
            HotZonePlace::Corner {
                corner: Corner::BottomLeft,
            } => (EDGE_INSET, dh - EDGE_INSET - h),
            HotZonePlace::Corner {
                corner: Corner::BottomRight,
            } => (dw - EDGE_INSET - w, dh - EDGE_INSET - h),
        };
        let clamp = |v: f32, size: f32, extent: f32| {
            v.clamp(
                EDGE_INSET.min(extent - size),
                (extent - size - EDGE_INSET).max(0.0),
            )
        };
        Rect {
            x: clamp(x, w, dw),
            y: clamp(y, h, dh),
            w,
            h,
        }
    }

    /// The zero-size point the body grows out of and folds back into: the
    /// middle of where a `size` box would sit, pulled to the mounted edge.
    pub(super) fn origin(self, size: (f32, f32), display: (f32, f32)) -> Rect {
        let rect = self.place(size, display);
        let (x, y) = match self.place {
            HotZonePlace::Edge {
                edge: DockPosition::Top,
                ..
            }
            | HotZonePlace::Corner {
                corner: Corner::TopLeft | Corner::TopRight,
            } => (rect.x + rect.w * 0.5, rect.y),
            HotZonePlace::Edge {
                edge: DockPosition::Bottom,
                ..
            }
            | HotZonePlace::Corner {
                corner: Corner::BottomLeft | Corner::BottomRight,
            } => (rect.x + rect.w * 0.5, rect.y + rect.h),
            HotZonePlace::Edge {
                edge: DockPosition::Left,
                ..
            } => (rect.x, rect.y + rect.h * 0.5),
            HotZonePlace::Edge {
                edge: DockPosition::Right,
                ..
            } => (rect.x + rect.w, rect.y + rect.h * 0.5),
        };
        Rect {
            x,
            y,
            w: 0.0,
            h: 0.0,
        }
    }
}

/// The box of the HUD's largest form at `mount`: the card with its workspace
/// row and a reading with a detail line and a bar inside it. Whatever sits
/// beside the HUD clears this box.
pub(super) fn largest_rect(mount: Option<HotZoneBinding>, display: (f32, f32)) -> Rect {
    let card = CARD_PAD * 2.0 + CARD_TIME_H + 2.0 + CARD_LINE_H + CARD_DOTS_H;
    let reading =
        MOMENT_PAD * 2.0 + MOMENT_TITLE_H + MOMENT_DETAIL_H + MOMENT_BAR_GAP + MOMENT_BAR_H;
    Anchor::resolve(mount, display).place((CARD_W, card + reading - CARD_PAD), display)
}

pub(super) fn card_size(readings: &Readings) -> (f32, f32) {
    let dots = if readings.workspace.1 > 1 {
        CARD_DOTS_H
    } else {
        0.0
    };
    (
        CARD_W,
        CARD_PAD * 2.0 + CARD_TIME_H + 2.0 + CARD_LINE_H + dots,
    )
}

pub(super) fn moment_size(moment: &MomentBody, readings: &Readings) -> (f32, f32) {
    let detail = if moment.detail().is_some() {
        MOMENT_DETAIL_H
    } else {
        0.0
    };
    let bar = if moment.level().is_some()
        || (matches!(moment, MomentBody::Workspace) && readings.workspace.1 > 1)
    {
        MOMENT_BAR_GAP + MOMENT_BAR_H
    } else {
        0.0
    };
    (MOMENT_W, MOMENT_PAD * 2.0 + MOMENT_TITLE_H + detail + bar)
}

pub(super) fn text_at(
    frame: &mut Frame,
    id: &str,
    rect: Rect,
    text: &str,
    size: f32,
    weight: f32,
    color: Color,
    align: Align,
) {
    frame.place(
        id,
        &materials::chrome_place(rect, materials::transparent()),
        |frame| {
            let original = frame.theme();
            frame.set_theme(original.with_fg(color));
            frame
                .row()
                .with_opts(&LayoutOpts {
                    width: rect.w,
                    height: rect.h,
                    padding: optics_ui::Insets::ZERO,
                    align,
                    cross: Align::Center,
                    ..Default::default()
                })
                .show(|frame| {
                    frame.label_with(
                        text,
                        &LabelOpts {
                            size,
                            weight,
                            max_width: rect.w,
                            overflow: optics_ui::TextOverflow::Ellipsis,
                            ..Default::default()
                        },
                    );
                });
            frame.set_theme(original);
        },
    );
}

pub(super) fn fill_at(frame: &mut Frame, id: &str, rect: Rect, color: Color, radius: f32) {
    frame.place(
        id,
        &materials::chrome_place(
            rect,
            LayoutOpts {
                bg: color,
                corner_radii: CornerRadii::uniform(radius),
                padding: optics_ui::Insets::ZERO,
                ..materials::surface_layout()
            },
        ),
        |_| {},
    );
}

pub(super) fn mark_at(frame: &mut Frame, id: &str, cell: Rect, mark: Mark, design: &Design) {
    let Mark(glyph, tone) = mark;
    frame.place(
        id,
        &materials::chrome_place(cell, materials::transparent()),
        |frame| {
            let original = frame.theme();
            frame.set_theme(original.with_fg(tone.color(design)));
            frame.centered(cell.w, cell.h, |frame| frame.icon(glyph.id(), cell.w));
            frame.set_theme(original);
        },
    );
}

/// One dot per workspace in `row`, the current one filled. Past
/// [`MAX_DOTS`] the caller shows a count instead.
pub(super) fn dots_at(
    frame: &mut Frame,
    id: &str,
    row: Rect,
    (current, total): (usize, usize),
    design: &Design,
) {
    let width = total as f32 * DOT + (total.saturating_sub(1)) as f32 * DOT_GAP;
    let mut x = row.x + (row.w - width) * 0.5;
    let y = row.y + (row.h - DOT) * 0.5;
    for index in 1..=total {
        let color = if index == current {
            design.colors.menu_text
        } else {
            design.colors.menu_text.with_alpha(70)
        };
        let dot = Rect {
            x,
            y,
            w: DOT,
            h: DOT,
        };
        fill_at(frame, &format!("{id}-{index}"), dot, color, DOT * 0.5);
        x += DOT + DOT_GAP;
    }
}

/// A battery drawn as what it is: an outline whose fill is the level, green
/// with a bolt beside it while charging. `rect` is the outline; the terminal
/// nub sits just past it.
pub(super) fn gauge_at(frame: &mut Frame, rect: Rect, battery: &BatteryReading, design: &Design) {
    let ink = design.colors.menu_text;
    frame.place(
        "tessera-skylight-gauge",
        &materials::chrome_place(
            rect,
            LayoutOpts {
                bg: Color::TRANSPARENT,
                border: ink.with_alpha(150),
                border_width: 1.25,
                corner_radii: CornerRadii::uniform(3.5),
                padding: optics_ui::Insets::ZERO,
                ..materials::surface_layout()
            },
        ),
        |_| {},
    );
    let level = f32::from(battery.percent.min(100)) / 100.0;
    let fill = match battery.tone {
        Tone::Normal | Tone::Dim => ink,
        tone => tone.color(design),
    };
    if level > 0.0 {
        fill_at(
            frame,
            "tessera-skylight-gauge-level",
            Rect {
                x: rect.x + 2.0,
                y: rect.y + 2.0,
                w: ((rect.w - 4.0) * level).max(1.5),
                h: rect.h - 4.0,
            },
            fill,
            1.5,
        );
    }
    fill_at(
        frame,
        "tessera-skylight-gauge-nub",
        Rect {
            x: rect.x + rect.w + 1.0,
            y: rect.y + rect.h * 0.5 - 2.5,
            w: GAUGE_NUB,
            h: 5.0,
        },
        ink.with_alpha(150),
        1.0,
    );
    if battery.charging {
        let bolt = 12.0;
        mark_at(
            frame,
            "tessera-skylight-gauge-bolt",
            Rect {
                x: rect.x - bolt - 3.0,
                y: rect.y + (rect.h - bolt) * 0.5,
                w: bolt,
                h: bolt,
            },
            Mark(Glyph::Zap, Tone::Success),
            design,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_desktop::hot_zone::{EdgeOffset, HotZoneTarget};
    use tessera_desktop::system::{BatteryStatus, BluetoothDevice, PowerState};

    const DISPLAY: (f32, f32) = (1920.0, 1080.0);

    fn no_workspaces() -> WorkspaceSnapshot {
        WorkspaceSnapshot {
            outputs: Vec::new(),
        }
    }

    fn mount(place: HotZonePlace) -> Option<HotZoneBinding> {
        Some(HotZoneBinding::new(place, HotZoneTarget::Skylight))
    }

    #[test]
    fn the_body_follows_the_mount_and_stays_inside_the_output() {
        let readings = Readings::default();
        let moment = MomentBody::Workspace;
        for place in [
            HotZonePlace::edge(DockPosition::Top, EdgeOffset::CENTER),
            HotZonePlace::edge(DockPosition::Bottom, EdgeOffset::START),
            HotZonePlace::edge(DockPosition::Left, EdgeOffset::CENTER),
            HotZonePlace::edge(DockPosition::Right, EdgeOffset::END),
            HotZonePlace::corner(Corner::TopLeft),
            HotZonePlace::corner(Corner::BottomRight),
        ] {
            let anchor = Anchor::resolve(mount(place), DISPLAY);
            let card = anchor.place(card_size(&readings), DISPLAY);
            let moment = anchor.place(moment_size(&moment, &readings), DISPLAY);
            for rect in [card, moment] {
                assert!(rect.x >= 0.0 && rect.y >= 0.0, "{place:?} {rect:?}");
                assert!(rect.x + rect.w <= DISPLAY.0, "{place:?} {rect:?}");
                assert!(rect.y + rect.h <= DISPLAY.1, "{place:?} {rect:?}");
            }
            match place {
                HotZonePlace::Edge {
                    edge: DockPosition::Top,
                    ..
                } => {
                    assert_eq!(card.y, EDGE_INSET);
                    assert_eq!(moment.y, EDGE_INSET);
                    assert!((card.x + card.w * 0.5 - DISPLAY.0 * 0.5).abs() < 0.5);
                }
                HotZonePlace::Edge {
                    edge: DockPosition::Bottom,
                    ..
                } => {
                    assert_eq!(moment.y + moment.h, DISPLAY.1 - EDGE_INSET);
                    assert!(moment.x < DISPLAY.0 * 0.5, "start sits left of centre");
                }
                HotZonePlace::Edge {
                    edge: DockPosition::Left,
                    ..
                } => assert_eq!(card.x, EDGE_INSET),
                HotZonePlace::Edge {
                    edge: DockPosition::Right,
                    ..
                } => {
                    assert_eq!(card.x + card.w, DISPLAY.0 - EDGE_INSET);
                    assert!(card.y > DISPLAY.1 * 0.5, "end sits below centre");
                }
                HotZonePlace::Corner {
                    corner: Corner::TopLeft,
                } => {
                    assert_eq!((moment.x, moment.y), (EDGE_INSET, EDGE_INSET));
                }
                HotZonePlace::Corner {
                    corner: Corner::BottomRight,
                } => {
                    assert_eq!(card.x + card.w, DISPLAY.0 - EDGE_INSET);
                    assert_eq!(card.y + card.h, DISPLAY.1 - EDGE_INSET);
                }
                _ => {}
            }
            // The body grows from the mounted edge.
            let origin = anchor.origin(card_size(&readings), DISPLAY);
            assert_eq!((origin.w, origin.h), (0.0, 0.0));
            assert!(contains_point(card, origin.x, origin.y), "{place:?}");
        }
    }

    fn contains_point(rect: Rect, x: f32, y: f32) -> bool {
        x >= rect.x && x <= rect.x + rect.w && y >= rect.y && y <= rect.y + rect.h
    }

    fn status_with_battery(
        percent: u8,
        charging: bool,
        on_battery: bool,
        minutes: Option<u16>,
    ) -> SystemStatus {
        SystemStatus {
            battery: Some(BatteryStatus {
                percent,
                charging,
                time: minutes.map_or(BatteryTime::Unknown, BatteryTime::Minutes),
            }),
            power: PowerState {
                on_battery,
                ..PowerState::default()
            },
            ..SystemStatus::default()
        }
    }

    #[test]
    fn the_battery_reads_as_time_and_keeps_no_low_policy_of_its_own() {
        let en = Localizer::new("en-US");
        let ws = no_workspaces();
        let read = |status: SystemStatus| Readings::derive(&status, &ws, &en);

        let draining = read(status_with_battery(64, false, true, Some(160)));
        let battery = draining.battery.unwrap();
        assert_eq!(battery.caption, en.battery_time_left(160));
        assert_eq!(battery.tone, Tone::Normal);

        // Low is `[battery] warn_at`'s call, reported as a moment.
        let low = read(status_with_battery(6, false, true, None));
        assert_eq!(low.battery.unwrap().tone, Tone::Normal);

        let charging = read(status_with_battery(18, true, false, Some(50)));
        let battery = charging.battery.unwrap();
        assert_eq!(battery.tone, Tone::Success);
        assert_eq!(battery.caption, en.battery_time_to_full(50));

        let held = read(status_with_battery(100, false, false, None));
        assert_eq!(
            held.battery.unwrap().caption,
            en.text(Message::BatteryCharged)
        );
        let limited = read(status_with_battery(80, false, false, None));
        assert_eq!(
            limited.battery.unwrap().caption,
            en.text(Message::BatteryPluggedIn)
        );
    }

    #[test]
    fn only_exceptions_reach_the_card_icons() {
        let en = Localizer::new("en-US");
        let ws = no_workspaces();
        let mut status = SystemStatus {
            wifi_enabled: Some(true),
            wifi_state: WifiLinkState::Connected,
            bluetooth_enabled: Some(true),
            volume: Some(40),
            ..SystemStatus::default()
        };
        let quiet = Readings::derive(&status, &ws, &en);
        assert_eq!(quiet.icons, vec![Mark(Glyph::Wifi, Tone::Normal)]);

        status.wifi_state = WifiLinkState::Disconnected;
        status.muted = true;
        status.do_not_disturb = true;
        // Privacy state belongs to the indicator, never the card.
        status.microphone_active = true;
        status.capture_streams = 1;
        status.bluetooth_devices = vec![BluetoothDevice {
            connected: true,
            kind: BluetoothKind::Audio,
            ..BluetoothDevice::default()
        }];
        let busy = Readings::derive(&status, &ws, &en);
        assert_eq!(
            busy.icons,
            vec![
                Mark(Glyph::Wifi, Tone::Dim),
                Mark(Glyph::Headphones, Tone::Normal),
                Mark(Glyph::VolumeX, Tone::Normal),
                Mark(Glyph::Moon, Tone::Normal),
            ]
        );
    }

    #[test]
    fn a_reading_moment_keeps_the_osd_vocabulary() {
        let volume = MomentBody::Reading(OsdParams {
            kind: OsdKind::Volume,
            title: "Volume 40%".into(),
            detail: None,
            level: Some(40),
            critical: false,
        });
        assert_eq!(volume.level(), Some(40));
        let status = SystemStatus::default();
        assert_eq!(volume.mark(&status), Mark(Glyph::Volume2, Tone::Normal));

        let wifi = MomentBody::Reading(OsdParams {
            kind: OsdKind::Wireless,
            title: "Wi-Fi connected".into(),
            detail: Some("Home".into()),
            level: Some(70),
            critical: false,
        });
        assert_eq!(wifi.level(), None, "only level kinds draw a bar");
        assert_eq!(wifi.detail(), Some("Home"));

        let battery = MomentBody::Reading(OsdParams {
            kind: OsdKind::Battery,
            title: "Battery low".into(),
            detail: None,
            level: Some(18),
            critical: true,
        });
        assert_eq!(
            battery.mark(&status),
            Mark(Glyph::AlertTriangle, Tone::Critical)
        );

        // A radio's glyph follows its live state.
        let off = SystemStatus {
            wifi_enabled: Some(false),
            bluetooth_enabled: Some(false),
            ..SystemStatus::default()
        };
        let radio = |kind| {
            MomentBody::Reading(OsdParams {
                kind,
                title: String::new(),
                detail: None,
                level: None,
                critical: false,
            })
        };
        assert_eq!(
            radio(OsdKind::Wireless).mark(&off),
            Mark(Glyph::Wifi, Tone::Dim)
        );
        assert_eq!(
            radio(OsdKind::Bluetooth).mark(&off),
            Mark(Glyph::BluetoothOff, Tone::Normal)
        );

        let readings = Readings::default();
        let tall = moment_size(&wifi, &readings).1;
        let short = moment_size(&MomentBody::Workspace, &readings).1;
        assert!(tall > short, "a detail line makes the moment taller");
    }

    #[test]
    fn the_workspace_is_read_from_the_output_the_hud_is_on() {
        use tessera_desktop::output::OutputInfo;
        use tessera_desktop::workspace::{OutputId, WorkspaceEntry, WorkspaceId};
        let output = |id: u64, connector: &str, current: u64, count: u64| OutputSnapshot {
            id: OutputId(id),
            connector: connector.into(),
            current: Some(WorkspaceId(current)),
            workspaces: (0..count)
                .map(|i| WorkspaceEntry {
                    id: WorkspaceId(id * 10 + i),
                    label: None,
                    tiled: false,
                    toplevels: Vec::new(),
                })
                .collect(),
        };
        // The model lists the external monitor first; chrome lives on eDP-1.
        let workspaces = WorkspaceSnapshot {
            outputs: vec![output(2, "DP-2", 21, 3), output(1, "eDP-1", 11, 2)],
        };
        let mut status = SystemStatus::default();
        status.display.outputs = vec![OutputInfo {
            connector: "eDP-1".into(),
            geometry: tessera_desktop::output::OutputGeometry {
                mode: tessera_desktop::output::OutputMode {
                    width: 1920,
                    height: 1080,
                    refresh_mhz: 60_000,
                },
                scale: tessera_desktop::output::Scale(1.0),
                transform: tessera_primitives::Transform::Normal,
                logical_origin: tessera_primitives::Point { x: 0, y: 0 },
                logical_size_override: None,
            },
            kind: tessera_desktop::output::OutputKind::Internal,
            available_modes: Vec::new(),
            color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: Default::default(),
            scanout_device: Default::default(),
        }];
        let en = Localizer::new("en-US");
        assert_eq!(
            Readings::derive(&status, &workspaces, &en).workspace,
            (2, 2)
        );
        status.display.outputs.clear();
        assert_eq!(
            Readings::derive(&status, &workspaces, &en).workspace,
            (2, 3),
            "before the outputs are known, the model's first stands in"
        );
    }

    #[test]
    fn captions_are_localized_in_every_catalog_language() {
        let zh = Localizer::new("zh-CN");
        let ws = no_workspaces();
        let readings = Readings::derive(&status_with_battery(40, false, true, Some(95)), &ws, &zh);
        let caption = readings.battery.unwrap().caption;
        assert_eq!(caption, zh.battery_time_left(95));
        assert!(
            !caption.contains("left") && !caption.contains(" h "),
            "{caption}"
        );
        assert_eq!(
            MomentBody::Workspace.title(&Readings::default(), &zh),
            zh.skylight_workspace_position(1, 1)
        );
    }
}
