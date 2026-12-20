use optics_ui::{CornerRadii, Frame, Insets, LayoutOpts, TextBuf};
use tessera_design::icons::Glyph;
use tessera_desktop::output::ModeSpec;
use tessera_desktop::output::OutputInfo;
use tessera_desktop::output::OutputMode;
use tessera_desktop::output::OutputRole;
use tessera_desktop::output::VrrMode;
use tessera_desktop::settings::DisplaySettings;
use tessera_desktop::settings::DisplayStatus;
use tessera_desktop::settings::SettingsAction;
use tessera_desktop::settings::SettingsSnapshot;
use tessera_i18n::Message;
use tessera_primitives::Point;

use crate::kit::{
    self, Callout, ChoiceSpec, ControlState, Name, SliderSpec, Tone, metrics, weight,
};
use crate::module::{
    ApplyPolicy, DraftState, Kit, ModuleCategory, ModuleEvents, ModuleId, ModuleMetadata, PageTint,
    SettingsModule,
};

pub(crate) const DISPLAY_MODULE_ID: ModuleId = ModuleId::new("display");

const LAYOUT_RIGHT: usize = 0;
const LAYOUT_LEFT: usize = 1;
const LAYOUT_ABOVE: usize = 2;
const LAYOUT_BELOW: usize = 3;
const LAYOUT_CUSTOM: usize = 4;

const ROLE_AUTO: usize = 0;
const ROLE_EXTEND: usize = 1;
const ROLE_MIRROR: usize = 2;

const VRR_OFF: usize = 0;
const VRR_AUTO: usize = 1;
const VRR_ON: usize = 2;

/// Width of the resolution menu at 1× text scale; it carries the longest
/// labels on the page.
const MODE_W: f32 = 230.0;

/// Derived once per output snapshot. Mode strings contain no localized text.
struct OutputLabels {
    picker_id: String,
    current: String,
    modes: Vec<String>,
}

impl OutputLabels {
    fn new(index: usize, output: &OutputInfo) -> Self {
        Self {
            picker_id: format!("display-pick-{index}"),
            current: format_output_mode(&output.geometry.mode),
            modes: output_modes(output)
                .iter()
                .map(format_output_mode)
                .collect(),
        }
    }
}

/// Display editor with an explicit apply boundary.
pub(crate) struct DisplayModule {
    status: DisplayStatus,
    labels: Vec<OutputLabels>,
    output_index: usize,
    mode_index: usize,
    scale: f32,
    primary: bool,
    role: usize,
    vrr: usize,
    mirror_source_index: usize,
    topology_index: usize,
    layout: usize,
    x: TextBuf,
    y: TextBuf,
    editor_connector: Option<String>,
    /// The user edited the draft since the editor last synced.
    touched: bool,
    /// The transaction the editor described when it last synced: a draft
    /// equal to it has nothing to apply, however it got there.
    baseline: Option<Result<DisplaySettings, Message>>,
}

impl DisplayModule {
    pub(crate) fn new() -> Self {
        Self {
            status: DisplayStatus::default(),
            labels: Vec::new(),
            output_index: 0,
            mode_index: 0,
            scale: 1.0,
            primary: true,
            role: ROLE_AUTO,
            vrr: VRR_OFF,
            mirror_source_index: 0,
            topology_index: 0,
            layout: LAYOUT_RIGHT,
            x: TextBuf::new(16, "0"),
            y: TextBuf::new(16, "0"),
            editor_connector: None,
            touched: false,
            baseline: None,
        }
    }

    fn sync_editor(&mut self, connector: Option<&str>) {
        let outputs = &self.status.outputs;
        if outputs.is_empty() {
            self.output_index = 0;
            self.mode_index = 0;
            self.role = ROLE_AUTO;
            self.vrr = VRR_OFF;
            self.mirror_source_index = 0;
            self.editor_connector = None;
            self.touched = false;
            self.baseline = None;
            return;
        }
        let preferred = connector
            .or(self.editor_connector.as_deref())
            .and_then(|connector| {
                outputs
                    .iter()
                    .position(|output| output.connector == connector)
            })
            .unwrap_or(0);
        let output = &outputs[preferred];
        self.output_index = preferred;
        self.editor_connector = Some(output.connector.clone());
        self.mode_index = output
            .available_modes
            .iter()
            .position(|mode| *mode == output.geometry.mode)
            .unwrap_or(0);
        self.scale = output.geometry.scale.as_f32().clamp(0.25, 4.0);
        self.primary = preferred == 0;
        self.vrr = match self
            .status
            .vrr_modes
            .get(&output.connector)
            .copied()
            .unwrap_or_default()
        {
            VrrMode::Off => VRR_OFF,
            VrrMode::Automatic => VRR_AUTO,
            VrrMode::On => VRR_ON,
        };
        self.role = if output.role_source.is_auto() {
            ROLE_AUTO
        } else if output.role.is_mirror() {
            ROLE_MIRROR
        } else {
            ROLE_EXTEND
        };
        // Keep the source index ready even when the effective role is an
        // automatic mirror: switching the dropdown to Mirror should start at
        // the source the user is already looking at.
        self.mirror_source_index = match &output.role {
            OutputRole::Mirror { source } => outputs
                .iter()
                .filter(|candidate| {
                    candidate.connector != output.connector
                        && candidate.kind.is_physical()
                        && !candidate.role.is_mirror()
                })
                .position(|candidate| &candidate.connector == source)
                .unwrap_or(0),
            OutputRole::Extend => 0,
        };
        self.x.set(&output.geometry.logical_origin.x.to_string());
        self.y.set(&output.geometry.logical_origin.y.to_string());
        self.layout = outputs
            .first()
            .map(|primary| infer_layout(output, primary))
            .unwrap_or(LAYOUT_CUSTOM);
        self.touched = false;
        self.baseline = Some(self.pending_settings());
    }

    fn position(&self, output: &OutputInfo, mode: OutputMode) -> Option<Point> {
        let custom = || custom_position(&self.x, &self.y);
        if self.layout == LAYOUT_CUSTOM {
            return custom();
        }
        let primary = self.status.outputs.first()?;
        if primary.connector == output.connector {
            return custom();
        }
        let primary_rect = primary.geometry.logical_rect();
        let scale = self.scale.clamp(0.25, 4.0);
        let selected_w = ((mode.width as f32) / scale).round().max(1.0) as i32;
        let selected_h = ((mode.height as f32) / scale).round().max(1.0) as i32;
        Some(match self.layout {
            LAYOUT_LEFT => Point {
                x: primary_rect.origin.x - selected_w,
                y: primary_rect.origin.y,
            },
            LAYOUT_ABOVE => Point {
                x: primary_rect.origin.x,
                y: primary_rect.origin.y - selected_h,
            },
            LAYOUT_BELOW => Point {
                x: primary_rect.origin.x,
                y: primary_rect.origin.y + primary_rect.size.h,
            },
            _ => Point {
                x: primary_rect.origin.x + primary_rect.size.w,
                y: primary_rect.origin.y,
            },
        })
    }
}

impl DisplayModule {
    /// Whether the draft differs from what the editor last synced to.
    fn edited(&self) -> bool {
        self.touched && self.baseline.as_ref() != Some(&self.pending_settings())
    }

    /// The output the editor is showing.
    fn output(&self) -> Option<&OutputInfo> {
        self.status.outputs.get(self.output_index)
    }

    /// Outputs `output` may mirror: other physical outputs that are not
    /// mirrors themselves.
    fn mirror_candidates(outputs: &[OutputInfo], output: &OutputInfo) -> Vec<usize> {
        outputs
            .iter()
            .enumerate()
            .filter(|(_, candidate)| {
                candidate.connector != output.connector
                    && candidate.kind.is_physical()
                    && !candidate.role.is_mirror()
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// The draft as the one display transaction it applies as, or the reason
    /// it cannot be applied.
    fn pending_settings(&self) -> Result<DisplaySettings, Message> {
        let output = self.output().ok_or(Message::NoDisplays)?;
        let role = if output.kind.is_physical() {
            self.role
        } else {
            ROLE_AUTO
        };
        let modes = output_modes(output);
        let mode = modes[self.mode_index.min(modes.len() - 1)];
        let vrr = output.vrr.capable.then_some(match self.vrr {
            VRR_AUTO => VrrMode::Automatic,
            VRR_ON => VrrMode::On,
            _ => VrrMode::Off,
        });
        if role == ROLE_MIRROR {
            let candidates = Self::mirror_candidates(&self.status.outputs, output);
            let source = candidates
                .get(
                    self.mirror_source_index
                        .min(candidates.len().saturating_sub(1)),
                )
                .map(|index| self.status.outputs[*index].connector.clone())
                .ok_or(Message::NoMirrorSource)?;
            return Ok(DisplaySettings {
                connector: output.connector.clone(),
                role: Some(OutputRole::Mirror { source }),
                mode: Some(mode_spec(mode)),
                scale: None,
                position: None,
                primary: false,
                vrr,
                tentative: true,
            });
        }
        let position = self
            .position(output, mode)
            .ok_or(Message::InvalidPosition)?;
        Ok(DisplaySettings {
            connector: output.connector.clone(),
            role: (role != ROLE_AUTO).then_some(OutputRole::Extend),
            mode: Some(mode_spec(mode)),
            scale: Some(f64::from(self.scale.clamp(0.25, 4.0))),
            position: Some(position),
            primary: self.primary,
            vrr,
            tentative: true,
        })
    }

    /// One tile per output; pressing a tile edits that output.
    ///
    /// Only one display transaction can be pending (the outbox keeps the
    /// newest `SetDisplay`), so while this display has unapplied edits the
    /// other tiles are locked rather than silently discarding the draft.
    fn render_picker(&mut self, frame: &mut Frame, kit: &Kit) {
        let m = metrics();
        let i18n = kit.i18n();
        let p = *kit.palette();
        let locked = self.edited();
        let count = self.status.outputs.len().max(1) as f32;
        let tile_w = ((kit.width - m.space_md * (count - 1.0)) / count).clamp(
            kit.scaled(120.0).min(kit.width),
            kit.scaled(220.0).min(kit.width),
        );
        let mut picked = None;
        frame
            .row()
            .with_opts(&LayoutOpts {
                width: kit.width,
                gap: m.space_md,
                row_gap: m.space_md,
                wrap: true,
                ..Default::default()
            })
            .show(|frame| {
                for (index, output) in self.status.outputs.iter().enumerate() {
                    let selected = index == self.output_index;
                    let interactive = selected || !locked;
                    let opts = LayoutOpts {
                        width: tile_w,
                        padding: Insets::all(m.space_md),
                        gap: 2.0,
                        bg: p.card,
                        border: if selected { p.accent } else { p.card_border },
                        border_width: if selected {
                            2.0 * kit.design.strokes.hairline
                        } else {
                            kit.design.strokes.hairline
                        },
                        corner_radii: CornerRadii::uniform(m.card_radius),
                        ..Default::default()
                    };
                    let text = if interactive {
                        (p.text, p.text_secondary)
                    } else {
                        (p.text_tertiary, p.text_tertiary)
                    };
                    let body = |frame: &mut Frame| {
                        screen_shape(frame, kit, &output.geometry.mode, selected);
                        kit.space(frame, m.space_sm);
                        kit.label(
                            frame,
                            &output.connector,
                            kit.body_size(),
                            weight::SEMIBOLD,
                            text.0,
                        );
                        kit.label(
                            frame,
                            &self.labels[index].current,
                            kit.caption_size(),
                            weight::REGULAR,
                            text.1,
                        );
                        let caption = if index == 0 {
                            Some((i18n.text(Message::PrimaryDisplay).to_owned(), p.accent_text))
                        } else if output.role.is_mirror() {
                            Some((role_text(&output.role, i18n), p.text_tertiary))
                        } else {
                            None
                        };
                        if let Some((caption, color)) = caption {
                            kit.label(frame, &caption, kit.caption_size(), weight::MEDIUM, color);
                        }
                    };
                    if interactive {
                        let (response, ()) = frame
                            .column()
                            .with_opts(&opts)
                            .id_label(&self.labels[index].picker_id, &output.connector)
                            .show(body);
                        if response.clicked && !selected {
                            picked = Some(output.connector.clone());
                        }
                    } else {
                        frame.column().with_opts(&opts).show(body);
                    }
                }
            });
        if locked && self.status.outputs.len() > 1 {
            kit.footnote(frame, i18n.text(Message::DisplayFinishChangesFirst));
        }
        if let Some(connector) = picked {
            self.sync_editor(Some(&connector));
        }
    }
}

impl Default for DisplayModule {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsModule for DisplayModule {
    fn metadata(&self) -> ModuleMetadata {
        ModuleMetadata {
            id: DISPLAY_MODULE_ID,
            title: Message::Display,
            summary: Message::DisplayDescription,
            icon: Glyph::Monitor.id(),
            tint: PageTint::Blue,
            category: ModuleCategory::Hardware,
            keywords: &["display", "monitor", "resolution", "refresh", "scale"],
            apply_policy: ApplyPolicy::Explicit,
        }
    }

    fn render(&mut self, frame: &mut Frame, kit: &Kit, out: &mut ModuleEvents) {
        let i18n = kit.i18n();

        if let Some(seconds) = self.status.pending_revert_seconds {
            let title = format!("{} {seconds}s", i18n.text(Message::DisplayRevertPending));
            if kit
                .callout(
                    frame,
                    &Callout::new("display-revert", Tone::Warning, &title)
                        .action(i18n.text(Message::ConfirmDisplay)),
                )
                .action
            {
                out.actions.push(SettingsAction::ConfirmDisplay);
            }
        }
        if let Some(error) = self.status.error.as_deref() {
            kit.callout(frame, &Callout::new("display-error", Tone::Critical, error));
        }

        if self.status.outputs.is_empty() {
            kit.empty_state(
                frame,
                Glyph::Monitor.id(),
                i18n.text(Message::NoDisplays),
                "",
            );
            return;
        }
        self.output_index = self.output_index.min(self.status.outputs.len() - 1);
        if self.editor_connector.as_deref()
            != Some(self.status.outputs[self.output_index].connector.as_str())
        {
            let connector = self.status.outputs[self.output_index].connector.clone();
            self.sync_editor(Some(&connector));
        }

        self.render_picker(frame, kit);
        let output = &self.status.outputs[self.output_index];
        let labels = &self.labels[self.output_index];

        if !self.status.configurable {
            kit.callout(
                frame,
                &Callout::new(
                    "display-host-managed",
                    Tone::Info,
                    i18n.text(Message::DisplayHostManaged),
                ),
            );
            kit.group(
                frame,
                "display-summary",
                Some(&output.connector),
                None,
                |group| {
                    group.value(
                        i18n.text(Message::ResolutionAndRefresh),
                        None,
                        &labels.current,
                    );
                    group.value(
                        i18n.text(Message::Scale),
                        None,
                        &format!("{:.0}%", output.geometry.scale.as_f32() * 100.0),
                    );
                    group.value(
                        i18n.text(Message::Arrangement),
                        None,
                        &format!(
                            "{}, {}",
                            output.geometry.logical_origin.x, output.geometry.logical_origin.y
                        ),
                    );
                },
            );
            return;
        }

        let can_mirror = output.kind.is_physical();
        if !can_mirror {
            self.role = ROLE_AUTO;
        }
        let current_primary = self
            .status
            .outputs
            .first()
            .is_some_and(|primary| primary.connector == output.connector);
        if current_primary {
            self.layout = LAYOUT_CUSTOM;
        }
        let mut edited = false;

        kit.group(
            frame,
            "display-output",
            Some(&output.connector),
            None,
            |group| {
                if can_mirror {
                    // While automatic, say what the policy resolved this display
                    // to, so the choice is never a mystery.
                    let automatic = (self.role == ROLE_AUTO).then(|| {
                        format!(
                            "{} ({})",
                            i18n.text(Message::FollowsAutomaticTopology),
                            role_text(&output.role, i18n)
                        )
                    });
                    edited |= group.choice(
                        "display-role",
                        i18n.text(Message::OutputRole),
                        automatic.as_deref(),
                        &mut self.role,
                        &[
                            i18n.text(Message::Automatic),
                            i18n.text(Message::ExtendDesktop),
                            i18n.text(Message::MirrorDisplay),
                        ],
                        true,
                    );
                }
                let mirroring = can_mirror && self.role == ROLE_MIRROR;

                if mirroring {
                    let candidates = Self::mirror_candidates(&self.status.outputs, output);
                    if candidates.is_empty() {
                        group.note(Some(Tone::Warning), i18n.text(Message::NoMirrorSource));
                    } else {
                        let labels = candidates
                            .iter()
                            .map(|index| {
                                let candidate = &self.status.outputs[*index];
                                format!(
                                    "{} · {} × {}",
                                    candidate.connector,
                                    candidate.geometry.mode.width,
                                    candidate.geometry.mode.height
                                )
                            })
                            .collect::<Vec<_>>();
                        let items = labels.iter().map(String::as_str).collect::<Vec<_>>();
                        self.mirror_source_index =
                            self.mirror_source_index.min(candidates.len() - 1);
                        edited |= group.choice(
                            "display-mirror-source",
                            i18n.text(Message::MirrorSource),
                            Some(i18n.text(Message::MirrorFollowsSource)),
                            &mut self.mirror_source_index,
                            &items,
                            true,
                        );
                    }
                }

                let items = labels.modes.iter().map(String::as_str).collect::<Vec<_>>();
                self.mode_index = self.mode_index.min(items.len() - 1);
                edited |= group.choice_with(
                    &ChoiceSpec {
                        id: "display-mode",
                        title: i18n.text(Message::ResolutionAndRefresh),
                        subtitle: None,
                        items: &items,
                        enabled: true,
                        width: MODE_W,
                    },
                    &mut self.mode_index,
                );
                if mirroring {
                    return;
                }

                let reading = format!("{:.0}%", self.scale * 100.0);
                if group.slider(
                    &SliderSpec {
                        id: "display-scale",
                        title: i18n.text(Message::Scale),
                        value_text: &reading,
                        range: (0.25, 4.0),
                        ends: Some(("25%", "400%")),
                        state: ControlState::Enabled,
                    },
                    &mut self.scale,
                ) {
                    self.scale = (self.scale * 4.0).round() / 4.0;
                    edited = true;
                }

                if output.vrr.capable {
                    edited |= group.segmented(
                        "display-vrr",
                        i18n.text(Message::AdaptiveSync),
                        None,
                        &mut self.vrr,
                        &[
                            i18n.text(Message::Off),
                            i18n.text(Message::AdaptiveSyncAuto),
                            i18n.text(Message::On),
                        ],
                    );
                } else {
                    group.value(
                        i18n.text(Message::AdaptiveSync),
                        None,
                        i18n.text(Message::AdaptiveSyncUnavailable),
                    );
                }

                // There is always exactly one primary, and the picker tile already
                // names it: only another display offers the switch, which can
                // promote it but never demote the current primary.
                if !current_primary {
                    let mut primary = self.primary;
                    if group.switch(
                        "display-primary",
                        i18n.text(Message::MakePrimary),
                        None,
                        &mut primary,
                        true,
                    ) {
                        self.primary = primary;
                        edited = true;
                    }
                }

                if current_primary {
                    group.value(
                        i18n.text(Message::Arrangement),
                        None,
                        i18n.text(Message::CustomPosition),
                    );
                } else {
                    edited |= group.choice(
                        "display-arrangement",
                        i18n.text(Message::Arrangement),
                        None,
                        &mut self.layout,
                        &[
                            i18n.text(Message::RightOfPrimary),
                            i18n.text(Message::LeftOfPrimary),
                            i18n.text(Message::AbovePrimary),
                            i18n.text(Message::BelowPrimary),
                            i18n.text(Message::CustomPosition),
                        ],
                        true,
                    );
                }
                if self.layout == LAYOUT_CUSTOM {
                    let gap = metrics().space_lg;
                    let field_w = ((group.inner_width() - gap) / 2.0).max(80.0);
                    group.custom(|f, kit| {
                        let p = *kit.palette();
                        f.row()
                            .with_opts(&LayoutOpts {
                                gap,
                                wrap: true,
                                row_gap: metrics().space_sm,
                                ..Default::default()
                            })
                            .show(|f| {
                                for (id, title, buffer) in [
                                    (
                                        "display-position-x",
                                        Message::HorizontalPosition,
                                        &mut self.x,
                                    ),
                                    ("display-position-y", Message::VerticalPosition, &mut self.y),
                                ] {
                                    f.column()
                                        .with_opts(&LayoutOpts {
                                            gap: metrics().space_xs + 2.0,
                                            ..Default::default()
                                        })
                                        .show(|f| {
                                            let title = i18n.text(title);
                                            kit.label(
                                                f,
                                                title,
                                                kit.caption_size(),
                                                weight::REGULAR,
                                                p.text_secondary,
                                            );
                                            edited |= kit::field(
                                                f,
                                                kit,
                                                id,
                                                Name {
                                                    title,
                                                    description: None,
                                                },
                                                buffer,
                                                None,
                                                field_w,
                                            );
                                        });
                                }
                            });
                    });
                    if custom_position(&self.x, &self.y).is_none() {
                        group.note(Some(Tone::Critical), i18n.text(Message::InvalidPosition));
                    }
                }
            },
        );
        self.touched |= edited;

        if self.status.configurable {
            let mut topology = self.topology_index;
            kit.group(frame, "display-topology", None, None, |group| {
                group.choice(
                    "display-topology",
                    i18n.text(Message::DefaultTopology),
                    None,
                    &mut topology,
                    &[
                        i18n.text(Message::Automatic),
                        i18n.text(Message::ExtendDesktop),
                        i18n.text(Message::MirrorDisplay),
                    ],
                    true,
                )
            });
            if topology != self.topology_index {
                self.topology_index = topology;
                out.actions.push(SettingsAction::SetDisplayTopology {
                    topology: topology_from_index(topology),
                });
            }
        }
        kit.footnote(frame, i18n.text(Message::DisplayApplyHint));
    }

    fn draft_state(&self) -> DraftState {
        if !self.edited() {
            return DraftState::Clean;
        }
        match self.pending_settings() {
            Ok(_) => DraftState::Dirty,
            Err(reason) => DraftState::Invalid(reason),
        }
    }

    fn apply(&mut self, out: &mut ModuleEvents) {
        if self.draft_state() != DraftState::Dirty {
            return;
        }
        if let Ok(settings) = self.pending_settings() {
            out.actions.push(SettingsAction::SetDisplay {
                settings: settings.clone(),
            });
            // The draft is now what the compositor holds (tentatively, under
            // its revert timer); the confirming snapshot resyncs the editor.
            self.baseline = Some(Ok(settings));
            self.touched = false;
        }
    }

    fn revert(&mut self) {
        let connector = self.editor_connector.clone();
        self.sync_editor(connector.as_deref());
    }

    fn update_settings(&mut self, snapshot: &SettingsSnapshot) {
        let selected = self.editor_connector.clone();
        let selected_index = selected.as_deref().and_then(|connector| {
            snapshot
                .display
                .outputs
                .iter()
                .position(|output| output.connector == connector)
        });
        let pending = self.edited();
        if self.status.outputs != snapshot.display.outputs {
            self.labels = snapshot
                .display
                .outputs
                .iter()
                .enumerate()
                .map(|(index, output)| OutputLabels::new(index, output))
                .collect();
        }
        self.status.clone_from(&snapshot.display);
        self.topology_index = topology_index(self.status.topology);
        if pending && let Some(index) = selected_index {
            // Hotplug can reorder outputs while a draft is open.
            self.output_index = index;
        } else {
            self.sync_editor(selected.as_deref());
        }
    }
}

fn topology_index(topology: tessera_desktop::output::DisplayTopology) -> usize {
    match topology {
        tessera_desktop::output::DisplayTopology::Auto => 0,
        tessera_desktop::output::DisplayTopology::Extend => 1,
        tessera_desktop::output::DisplayTopology::Mirror => 2,
    }
}

fn topology_from_index(index: usize) -> tessera_desktop::output::DisplayTopology {
    match index {
        1 => tessera_desktop::output::DisplayTopology::Extend,
        2 => tessera_desktop::output::DisplayTopology::Mirror,
        _ => tessera_desktop::output::DisplayTopology::Auto,
    }
}

fn infer_layout(output: &OutputInfo, primary: &OutputInfo) -> usize {
    if output.connector == primary.connector {
        return LAYOUT_CUSTOM;
    }
    let output_rect = output.geometry.logical_rect();
    let primary_rect = primary.geometry.logical_rect();
    if output_rect.origin.x == primary_rect.origin.x + primary_rect.size.w
        && output_rect.origin.y == primary_rect.origin.y
    {
        LAYOUT_RIGHT
    } else if output_rect.origin.x + output_rect.size.w == primary_rect.origin.x
        && output_rect.origin.y == primary_rect.origin.y
    {
        LAYOUT_LEFT
    } else if output_rect.origin.y + output_rect.size.h == primary_rect.origin.y
        && output_rect.origin.x == primary_rect.origin.x
    {
        LAYOUT_ABOVE
    } else if output_rect.origin.y == primary_rect.origin.y + primary_rect.size.h
        && output_rect.origin.x == primary_rect.origin.x
    {
        LAYOUT_BELOW
    } else {
        LAYOUT_CUSTOM
    }
}

fn mode_spec(mode: OutputMode) -> ModeSpec {
    ModeSpec {
        width: mode.width,
        height: mode.height,
        refresh_hz: Some(mode.refresh_mhz.saturating_add(500) / 1_000),
    }
}

fn format_output_mode(mode: &OutputMode) -> String {
    let refresh = if mode.refresh_mhz.is_multiple_of(1_000) {
        format!("{} Hz", mode.refresh_mhz / 1_000)
    } else {
        format!("{:.2} Hz", mode.refresh_mhz as f64 / 1_000.0)
    };
    format!("{} × {} · {refresh}", mode.width, mode.height)
}

/// A display drawn as its screen: a bezel at the mode's aspect ratio, filled
/// with the accent when it is the one being edited. A shape, not a glyph, so
/// the picker costs nothing from the glyph budget however many displays
/// there are.
fn screen_shape(frame: &mut Frame, kit: &Kit, mode: &OutputMode, selected: bool) {
    const BOX_W: f32 = 56.0;
    const BOX_H: f32 = 36.0;
    let p = kit.palette();
    let aspect = if mode.height > 0 {
        mode.width as f32 / mode.height as f32
    } else {
        16.0 / 9.0
    };
    let (w, h) = if aspect >= BOX_W / BOX_H {
        (BOX_W, (BOX_W / aspect).max(12.0))
    } else {
        ((BOX_H * aspect).max(12.0), BOX_H)
    };
    frame
        .row()
        .with_opts(&LayoutOpts {
            width: BOX_W,
            height: BOX_H,
            cross: optics_ui::Align::End,
            ..Default::default()
        })
        .show(|frame| {
            frame
                .row()
                .with_opts(&LayoutOpts {
                    width: w,
                    height: h,
                    padding: Insets::all(3.0),
                    bg: if selected { p.accent } else { p.control_hover },
                    corner_radii: CornerRadii::uniform(5.0),
                    ..Default::default()
                })
                .show(|frame| {
                    frame
                        .row()
                        .with_opts(&LayoutOpts {
                            flex: 1.0,
                            height: h - 6.0,
                            bg: if selected {
                                p.wash(p.on_accent, true)
                            } else {
                                p.sunken
                            },
                            corner_radii: CornerRadii::uniform(3.0),
                            ..Default::default()
                        })
                        .show(|_| {});
                });
        });
}

/// The localized description of an output role.
fn role_text(role: &OutputRole, i18n: &tessera_i18n::Localizer) -> String {
    match role {
        OutputRole::Extend => i18n.text(Message::ExtendDesktop).to_owned(),
        OutputRole::Mirror { source } => {
            format!("{} · {source}", i18n.text(Message::MirrorDisplay))
        }
    }
}

fn custom_position(x: &TextBuf, y: &TextBuf) -> Option<Point> {
    Some(Point {
        x: x.as_str().trim().parse().ok()?,
        y: y.as_str().trim().parse().ok()?,
    })
}

/// The modes an output offers; never empty.
fn output_modes(output: &OutputInfo) -> &[OutputMode] {
    if output.available_modes.is_empty() {
        std::slice::from_ref(&output.geometry.mode)
    } else {
        &output.available_modes
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn output(connector: &str, x: i32, y: i32, width: i32, height: i32) -> OutputInfo {
        let mode = OutputMode {
            width,
            height,
            refresh_mhz: 60_000,
        };
        OutputInfo {
            connector: connector.into(),
            geometry: tessera_desktop::output::OutputGeometry {
                mode,
                scale: tessera_desktop::output::Scale::IDENTITY,
                transform: tessera_primitives::Transform::Normal,
                logical_origin: Point { x, y },
                logical_size_override: None,
            },
            kind: tessera_desktop::output::OutputKind::External,
            available_modes: vec![mode],
            color_caps: tessera_primitives::edid::EdidColorCapabilities::default(),
            role: tessera_desktop::output::OutputRole::Extend,
            role_source: tessera_desktop::output::OutputRoleSource::Auto,
            vrr: Default::default(),
            scanout_device: Default::default(),
        }
    }

    fn two_displays() -> DisplayModule {
        let mut module = DisplayModule::new();
        module.update_settings(&SettingsSnapshot {
            display: DisplayStatus {
                configurable: true,
                topology: tessera_desktop::output::DisplayTopology::Auto,
                outputs: vec![
                    output("eDP-1", 0, 0, 1920, 1080),
                    output("DP-1", 1920, 0, 2560, 1440),
                ],
                vrr_modes: Default::default(),
                error: None,
                pending_revert_seconds: None,
            },
            ..SettingsSnapshot::default()
        });
        module.sync_editor(Some("DP-1"));
        module
    }

    #[test]
    fn display_labels_and_draft_follow_connector_after_hotplug() {
        let mut module = two_displays();
        module.scale = 1.5;
        module.touched = true;
        let mut display = module.status.clone();
        display.outputs.swap(0, 1);
        display.outputs[0].available_modes.clear();
        display.outputs[0].geometry.mode.width = 2880;
        module.update_settings(&SettingsSnapshot {
            display,
            ..Default::default()
        });
        assert_eq!(module.output().unwrap().connector, "DP-1");
        assert_eq!(module.scale, 1.5);
        assert_eq!(module.draft_state(), DraftState::Dirty);
        let labels = &module.labels[module.output_index];
        assert!(labels.current.contains("2880"));
        assert_eq!(labels.modes, std::slice::from_ref(&labels.current));
    }

    #[test]
    fn a_draft_edited_back_to_the_synced_state_is_clean() {
        let mut module = two_displays();
        assert_eq!(module.draft_state(), DraftState::Clean);
        let scale = module.scale;
        module.scale = scale + 0.25;
        module.touched = true;
        assert_eq!(module.draft_state(), DraftState::Dirty);
        module.scale = scale;
        assert_eq!(module.draft_state(), DraftState::Clean);
    }

    #[test]
    fn invalid_drafts_name_their_reason() {
        let mut module = two_displays();
        module.layout = LAYOUT_CUSTOM;
        module.x.set("left");
        module.touched = true;
        assert_eq!(
            module.draft_state(),
            DraftState::Invalid(Message::InvalidPosition)
        );

        let mut module = two_displays();
        // The only other display is already a mirror: nothing to mirror.
        module.status.outputs[0].role = OutputRole::Mirror {
            source: "DP-1".into(),
        };
        module.role = ROLE_MIRROR;
        module.touched = true;
        assert_eq!(
            module.draft_state(),
            DraftState::Invalid(Message::NoMirrorSource)
        );
        let mut out = ModuleEvents::default();
        module.apply(&mut out);
        assert!(out.actions.is_empty(), "an invalid draft never leaves");
    }

    #[test]
    fn applying_emits_one_tentative_transaction_and_settles() {
        let mut module = two_displays();
        module.scale = 2.0;
        module.touched = true;
        let mut out = ModuleEvents::default();
        module.apply(&mut out);
        module.apply(&mut out);
        assert_eq!(out.actions.len(), 1);
        assert!(matches!(
            &out.actions[0],
            SettingsAction::SetDisplay { settings } if settings.tentative && settings.connector == "DP-1"
        ));
        assert_eq!(module.draft_state(), DraftState::Clean);
    }

    #[test]
    fn role_text_is_localized() {
        let i18n = tessera_i18n::Localizer::new("zh-CN");
        assert_eq!(
            role_text(&OutputRole::Extend, &i18n),
            i18n.text(Message::ExtendDesktop)
        );
        let mirror = role_text(
            &OutputRole::Mirror {
                source: "eDP-1".into(),
            },
            &i18n,
        );
        assert!(mirror.starts_with(i18n.text(Message::MirrorDisplay)) && mirror.ends_with("eDP-1"));
    }

    #[test]
    fn editor_tracks_connector_mode_and_extended_layout() {
        let mut module = DisplayModule::new();
        module.update_settings(&SettingsSnapshot {
            display: DisplayStatus {
                configurable: true,
                topology: tessera_desktop::output::DisplayTopology::Auto,
                outputs: vec![
                    output("eDP-1", 0, 0, 1920, 1080),
                    output("DP-1", 1920, 0, 2560, 1440),
                ],
                vrr_modes: std::collections::BTreeMap::from([("DP-1".into(), VrrMode::Automatic)]),
                error: None,
                pending_revert_seconds: None,
            },
            ..SettingsSnapshot::default()
        });
        module.sync_editor(Some("DP-1"));
        assert_eq!(module.output_index, 1);
        assert_eq!(module.mode_index, 0);
        assert_eq!(module.layout, LAYOUT_RIGHT);
        assert_eq!(module.vrr, VRR_AUTO);
        assert!(!module.primary);
        assert_eq!(module.x.as_str(), "1920");
        assert_eq!(module.y.as_str(), "0");
    }

    #[test]
    fn editor_shows_automatic_for_an_auto_resolved_mirror() {
        let mut module = DisplayModule::new();
        let mut mirror = output("HDMI-A-1", 0, 0, 1280, 720);
        mirror.role = OutputRole::Mirror {
            source: "eDP-1".into(),
        };
        mirror.role_source = tessera_desktop::output::OutputRoleSource::Auto;
        mirror.geometry.logical_size_override = Some(tessera_primitives::Size { w: 1920, h: 1080 });
        module.update_settings(&SettingsSnapshot {
            display: DisplayStatus {
                configurable: true,
                topology: tessera_desktop::output::DisplayTopology::Auto,
                outputs: vec![output("eDP-1", 0, 0, 1920, 1080), mirror],
                vrr_modes: Default::default(),
                error: None,
                pending_revert_seconds: None,
            },
            ..SettingsSnapshot::default()
        });
        module.sync_editor(Some("HDMI-A-1"));
        assert_eq!(module.role, ROLE_AUTO);
        assert_eq!(module.mirror_source_index, 0);
    }

    #[test]
    fn editor_syncs_a_mirror_role_and_its_source() {
        let mut module = DisplayModule::new();
        let mut mirror = output("HDMI-A-1", 0, 0, 1280, 720);
        mirror.role = OutputRole::Mirror {
            source: "DP-1".into(),
        };
        mirror.role_source = tessera_desktop::output::OutputRoleSource::Explicit;
        mirror.geometry.logical_size_override = Some(tessera_primitives::Size { w: 1920, h: 1080 });
        module.update_settings(&SettingsSnapshot {
            display: DisplayStatus {
                configurable: true,
                topology: tessera_desktop::output::DisplayTopology::Auto,
                outputs: vec![
                    output("eDP-1", 0, 0, 1920, 1080),
                    output("DP-1", 1920, 0, 1920, 1080),
                    mirror,
                ],
                vrr_modes: Default::default(),
                error: None,
                pending_revert_seconds: None,
            },
            ..SettingsSnapshot::default()
        });
        module.sync_editor(Some("HDMI-A-1"));
        assert_eq!(module.role, ROLE_MIRROR);
        assert_eq!(
            module.mirror_source_index, 1,
            "the index is within the filtered source list"
        );
        assert!(!module.primary);
        assert_eq!(module.status.outputs[2].geometry.logical_size().w, 1920);
    }

    #[test]
    fn relative_layout_uses_edited_mode_and_scale() {
        let mut module = DisplayModule::new();
        let primary = output("eDP-1", 0, 0, 1920, 1080);
        let secondary = output("DP-1", 1920, 0, 2560, 1440);
        module.status.outputs = vec![primary, secondary.clone()];
        module.layout = LAYOUT_LEFT;
        module.scale = 2.0;
        assert_eq!(
            module.position(
                &secondary,
                OutputMode {
                    width: 2560,
                    height: 1440,
                    refresh_mhz: 144_000,
                },
            ),
            Some(Point { x: -1280, y: 0 })
        );
    }
}
