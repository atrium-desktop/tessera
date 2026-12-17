/*
 * Minimalist cool-white perimeter glow for active Workspace Agent Interaction
 * Domains (ADR-0315).
 */

#include "material_frame.h"
#include "material_observe.h"
#include <tessera/material/workspace_glow.h>

#include <optics/gfx/compute.h>
#include <optics/gfx/profile.h>
#include <optics/gfx/vulkan.h>

/* Generated push block and module descriptor (optics-sc, ADR-0197). */
#include "workspace_glow.comp.shader.h"

#include <math.h>
#include <stdatomic.h>
#include <stddef.h>
#include <stdint.h>

typedef struct workspace_glow_slot {
    tessera_material__slab horiz;
    tessera_material__slab vert;
} workspace_glow_slot;

struct tessera_material_workspace_glow_filter {
    atomic_uint ref_count;
    optics_gfx_device *device;
    tessera_material__pipeline pipeline;
    workspace_glow_slot slots[OPTICS_GFX_MAX_FRAMES_IN_FLIGHT];
};

typedef struct workspace_glow_strip {
    uint32_t region_x;
    uint32_t region_y;
    uint32_t region_width;
    uint32_t region_height;
    uint32_t dst_x;
    uint32_t dst_y;
} workspace_glow_strip;

typedef struct workspace_glow_plan {
    tessera_material_workspace_glow_filter *filter;
    optics_gfx_image *output;
    uint32_t output_width;
    uint32_t output_height;
    uint32_t band_px;
    float corner_radius;
    float time_s;
    float intensity;
    float pulse;
    uint32_t reduced_motion;
    workspace_glow_strip strips[2];
    uint32_t strip_count;
} workspace_glow_plan;

optics_gfx_result
tessera_material_workspace_glow_filter_create(optics_gfx_device *device,
                                              tessera_material_workspace_glow_filter **out) {
    if (!device || !out)
        return OPTICS_GFX_ERROR_INVALID_ARGUMENT;
    *out = nullptr;
    tessera_material_workspace_glow_filter *filter = nullptr;
    if (optics_gfx_device_alloc(device,
                                &(optics_gfx_device_alloc_opts){
                                    .type = OPTICS_GFX_TYPE_DEVICE_ALLOC_OPTS,
                                    .bytes = sizeof(*filter),
                                    .owner = TESSERA_MATERIAL_OBSERVE_OWNER,
                                    .kind = TESSERA_MATERIAL_OBSERVE_KIND_WORKSPACE_GLOW,
                                    .scope = OPTICS_GFX_SCOPE_DEVICE,
                                },
                                (void **)&filter) != OPTICS_GFX_OK)
        return OPTICS_GFX_ERROR_OUT_OF_MEMORY;
    atomic_init(&filter->ref_count, 1u);
    filter->device = optics_gfx_device_retain(device);
    *out = filter;
    return OPTICS_GFX_OK;
}

tessera_material_workspace_glow_filter *
tessera_material_workspace_glow_filter_retain(tessera_material_workspace_glow_filter *filter) {
    if (filter)
        atomic_fetch_add_explicit(&filter->ref_count, 1u, memory_order_relaxed);
    return filter;
}

void tessera_material_workspace_glow_filter_release(
    tessera_material_workspace_glow_filter *filter) {
    if (!filter)
        return;
    if (atomic_fetch_sub_explicit(&filter->ref_count, 1u, memory_order_acq_rel) != 1u)
        return;
    optics_gfx_device *device = filter->device;
    for (uint32_t i = 0; i < OPTICS_GFX_MAX_FRAMES_IN_FLIGHT; ++i) {
        tessera_material__slab_release(&filter->slots[i].horiz);
        tessera_material__slab_release(&filter->slots[i].vert);
    }
    tessera_material__pipeline_release(&filter->pipeline);
    optics_gfx_device_free(device, &(optics_gfx_device_free_opts){
                                       .type = OPTICS_GFX_TYPE_DEVICE_FREE_OPTS,
                                       .ptr = filter,
                                       .owner = TESSERA_MATERIAL_OBSERVE_OWNER,
                                       .kind = TESSERA_MATERIAL_OBSERVE_KIND_WORKSPACE_GLOW,
                                       .scope = OPTICS_GFX_SCOPE_DEVICE,
                                   });
    optics_gfx_device_release(device);
}

static void workspace_glow_plan_record(void *params, VkCommandBuffer cmd) {
    const workspace_glow_plan *p = (const workspace_glow_plan *)params;
    VkImage out_vk = optics_gfx_image_vk_image(p->output);
    uint32_t out_handle = optics_gfx_image_bindless_storage_handle(p->output);

    tessera_material__barrier_reuse_to_compute_write(cmd, out_vk);

    for (uint32_t i = 0; i < p->strip_count; ++i) {
        const workspace_glow_strip *s = &p->strips[i];
        if (s->region_width == 0u || s->region_height == 0u)
            continue;
        workspace_glow_comp_push pc = {
            .output_handle = out_handle,
            .output_width = p->output_width,
            .output_height = p->output_height,
            .region_x = s->region_x,
            .region_y = s->region_y,
            .region_width = s->region_width,
            .region_height = s->region_height,
            .dst_x = s->dst_x,
            .dst_y = s->dst_y,
            .band_px = (float)p->band_px,
            .corner_radius = p->corner_radius,
            .time_s = p->time_s,
            .intensity = p->intensity,
            .pulse = p->pulse,
            .reduced_motion = p->reduced_motion,
            ._pad = 0.0f,
        };
        optics_gfx_compute_dispatch(
            &(optics_gfx_compute_dispatch_opts){.cmd = cmd,
                                                .pipeline = p->filter->pipeline.pipeline,
                                                .push_constants = &pc,
                                                .push_bytes = sizeof(pc),
                                                .group_x = tessera_material_groups(s->region_width),
                                                .group_y =
                                                    tessera_material_groups(s->region_height),
                                                .group_z = 1});
    }

    tessera_material__barrier_compute_write_to_read(cmd, out_vk);
}

static void register_slab_pass(optics_gfx_frame *frame, const char *label,
                               const workspace_glow_plan *plan) {
    tessera_material_deferred_pass pass = TESSERA_MATERIAL_DEFERRED_PASS_INIT;
    pass.output = plan->output;
    pass.label = label;
    pass.module = plan->filter->pipeline.module;

    optics_gfx_deferred_token *token = nullptr;
    optics_gfx_result r = tessera_material_deferred_register(
        frame, &pass, workspace_glow_plan_record, plan, sizeof(*plan), &token);
    if (r != OPTICS_GFX_OK) {
        workspace_glow_plan_record((void *)plan, optics_gfx_frame_vk_command_buffer(frame));
        token = nullptr;
    }
    (void)tessera_material_deferred_require(frame, token);
}

optics_gfx_result
tessera_material_workspace_glow_filter_apply(
    tessera_material_workspace_glow_filter *filter,
    const tessera_material_workspace_glow_apply_opts *opts) {
    if (!filter || !opts || !opts->frame || !opts->desc || !opts->out)
        return OPTICS_GFX_ERROR_INVALID_ARGUMENT;
    optics_gfx_frame *frame = opts->frame;
    const tessera_material_workspace_glow_desc *desc = opts->desc;
    tessera_material_workspace_glow_output *out = opts->out;
    if (desc->type != TESSERA_MATERIAL_TYPE_WORKSPACE_GLOW_DESC)
        return OPTICS_GFX_ERROR_INVALID_ARGUMENT;
    if (desc->output_width == 0u || desc->output_height == 0u)
        return OPTICS_GFX_ERROR_INVALID_ARGUMENT;

    *out = (tessera_material_workspace_glow_output){};
    if (optics_gfx_frame_get_state(frame) != OPTICS_GFX_FRAME_STATE_RECORDING ||
        optics_gfx_frame_has_active_pass(frame))
        return OPTICS_GFX_ERROR_INVALID_STATE;

    OPTICS_GFX_PROFILE_ZONE(z_glow, "material.workspace_glow.apply");

    uint32_t min_side = desc->output_width < desc->output_height ? desc->output_width
                                                                 : desc->output_height;
    uint32_t max_band = min_side / 2u;
    if (max_band == 0u)
        max_band = 1u;
    uint32_t band = desc->band_px == 0u ? 36u : desc->band_px;
    if (band > max_band)
        band = max_band;
    uint32_t inner_h = desc->output_height > 2u * band ? desc->output_height - 2u * band : 0u;

    optics_gfx_result r = tessera_material__pipeline_ensure(
        filter->device, &filter->pipeline,
        &(tessera_material__pipeline_opts){
            .shader = TESSERA_MATERIAL__SHADER_WORKSPACE_GLOW,
            .is16f = false,
        });
    if (r != OPTICS_GFX_OK) {
        OPTICS_GFX_PROFILE_ZONE_END(z_glow);
        return r;
    }

    workspace_glow_slot *slot = &filter->slots[optics_gfx_frame_index(frame)];
    bool recreated = false;
    r = tessera_material__slab_ensure(filter->device, &slot->horiz,
                                      &(tessera_material__slab_opts){
                                          .input = nullptr,
                                          .footprint_width = desc->output_width,
                                          .footprint_height = 2u * band,
                                      },
                                      &recreated);
    if (r != OPTICS_GFX_OK) {
        OPTICS_GFX_PROFILE_ZONE_END(z_glow);
        return r;
    }

    if (inner_h > 0u) {
        r = tessera_material__slab_ensure(filter->device, &slot->vert,
                                          &(tessera_material__slab_opts){
                                              .input = nullptr,
                                              .footprint_width = 2u * band,
                                              .footprint_height = inner_h,
                                          },
                                          &recreated);
        if (r != OPTICS_GFX_OK) {
            OPTICS_GFX_PROFILE_ZONE_END(z_glow);
            return r;
        }
    }

    float intensity = fminf(fmaxf(isfinite(desc->intensity) ? desc->intensity : 0.0f, 0.0f), 1.0f);
    float pulse = fminf(fmaxf(isfinite(desc->pulse) ? desc->pulse : 0.0f, 0.0f), 1.0f);
    float corner_radius =
        isfinite(desc->corner_radius) && desc->corner_radius >= 0.0f ? desc->corner_radius : 0.0f;
    float time_s = isfinite(desc->time_s) ? desc->time_s : 0.0f;

    workspace_glow_plan horiz_plan = {
        .filter = filter,
        .output = slot->horiz.image,
        .output_width = desc->output_width,
        .output_height = desc->output_height,
        .band_px = band,
        .corner_radius = corner_radius,
        .time_s = time_s,
        .intensity = intensity,
        .pulse = pulse,
        .reduced_motion = desc->reduced_motion ? 1u : 0u,
        .strips =
            {
                {
                    .region_x = 0u,
                    .region_y = 0u,
                    .region_width = desc->output_width,
                    .region_height = band,
                    .dst_x = 0u,
                    .dst_y = 0u,
                },
                {
                    .region_x = 0u,
                    .region_y = desc->output_height - band,
                    .region_width = desc->output_width,
                    .region_height = band,
                    .dst_x = 0u,
                    .dst_y = band,
                },
            },
        .strip_count = 2u,
    };
    register_slab_pass(frame, "material.workspace_glow.horiz", &horiz_plan);

    if (inner_h > 0u) {
        workspace_glow_plan vert_plan = {
            .filter = filter,
            .output = slot->vert.image,
            .output_width = desc->output_width,
            .output_height = desc->output_height,
            .band_px = band,
            .corner_radius = corner_radius,
            .time_s = time_s,
            .intensity = intensity,
            .pulse = pulse,
            .reduced_motion = desc->reduced_motion ? 1u : 0u,
            .strips =
                {
                    {
                        .region_x = 0u,
                        .region_y = band,
                        .region_width = band,
                        .region_height = inner_h,
                        .dst_x = 0u,
                        .dst_y = 0u,
                    },
                    {
                        .region_x = desc->output_width - band,
                        .region_y = band,
                        .region_width = band,
                        .region_height = inner_h,
                        .dst_x = band,
                        .dst_y = 0u,
                    },
                },
            .strip_count = 2u,
        };
        register_slab_pass(frame, "material.workspace_glow.vert", &vert_plan);
    }

    *out = (tessera_material_workspace_glow_output){
        .horiz = slot->horiz.image,
        .vert = inner_h > 0u ? slot->vert.image : nullptr,
        .output_width = desc->output_width,
        .output_height = desc->output_height,
        .band_px = band,
        .inner_height = inner_h,
    };

    OPTICS_GFX_PROFILE_ZONE_END(z_glow);
    return OPTICS_GFX_OK;
}
