use optics_ui::{Align, CornerRadii, Frame, Insets, LayoutOpts};
use tessera_design::icons::Glyph;
use tessera_desktop::settings::SettingsAction;
use tessera_desktop::settings::SettingsSnapshot;
use tessera_i18n::Message;
use tessera_primitives::input::KeyboardConfig;
use tessera_primitives::input::MouseStatus;
use tessera_primitives::input::TouchpadScrollMethod;
use tessera_primitives::input::TouchpadStatus;

use crate::kit::{Callout, ControlState, Group, SliderSpec, Tone, metrics, weight};
use crate::module::{
    ApplyPolicy, Kit, ModuleAvailability, ModuleCategory, ModuleEvents, ModuleId, ModuleMetadata,
    PageTint, SettingsModule,
};

pub(crate) const INPUT_MODULE_ID: ModuleId = ModuleId::new("input");

/// Capability-driven input settings: keyboard repeat, mouse speed and
/// scrolling, and the touchpad profile. Unsupported controls remain visible
/// but disabled so hotplugging a more capable device does not change routes.
pub(crate) struct InputModule {
    touchpad: TouchpadStatus,
    mouse: MouseStatus,
    keyboard: KeyboardConfig,
    /// Absolute-device bindings are file-only; Input Settings carries them
    /// through unchanged so applying pointer preferences never erases them.
    mappings: Vec<tessera_primitives::input::InputMapping>,
}

impl InputModule {
    pub(crate) fn new() -> Self {
        Self {
            touchpad: TouchpadStatus::default(),
            mouse: MouseStatus::default(),
            keyboard: KeyboardConfig::default(),
            mappings: Vec::new(),
        }
    }
}

impl Default for InputModule {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsModule for InputModule {
    fn metadata(&self) -> ModuleMetadata {
        ModuleMetadata {
            id: INPUT_MODULE_ID,
            title: Message::Input,
            summary: Message::InputDescription,
            icon: Glyph::MousePointer.id(),
            tint: PageTint::Graphite,
            category: ModuleCategory::Hardware,
            keywords: &[
                "input", "keyboard", "repeat", "mouse", "pointer", "speed", "scroll", "touchpad",
                "tap", "gesture",
            ],
            apply_policy: ApplyPolicy::Instant,
            availability: ModuleAvailability::Available,
        }
    }

    fn render(&mut self, frame: &mut Frame, kit: &Kit, out: &mut ModuleEvents) {
        let i18n = kit.i18n();
        // The whole domain commits as one coherent profile; draft edits in
        // local copies and emit one SetInput action when anything moved.
        let mut touchpad = self.touchpad.config;
        let mut mouse = self.mouse.config;
        // The keyboard profile is integral (repeats/second, milliseconds);
        // sliders edit float drafts that are rounded back on commit.
        let mut keyboard_rate = self.keyboard.repeat_rate as f32;
        let mut keyboard_delay = self.keyboard.repeat_delay_ms as f32;
        let mut keyboard = self.keyboard;
        let mut changed = false;

        let touchpad_devices = self.touchpad.device_count() > 0;
        let mouse_devices = self.mouse.device_count() > 0;
        let can_edit_touchpad =
            |capability: bool| self.touchpad.configurable && touchpad_devices && capability;
        let can_edit_mouse =
            |capability: bool| self.mouse.configurable && mouse_devices && capability;
        let slow_fast = Some((i18n.text(Message::Slow), i18n.text(Message::Fast)));

        if !self.touchpad.configurable && !self.mouse.configurable {
            kit.callout(
                frame,
                &Callout::new(
                    "input-host-managed",
                    Tone::Info,
                    i18n.text(Message::InputHostManaged),
                ),
            );
        } else {
            let mut devices: Vec<String> = Vec::new();
            if touchpad_devices {
                devices.extend(self.touchpad.device_names.iter().cloned());
            }
            if mouse_devices {
                devices.extend(self.mouse.device_names.iter().cloned());
            }
            devices.sort();
            devices.dedup();
            if devices.is_empty() {
                kit.footnote(frame, i18n.text(Message::NoTouchpadDetected));
            } else {
                device_pills(frame, kit, &devices);
            }
        }

        // ---- Keyboard -------------------------------------------------
        kit.group(
            frame,
            "input-keyboard",
            Some(i18n.text(Message::Keyboard)),
            Some(i18n.text(Message::KeyboardRepeatDescription)),
            |group| {
                let rate = keyboard_rate.round() as u32;
                let rate_text = if rate == 0 {
                    i18n.text(Message::RepeatDisabled).to_owned()
                } else {
                    format!("{rate} / {}", i18n.text(Message::RepeatRateUnit))
                };
                changed |= group.slider(
                    &SliderSpec {
                        id: "keyboard-repeat-rate",
                        title: i18n.text(Message::RepeatRate),
                        value_text: &rate_text,
                        range: (0.0, tessera_primitives::input::MAX_REPEAT_RATE as f32),
                        ends: Some((i18n.text(Message::RepeatDisabled), i18n.text(Message::Fast))),
                        state: ControlState::Enabled,
                    },
                    &mut keyboard_rate,
                );
                let delay_text = format!(
                    "{} {}",
                    keyboard_delay.round() as u32,
                    i18n.text(Message::Milliseconds)
                );
                changed |= group.slider(
                    &SliderSpec {
                        id: "keyboard-repeat-delay",
                        title: i18n.text(Message::RepeatDelay),
                        value_text: &delay_text,
                        range: (50.0, tessera_primitives::input::MAX_REPEAT_DELAY_MS as f32),
                        ends: Some((i18n.text(Message::Fast), i18n.text(Message::Slow))),
                        state: ControlState::Enabled,
                    },
                    &mut keyboard_delay,
                );
            },
        );

        // ---- Mouse ----------------------------------------------------
        kit.group(
            frame,
            "input-mouse",
            Some(i18n.text(Message::Mouse)),
            None,
            |group| {
                changed |= pointer_speed(
                    group,
                    "mouse",
                    &mut mouse.pointer_speed,
                    can_edit_mouse(self.mouse.capabilities.pointer_speed),
                    slow_fast,
                );
                changed |= scroll_speed(
                    group,
                    "mouse",
                    &mut mouse.scroll_speed,
                    // The scroll factor applies to wheel motion from any
                    // configurable pointer, independent of the other rows.
                    self.mouse.configurable && mouse_devices,
                    slow_fast,
                );
                changed |= group.switch(
                    "mouse-natural-scroll",
                    i18n.text(Message::NaturalScroll),
                    Some(i18n.text(Message::NaturalScrollDescription)),
                    &mut mouse.natural_scroll,
                    can_edit_mouse(self.mouse.capabilities.natural_scroll),
                );
            },
        );

        // ---- Touchpad -------------------------------------------------
        kit.group(
            frame,
            "input-touchpad",
            Some(i18n.text(Message::Touchpad)),
            None,
            |group| {
                changed |= group.switch(
                    "touchpad-tap-to-click",
                    i18n.text(Message::TapToClick),
                    Some(i18n.text(Message::TapToClickDescription)),
                    &mut touchpad.tap_to_click,
                    can_edit_touchpad(self.touchpad.capabilities.tap_to_click),
                );
                changed |= group.switch(
                    "touchpad-tap-and-drag",
                    i18n.text(Message::TapAndDrag),
                    Some(i18n.text(Message::TapAndDragDescription)),
                    &mut touchpad.tap_and_drag,
                    touchpad.tap_to_click
                        && can_edit_touchpad(self.touchpad.capabilities.tap_and_drag),
                );
                changed |= group.switch(
                    "touchpad-drag-lock",
                    i18n.text(Message::DragLock),
                    Some(i18n.text(Message::DragLockDescription)),
                    &mut touchpad.drag_lock,
                    touchpad.tap_to_click
                        && touchpad.tap_and_drag
                        && can_edit_touchpad(self.touchpad.capabilities.drag_lock),
                );
                changed |= group.switch(
                    "touchpad-disable-while-typing",
                    i18n.text(Message::DisableWhileTyping),
                    Some(i18n.text(Message::DisableWhileTypingDescription)),
                    &mut touchpad.disable_while_typing,
                    can_edit_touchpad(self.touchpad.capabilities.disable_while_typing),
                );
                changed |= pointer_speed(
                    group,
                    "touchpad",
                    &mut touchpad.pointer_speed,
                    can_edit_touchpad(self.touchpad.capabilities.pointer_speed),
                    slow_fast,
                );
                changed |= group.switch(
                    "touchpad-natural-scroll",
                    i18n.text(Message::NaturalScroll),
                    Some(i18n.text(Message::NaturalScrollDescription)),
                    &mut touchpad.natural_scroll,
                    can_edit_touchpad(self.touchpad.capabilities.natural_scroll),
                );
                changed |= scroll_speed(
                    group,
                    "touchpad",
                    &mut touchpad.scroll_speed,
                    // The scroll factor applies to touchpad scroll sequences from
                    // any configurable device with a scroll method.
                    can_edit_touchpad(
                        self.touchpad.capabilities.two_finger_scroll
                            || self.touchpad.capabilities.edge_scroll,
                    ),
                    slow_fast,
                );

                let can_two_finger =
                    can_edit_touchpad(self.touchpad.capabilities.two_finger_scroll);
                let can_edge = can_edit_touchpad(self.touchpad.capabilities.edge_scroll);
                let title = i18n.text(Message::ScrollMethod);
                if can_two_finger && can_edge {
                    let mut selected = match touchpad.scroll_method {
                        TouchpadScrollMethod::TwoFinger => 0,
                        TouchpadScrollMethod::Edge => 1,
                    };
                    if group.segmented(
                        "touchpad-scroll-method",
                        title,
                        None,
                        &mut selected,
                        &[
                            i18n.text(Message::TwoFingerScroll),
                            i18n.text(Message::EdgeScroll),
                        ],
                    ) {
                        touchpad.scroll_method = if selected == 0 {
                            TouchpadScrollMethod::TwoFinger
                        } else {
                            TouchpadScrollMethod::Edge
                        };
                        changed = true;
                    }
                } else {
                    group.value(
                        title,
                        None,
                        i18n.text(if can_two_finger {
                            Message::TwoFingerScroll
                        } else if can_edge {
                            Message::EdgeScroll
                        } else {
                            Message::Unavailable
                        }),
                    );
                }
            },
        );

        if changed {
            touchpad.pointer_speed = touchpad.pointer_speed.clamp(-1.0, 1.0);
            touchpad.scroll_speed = touchpad.scroll_speed.clamp(0.1, 10.0);
            mouse.pointer_speed = mouse.pointer_speed.clamp(-1.0, 1.0);
            mouse.scroll_speed = mouse.scroll_speed.clamp(0.1, 10.0);
            keyboard.repeat_rate = keyboard_rate
                .round()
                .clamp(0.0, tessera_primitives::input::MAX_REPEAT_RATE as f32)
                as u32;
            keyboard.repeat_delay_ms = keyboard_delay
                .round()
                .clamp(1.0, tessera_primitives::input::MAX_REPEAT_DELAY_MS as f32)
                as u32;
            self.touchpad.config = touchpad;
            self.mouse.config = mouse;
            self.keyboard = keyboard;
            out.actions.push(SettingsAction::SetInput {
                config: tessera_primitives::input::InputConfig {
                    touchpad,
                    mouse,
                    keyboard,
                    mappings: self.mappings.clone(),
                },
            });
        }
    }

    fn update_settings(&mut self, snapshot: &SettingsSnapshot) {
        self.touchpad = snapshot.input.touchpad.clone();
        self.mouse = snapshot.input.mouse.clone();
        self.keyboard = snapshot.input.keyboard;
        self.mappings = snapshot.input.mappings.clone();
    }
}

/// The connected pointer devices, as quiet pills under the page header.
fn device_pills(frame: &mut Frame, kit: &Kit, devices: &[String]) {
    let p = *kit.palette();
    frame
        .row()
        .with_opts(&LayoutOpts {
            width: kit.width,
            gap: metrics().space_sm,
            row_gap: metrics().space_sm,
            wrap: true,
            cross: Align::Center,
            padding: Insets::trbl(0.0, 0.0, 0.0, metrics().hang),
            ..Default::default()
        })
        .show(|frame| {
            for device in devices {
                frame
                    .row()
                    .with_opts(&LayoutOpts {
                        height: kit.scaled(24.0),
                        padding: Insets::xy(10.0, 0.0),
                        gap: 6.0,
                        cross: Align::Center,
                        bg: p.card,
                        border: p.card_border,
                        border_width: kit.design.strokes.hairline,
                        corner_radii: CornerRadii::uniform(kit.scaled(24.0) * 0.5),
                        ..Default::default()
                    })
                    .show(|frame| {
                        kit.dot(frame, p.success);
                        kit.label(
                            frame,
                            device,
                            kit.caption_size(),
                            weight::MEDIUM,
                            p.text_secondary,
                        );
                    });
            }
        });
}

/// Pointer speed, shared by the mouse and touchpad groups.
fn pointer_speed(
    group: &mut Group<'_, '_, '_>,
    device: &str,
    speed: &mut f32,
    available: bool,
    ends: Option<(&str, &str)>,
) -> bool {
    let i18n = group.kit().i18n();
    let reading = format!("{:+.0}%", *speed * 100.0);
    group.slider(
        &SliderSpec {
            id: &format!("{device}-pointer-speed"),
            title: i18n.text(Message::PointerSpeed),
            value_text: &reading,
            range: (-1.0, 1.0),
            ends,
            state: ControlState::available_if(available),
        },
        speed,
    )
}

/// Scroll speed, shared by the mouse and touchpad groups.
fn scroll_speed(
    group: &mut Group<'_, '_, '_>,
    device: &str,
    speed: &mut f32,
    available: bool,
    ends: Option<(&str, &str)>,
) -> bool {
    let i18n = group.kit().i18n();
    let reading = format!("×{:.1}", *speed);
    group.slider(
        &SliderSpec {
            id: &format!("{device}-scroll-speed"),
            title: i18n.text(Message::ScrollSpeed),
            value_text: &reading,
            range: (0.1, 10.0),
            ends,
            state: ControlState::available_if(available),
        },
        speed,
    )
}
