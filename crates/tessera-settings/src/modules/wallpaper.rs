use optics_ui::{Align, Frame, LayoutOpts, TextBuf};
use tessera_design::icons::Glyph;
use tessera_desktop::settings::{
    SettingsAction, SettingsSnapshot, WallpaperLayer, WallpaperMode, WallpaperSettings,
};
use tessera_i18n::Message;

use crate::kit::{
    self, ControlState, Panel, SliderSpec, Tone, WallpaperPickTarget, WallpaperPreviewStatus,
    metrics,
};
use crate::module::{
    ApplyPolicy, DraftState, Kit, ModuleCategory, ModuleEvents, ModuleId, ModuleMetadata, PageTint,
    SettingsModule,
};

pub(crate) const WALLPAPER_MODULE_ID: ModuleId = ModuleId::new("wallpaper");

const MAX_PARALLAX_LAYERS: usize = 8;
const MIN_PARALLAX_LAYERS: usize = 2;

struct LayerDraft {
    path: TextBuf,
    depth: f32,
}

impl LayerDraft {
    fn new(path: &str, depth: f32) -> Self {
        Self {
            path: TextBuf::new(1024, path),
            depth,
        }
    }
}

/// Dedicated Wallpaper page with live WYSIWYG preview (image, video, 3D, and
/// interactive pointer-parallax), file chooser integration, and power policy.
pub(crate) struct WallpaperModule {
    authoritative: WallpaperSettings,
    mode: WallpaperMode,
    source: TextBuf,
    background: TextBuf,
    max_shift: f32,
    transition_ms: u32,
    layers: Vec<LayerDraft>,
    pause_on_battery: bool,
    touched: bool,
}

impl WallpaperModule {
    pub(crate) fn new() -> Self {
        let authoritative = WallpaperSettings::default();
        let mut module = Self {
            mode: authoritative.mode,
            source: TextBuf::new(1024, ""),
            background: TextBuf::new(1024, ""),
            max_shift: authoritative.max_shift,
            transition_ms: authoritative.transition_ms,
            layers: Vec::new(),
            pause_on_battery: authoritative.pause_on_battery,
            authoritative,
            touched: false,
        };
        module.reset_editor();
        module
    }

    fn reset_editor(&mut self) {
        self.mode = self.authoritative.mode;
        self.source
            .set(self.authoritative.source.as_deref().unwrap_or(""));
        self.background
            .set(self.authoritative.background.as_deref().unwrap_or(""));
        self.max_shift = self.authoritative.max_shift;
        self.transition_ms = self.authoritative.transition_ms;
        self.pause_on_battery = self.authoritative.pause_on_battery;
        self.layers = self
            .authoritative
            .layers
            .iter()
            .map(|l| LayerDraft::new(&l.path, l.depth))
            .collect();
        self.ensure_min_layers_for_parallax();
        self.touched = false;
    }

    fn ensure_min_layers_for_parallax(&mut self) {
        if self.mode == WallpaperMode::Parallax && self.layers.len() < MIN_PARALLAX_LAYERS {
            while self.layers.len() < MIN_PARALLAX_LAYERS {
                let depth = if self.layers.is_empty() { 0.0 } else { 1.0 };
                self.layers.push(LayerDraft::new("", depth));
            }
        }
    }

    fn candidate(&self) -> WallpaperSettings {
        WallpaperSettings {
            mode: self.mode,
            source: match self.source.as_str().trim() {
                "" => None,
                s => Some(s.to_owned()),
            },
            background: match self.background.as_str().trim() {
                "" => None,
                s => Some(s.to_owned()),
            },
            max_shift: self.max_shift,
            transition_ms: self.transition_ms,
            layers: self
                .layers
                .iter()
                .map(|l| WallpaperLayer {
                    path: l.path.as_str().trim().to_owned(),
                    depth: l.depth,
                })
                .collect(),
            pause_on_battery: self.pause_on_battery,
        }
        .normalized()
    }

    fn edited(&self) -> bool {
        self.touched && self.candidate() != self.authoritative.normalized()
    }
}

impl Default for WallpaperModule {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsModule for WallpaperModule {
    fn metadata(&self) -> ModuleMetadata {
        ModuleMetadata {
            id: WALLPAPER_MODULE_ID,
            title: Message::Wallpaper,
            summary: Message::WallpaperDescription,
            icon: Glyph::Image.id(),
            tint: PageTint::Indigo,
            category: ModuleCategory::Personalization,
            keywords: &[
                "wallpaper",
                "background",
                "video",
                "parallax",
                "depth",
                "3d",
                "glb",
                "image",
            ],
            apply_policy: ApplyPolicy::Explicit,
        }
    }

    fn render(&mut self, frame: &mut Frame, kit: &Kit, _out: &mut ModuleEvents) {
        let i18n = kit.i18n();
        let mut edited = false;
        let mut pick: Option<WallpaperPickTarget> = None;

        if let Some((target, path)) = &kit.wallpaper_picked {
            match *target {
                WallpaperPickTarget::Source => {
                    self.source.set(path);
                    edited = true;
                }
                WallpaperPickTarget::Background => {
                    self.background.set(path);
                    edited = true;
                }
                WallpaperPickTarget::Layer(idx) => {
                    if let Some(layer) = self.layers.get_mut(idx) {
                        layer.path.set(path);
                        edited = true;
                    }
                }
            }
        }

        // 1. Live 16:9 WYSIWYG Preview Card
        let preview_node = kit.group(
            frame,
            "wallpaper-preview",
            Some(i18n.text(Message::WallpaperPreview)),
            None,
            |group| {
                let preview_h = (group.inner_width() * 0.5625).clamp(180.0, 320.0);
                let (node, _clicked) = group.canvas(Message::WallpaperPreview, preview_h);
                match kit.wallpaper_status {
                    Some(WallpaperPreviewStatus::Loading) => {
                        group.note(
                            Some(Tone::Info),
                            i18n.text(Message::WallpaperPreviewLoading),
                        );
                    }
                    Some(WallpaperPreviewStatus::Failed) => {
                        group.note(
                            Some(Tone::Warning),
                            i18n.text(Message::WallpaperPreviewError),
                        );
                    }
                    _ => {
                        group.note(None, i18n.text(Message::WallpaperPreviewHint));
                    }
                }
                node
            },
        );

        // 2. Mode & Source Card
        kit.group(
            frame,
            "wallpaper-mode-source",
            Some(i18n.text(Message::WallpaperMode)),
            None,
            |group| {
                let mut selected = WallpaperMode::ALL
                    .iter()
                    .position(|m| *m == self.mode)
                    .unwrap_or(0);
                if group.segmented(
                    "wallpaper-mode",
                    i18n.text(Message::WallpaperMode),
                    None,
                    &mut selected,
                    &[
                        i18n.text(Message::WallpaperModeImage),
                        i18n.text(Message::WallpaperModeVideo),
                        i18n.text(Message::WallpaperMode3d),
                        i18n.text(Message::WallpaperModeParallax),
                    ],
                ) {
                    self.mode = WallpaperMode::ALL[selected.min(WallpaperMode::ALL.len() - 1)];
                    if self.mode == WallpaperMode::ThreeD && self.source.as_str().trim().is_empty()
                    {
                        self.source.set("builtin");
                    }
                    self.ensure_min_layers_for_parallax();
                    edited = true;
                }

                match self.mode {
                    WallpaperMode::Image | WallpaperMode::Video | WallpaperMode::ThreeD => {
                        edited |= group.field(
                            "wallpaper-source",
                            i18n.text(Message::WallpaperSource),
                            None,
                            &mut self.source,
                            Some(i18n.text(Message::WallpaperSourcePlaceholder)),
                        );
                        group.custom(|f, kit| {
                            f.row()
                                .with_opts(&LayoutOpts {
                                    gap: metrics().space_sm,
                                    cross: Align::Center,
                                    ..Default::default()
                                })
                                .show(|f| {
                                    f.flex(1.0);
                                    f.spacer(0.0);
                                    if kit::button(
                                        f,
                                        kit,
                                        i18n.text(Message::WallpaperChooseFile),
                                        true,
                                        false,
                                    ) {
                                        pick = Some(WallpaperPickTarget::Source);
                                    }
                                    if self.mode == WallpaperMode::Image
                                        && kit::button(
                                            f,
                                            kit,
                                            i18n.text(Message::WallpaperDefault),
                                            false,
                                            false,
                                        )
                                    {
                                        self.source.set("");
                                        edited = true;
                                    }
                                    if self.mode == WallpaperMode::ThreeD
                                        && kit::button(
                                            f,
                                            kit,
                                            i18n.text(Message::WallpaperBuiltin),
                                            false,
                                            false,
                                        )
                                    {
                                        self.source.set("builtin");
                                        edited = true;
                                    }
                                });
                        });
                    }
                    WallpaperMode::Parallax => {
                        let mut shift = self.max_shift;
                        let shift_text = format!("{} px", shift.round() as u32);
                        if group.slider(
                            &SliderSpec {
                                id: "wallpaper-max-shift",
                                title: i18n.text(Message::WallpaperMaxShift),
                                value_text: &shift_text,
                                range: (1.0, 256.0),
                                ends: Some(("1 px", "256 px")),
                                state: ControlState::Enabled,
                            },
                            &mut shift,
                        ) {
                            self.max_shift = shift.round().clamp(1.0, 256.0);
                            edited = true;
                        }

                        let mut transition = self.transition_ms as f32;
                        let transition_text = format!("{} ms", self.transition_ms);
                        if group.slider(
                            &SliderSpec {
                                id: "wallpaper-transition-ms",
                                title: i18n.text(Message::WallpaperTransitionMs),
                                value_text: &transition_text,
                                range: (80.0, 2000.0),
                                ends: Some(("80 ms", "2000 ms")),
                                state: ControlState::Enabled,
                            },
                            &mut transition,
                        ) {
                            self.transition_ms =
                                ((transition / 20.0).round() as u32 * 20).clamp(80, 2000);
                            edited = true;
                        }
                    }
                }

                if self.mode == WallpaperMode::ThreeD {
                    edited |= group.field(
                        "wallpaper-background",
                        i18n.text(Message::WallpaperBackground),
                        None,
                        &mut self.background,
                        Some(i18n.text(Message::WallpaperBackgroundPlaceholder)),
                    );
                    group.custom(|f, kit| {
                        f.row()
                            .with_opts(&LayoutOpts {
                                gap: metrics().space_sm,
                                cross: Align::Center,
                                ..Default::default()
                            })
                            .show(|f| {
                                f.flex(1.0);
                                f.spacer(0.0);
                                if kit::button(
                                    f,
                                    kit,
                                    i18n.text(Message::WallpaperChooseFile),
                                    false,
                                    false,
                                ) {
                                    pick = Some(WallpaperPickTarget::Background);
                                }
                                if !self.background.as_str().trim().is_empty()
                                    && kit::button(
                                        f,
                                        kit,
                                        i18n.text(Message::WallpaperClear),
                                        false,
                                        false,
                                    )
                                {
                                    self.background.set("");
                                    edited = true;
                                }
                            });
                    });
                }
            },
        );

        // 3. Parallax Depth Layers Card (only in Parallax mode)
        if self.mode == WallpaperMode::Parallax {
            let mut remove_index: Option<usize> = None;
            let mut move_up_index: Option<usize> = None;
            let mut move_down_index: Option<usize> = None;
            let mut add_layer = false;
            kit.group(
                frame,
                "wallpaper-parallax-layers",
                Some(i18n.text(Message::WallpaperParallaxLayers)),
                Some(i18n.text(Message::WallpaperParallaxLayersDescription)),
                |group| {
                    let count = self.layers.len();
                    for idx in 0..count {
                        let path_id = format!("wallpaper-layer-path-{idx}");
                        let depth_id = format!("wallpaper-layer-depth-{idx}");
                        let label =
                            format!("{} {}", i18n.text(Message::WallpaperLayerDepth), idx + 1);
                        edited |= group.field(
                            &path_id,
                            &label,
                            None,
                            &mut self.layers[idx].path,
                            Some(i18n.text(Message::WallpaperLayerPathPlaceholder)),
                        );

                        let mut depth = self.layers[idx].depth;
                        let depth_reading = format!("{:.0}%", depth * 100.0);
                        if group.slider(
                            &SliderSpec {
                                id: &depth_id,
                                title: i18n.text(Message::WallpaperLayerDepth),
                                value_text: &depth_reading,
                                range: (0.0, 1.0),
                                ends: Some(("0%", "100%")),
                                state: ControlState::Enabled,
                            },
                            &mut depth,
                        ) {
                            let snapped = (depth * 20.0).round() / 20.0;
                            self.layers[idx].depth = snapped.clamp(0.0, 1.0);
                            edited = true;
                        }

                        group.custom(|f, kit| {
                            f.row()
                                .with_opts(&LayoutOpts {
                                    gap: metrics().space_sm,
                                    cross: Align::Center,
                                    ..Default::default()
                                })
                                .show(|f| {
                                    f.flex(1.0);
                                    f.spacer(0.0);
                                    if kit::button(
                                        f,
                                        kit,
                                        i18n.text(Message::WallpaperChooseFile),
                                        false,
                                        false,
                                    ) {
                                        pick = Some(WallpaperPickTarget::Layer(idx));
                                    }
                                    if kit::button(
                                        f,
                                        kit,
                                        i18n.text(Message::WallpaperMoveUp),
                                        false,
                                        idx == 0,
                                    ) {
                                        move_up_index = Some(idx);
                                    }
                                    if kit::button(
                                        f,
                                        kit,
                                        i18n.text(Message::WallpaperMoveDown),
                                        false,
                                        idx + 1 >= count,
                                    ) {
                                        move_down_index = Some(idx);
                                    }
                                    if kit::button(
                                        f,
                                        kit,
                                        i18n.text(Message::WallpaperRemoveLayer),
                                        false,
                                        count <= MIN_PARALLAX_LAYERS,
                                    ) {
                                        remove_index = Some(idx);
                                    }
                                });
                        });
                    }
                    group.custom(|f, kit| {
                        f.row()
                            .with_opts(&LayoutOpts {
                                gap: metrics().space_sm,
                                cross: Align::Center,
                                ..Default::default()
                            })
                            .show(|f| {
                                f.flex(1.0);
                                f.spacer(0.0);
                                if kit::button(
                                    f,
                                    kit,
                                    i18n.text(Message::WallpaperAddLayer),
                                    true,
                                    count >= MAX_PARALLAX_LAYERS,
                                ) {
                                    add_layer = true;
                                }
                            });
                    });
                },
            );
            if let Some(idx) = move_up_index
                && idx > 0
            {
                let a = self.layers[idx - 1].path.as_str().to_string();
                let b = self.layers[idx].path.as_str().to_string();
                self.layers[idx - 1].path.set(&b);
                self.layers[idx].path.set(&a);
                edited = true;
            }
            if let Some(idx) = move_down_index
                && idx + 1 < self.layers.len()
            {
                let a = self.layers[idx].path.as_str().to_string();
                let b = self.layers[idx + 1].path.as_str().to_string();
                self.layers[idx].path.set(&b);
                self.layers[idx + 1].path.set(&a);
                edited = true;
            }
            if let Some(idx) = remove_index
                && self.layers.len() > MIN_PARALLAX_LAYERS
            {
                self.layers.remove(idx);
                edited = true;
            }
            if add_layer && self.layers.len() < MAX_PARALLAX_LAYERS {
                if self.layers.len() >= 2
                    && let Some(last) = self.layers.last()
                    && (last.depth - 1.0).abs() < 0.01
                {
                    let prev = self.layers[self.layers.len() - 2].depth;
                    let mid = ((prev + 1.0) * 0.5 * 20.0).round() / 20.0;
                    self.layers
                        .insert(self.layers.len() - 1, LayerDraft::new("", mid));
                } else {
                    let next_depth = self
                        .layers
                        .last()
                        .map_or(1.0, |last| (last.depth + 0.25).min(1.0));
                    self.layers.push(LayerDraft::new("", next_depth));
                }
                edited = true;
            }
        }

        // 4. Performance & Power Card
        kit.group(
            frame,
            "wallpaper-performance",
            Some(i18n.text(Message::WallpaperPerformance)),
            None,
            |group| {
                edited |= group.switch(
                    "wallpaper-pause-on-battery",
                    i18n.text(Message::WallpaperPauseOnBattery),
                    Some(i18n.text(Message::WallpaperPauseOnBatteryDescription)),
                    &mut self.pause_on_battery,
                    true,
                );
            },
        );

        kit.footnote(frame, i18n.text(Message::WallpaperApplyHint));
        self.touched |= edited;

        kit.panel.set(Some((
            preview_node,
            Panel::Wallpaper {
                draft: self.candidate(),
                pick,
            },
        )));
    }

    fn draft_state(&self) -> DraftState {
        if !self.edited() {
            DraftState::Clean
        } else if self.candidate().validate().is_err() {
            DraftState::Invalid(Message::WallpaperInvalid)
        } else {
            DraftState::Dirty
        }
    }

    fn apply(&mut self, out: &mut ModuleEvents) {
        if self.draft_state() != DraftState::Dirty {
            return;
        }
        let candidate = self.candidate();
        if candidate.validate().is_err() {
            return;
        }
        out.actions.push(SettingsAction::SetWallpaper {
            settings: candidate.clone(),
        });
        self.authoritative = candidate;
        self.touched = false;
    }

    fn revert(&mut self) {
        self.reset_editor();
    }

    fn update_settings(&mut self, snapshot: &SettingsSnapshot) {
        let pending = self.edited();
        self.authoritative = snapshot.wallpaper.clone();
        if !pending {
            self.reset_editor();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_to_video_requires_source_before_apply() {
        let mut module = WallpaperModule::new();
        module.mode = WallpaperMode::Video;
        module.touched = true;
        assert_eq!(
            module.draft_state(),
            DraftState::Invalid(Message::WallpaperInvalid)
        );
        module.source.set("/tmp/ambient.mp4");
        assert_eq!(module.draft_state(), DraftState::Dirty);
        let mut out = ModuleEvents::default();
        module.apply(&mut out);
        assert_eq!(out.actions.len(), 1);
        assert_eq!(module.draft_state(), DraftState::Clean);
    }

    #[test]
    fn parallax_draft_validates_layer_count_and_depth_order() {
        let mut module = WallpaperModule::new();
        module.mode = WallpaperMode::Parallax;
        module.layers = vec![
            LayerDraft::new("/tmp/far.png", 0.0),
            LayerDraft::new("/tmp/near.png", 1.0),
        ];
        module.touched = true;
        assert_eq!(module.draft_state(), DraftState::Dirty);

        // Reversed depths are rejected.
        module.layers[0].depth = 0.8;
        module.layers[1].depth = 0.2;
        assert_eq!(
            module.draft_state(),
            DraftState::Invalid(Message::WallpaperInvalid)
        );
    }

    #[test]
    fn pause_on_battery_toggle_reaches_transaction() {
        let mut module = WallpaperModule::new();
        assert!(module.pause_on_battery);
        module.pause_on_battery = false;
        module.touched = true;
        assert_eq!(module.draft_state(), DraftState::Dirty);
        let mut out = ModuleEvents::default();
        module.apply(&mut out);
        assert!(matches!(
            out.actions.as_slice(),
            [SettingsAction::SetWallpaper { settings }] if !settings.pause_on_battery
        ));
    }
}
