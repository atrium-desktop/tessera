use super::*;

pub(super) struct RenderedSource {
    pub(super) connector: String,
    pub(super) target_idx: usize,
    pub(super) format: optics_gfx::Format,
    pub(super) color_pipeline: tessera_desktop::output::ColorPipeline,
    pub(super) dmabuf: optics_gfx::SurfaceDmabuf,
    pub(super) lease: std::rc::Rc<optics_gfx::DmabufLease>,
    pub(super) origin: tessera_primitives::Point,
    pub(super) scale: f32,
    pub(super) mode: (u32, u32),
    pub(super) source_damage: FrameDamage,
    pub(super) export_times: Option<(u64, u64)>,
    pub(super) gpu_sample: Option<std::num::NonZeroU64>,
}

pub(super) struct MirrorSourceView<'a> {
    pub(super) fd: &'a OwnedFd,
    pub(super) acquire_fence: Option<&'a OwnedFd>,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) stride: u32,
    pub(super) modifier: u64,
    pub(super) format: optics_gfx::Format,
    pub(super) color_pipeline: tessera_desktop::output::ColorPipeline,
    pub(super) origin: tessera_primitives::Point,
    pub(super) scale: f32,
    pub(super) mode: (u32, u32),
    pub(super) lease: &'a std::rc::Rc<optics_gfx::DmabufLease>,
    pub(super) source_damage: Option<&'a FrameDamage>,
}

pub(super) struct TargetMeta {
    pub(super) connector: String,
    pub(super) last_source_export: Option<RetainedSourceExport>,
    pub(super) source_lease: Option<std::rc::Rc<optics_gfx::DmabufLease>>,
    pub(super) import_cache: TargetImportCache,
    pub(super) gpu_timing: gpu_timing::GpuTiming,
    pub(super) mode: (u32, u32),
    pub(super) format: optics_gfx::Format,
    pub(super) color_pipeline: tessera_desktop::output::ColorPipeline,
    pub(super) source: String,
    pub(super) needs_present: bool,
    pub(super) last_mirror_cursor_rect: Option<tessera_primitives::Rect>,
    pub(super) upright: Option<super::state::UprightComposition>,
}

/// Temporarily splits a presentation group's targets into disjoint `meta`,
/// `canvases`, and `surfaces` vecs so `SubmittedFrame<'_>` borrows `&surfaces[i]`
/// across the group's entire render + KMS commit sequence while `canvases[i]`
/// and `meta[i]` remain independently borrowable.
///
/// Field drop order is safety-critical: `meta` (holding `last_source_export`,
/// `source_lease`, and `import_cache`) and `canvases` are declared before
/// `surfaces` so all `optics_gfx::DmabufLease` handles and canvas pass states drop
/// before the underlying `optics_gfx::Surface`s even on early exit.
pub(super) struct GroupTargets {
    pub(super) meta: Vec<TargetMeta>,
    pub(super) canvases: Vec<optics_gfx::Canvas>,
    pub(super) surfaces: Vec<optics_gfx::Surface>,
}

impl GroupTargets {
    pub(super) fn take_from(
        targets: &mut std::collections::BTreeMap<String, OutputTarget>,
        connectors: &[String],
    ) -> Self {
        let mut meta = Vec::with_capacity(connectors.len());
        let mut canvases = Vec::with_capacity(connectors.len());
        let mut surfaces = Vec::with_capacity(connectors.len());
        for connector in connectors {
            if let Some(target) = targets.remove(connector) {
                meta.push(TargetMeta {
                    connector: connector.clone(),
                    last_source_export: target.last_source_export,
                    source_lease: target.source_lease,
                    import_cache: target.import_cache,
                    gpu_timing: target.gpu_timing,
                    mode: target.mode,
                    format: target.format,
                    color_pipeline: target.color_pipeline,
                    source: target.source,
                    needs_present: target.needs_present,
                    last_mirror_cursor_rect: target.last_mirror_cursor_rect,
                    upright: target.upright,
                });
                canvases.push(target.canvas);
                surfaces.push(target.surface);
            }
        }
        Self {
            meta,
            canvases,
            surfaces,
        }
    }

    pub(super) fn index_of(&self, connector: &str) -> Option<usize> {
        self.meta
            .iter()
            .position(|entry| entry.connector == connector)
    }

    pub(super) fn return_to(
        self,
        targets: &mut std::collections::BTreeMap<String, OutputTarget>,
        permanently_failed: &std::collections::BTreeSet<String>,
    ) {
        for ((meta, canvas), surface) in self.meta.into_iter().zip(self.canvases).zip(self.surfaces)
        {
            if permanently_failed.contains(&meta.connector) {
                continue;
            }
            targets.insert(
                meta.connector,
                OutputTarget {
                    last_source_export: meta.last_source_export,
                    source_lease: meta.source_lease,
                    import_cache: meta.import_cache,
                    gpu_timing: meta.gpu_timing,
                    canvas,
                    surface,
                    mode: meta.mode,
                    format: meta.format,
                    color_pipeline: meta.color_pipeline,
                    source: meta.source,
                    needs_present: meta.needs_present,
                    last_mirror_cursor_rect: meta.last_mirror_cursor_rect,
                    upright: meta.upright,
                },
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TargetCommitFailure {
    CursorFallback,
    ReconfiguredOrInactive,
    TransientBusy,
    Permanent,
}

pub(super) fn classify_target_commit_error(error: &HostError) -> TargetCommitFailure {
    match error {
        HostError::Drm(DrmError::CursorFallback) => TargetCommitFailure::CursorFallback,
        HostError::Drm(DrmError::Inactive | DrmError::Reconfigured) => {
            TargetCommitFailure::ReconfiguredOrInactive
        }
        HostError::Drm(DrmError::Busy | DrmError::FlipTimeout) => {
            TargetCommitFailure::TransientBusy
        }
        _ => TargetCommitFailure::Permanent,
    }
}

/// Planned render work for one non-pending presentation group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GroupRenderPlan {
    pub(super) sources: Vec<(String, FrameDamage)>,
    pub(super) mirrors: Vec<String>,
}

/// Decide which outputs inside one presentation group actually need to render
/// and flip this frame.
///
/// An untouched peer source in a multi-source group is simply omitted rather
/// than treated as a failure. Mirrors render whenever their source renders,
/// when they owe an initial presentation, or when a hardware-cursor change
/// dirties the mirror (`mirror_cursor_dirty`). When the source already retains
/// its last presented frame (`source_has_retained_export`), a cursor-only
/// mirror update runs without forcing the source to re-render (ADR-0250,
/// `[INV-ARCH-160]`).
pub(super) fn plan_group_render(
    group_outputs: &[String],
    outputs: &[tessera_desktop::output::OutputInfo],
    mut source_damage: impl FnMut(&tessera_desktop::output::OutputInfo) -> Option<FrameDamage>,
    mirror_needs_present: impl Fn(&str) -> bool,
    mirror_cursor_dirty: bool,
    source_has_retained_export: impl Fn(&str) -> bool,
) -> GroupRenderPlan {
    let mut mirror_pull_sources = std::collections::BTreeSet::new();
    let mut cursor_or_init_mirrors = std::collections::BTreeSet::new();
    for connector in group_outputs {
        if let Some(output) = outputs.iter().find(|o| o.connector == *connector)
            && let Some(source) = output.role.mirror_source()
        {
            let needs_init = mirror_needs_present(connector);
            if needs_init || mirror_cursor_dirty {
                cursor_or_init_mirrors.insert(connector.clone());
                if needs_init || !source_has_retained_export(source) {
                    mirror_pull_sources.insert(source.to_owned());
                }
            }
        }
    }

    let mut sources = Vec::new();
    let mut rendered_sources = std::collections::BTreeSet::new();
    for connector in group_outputs {
        let Some(output) = outputs.iter().find(|o| o.connector == *connector) else {
            continue;
        };
        if output.role.is_mirror() {
            continue;
        }
        let dmg = match source_damage(output) {
            Some(dmg) => Some(dmg),
            None if mirror_pull_sources.contains(connector) => Some(FrameDamage::Full),
            None => None,
        };
        if let Some(dmg) = dmg {
            rendered_sources.insert(connector.clone());
            sources.push((connector.clone(), dmg));
        }
    }

    let mut mirrors = Vec::new();
    for connector in group_outputs {
        let Some(output) = outputs.iter().find(|o| o.connector == *connector) else {
            continue;
        };
        if let Some(source) = output.role.mirror_source()
            && (rendered_sources.contains(source) || cursor_or_init_mirrors.contains(connector))
        {
            mirrors.push(connector.clone());
        }
    }

    GroupRenderPlan { sources, mirrors }
}
