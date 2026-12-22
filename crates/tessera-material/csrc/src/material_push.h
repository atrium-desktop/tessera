#ifndef TESSERA_MATERIAL_PUSH_H
#define TESSERA_MATERIAL_PUSH_H

/*
 * material_push.h — host-side push-constant block layouts for Tessera's
 * material compute shaders (Optics ADR-0210 pure SPIR-V boundary).
 *
 * Each struct mirrors the corresponding `[[vk::push_constant]]` block in the
 * Slang shaders under `shaders/` field-for-field and is pinned by
 * `static_assert`s on size and critical alignment boundaries.
 */

#include <optics/gfx/core.h>

#include <stddef.h>
#include <stdint.h>

typedef struct storage_clear_comp_push {
    uint32_t output_handle;
    uint32_t width;
    uint32_t height;
    uint32_t origin_x;
    uint32_t origin_y;
    uint32_t region_width;
    uint32_t region_height;
} storage_clear_comp_push;

static_assert(sizeof(storage_clear_comp_push) == 28, "storage_clear_comp_push size drifted");
static_assert(sizeof(storage_clear_comp_push) <= OPTICS_GFX_PUSH_CONSTANT_BYTES,
              "storage_clear_comp_push exceeds OPTICS_GFX_PUSH_CONSTANT_BYTES");

typedef struct frosted_comp_push {
    uint32_t input_handle;
    uint32_t blurred_handle;
    uint32_t sampler_handle;
    uint32_t output_handle;
    uint32_t width;
    uint32_t height;
    uint32_t origin_x;
    uint32_t origin_y;
    float bounds[4];
    float corner_radius;
    float opacity;
    float saturation;
    float tint_strength;
    float noise_intensity;
    float shadow_alpha;
    float shadow_blur;
    float shadow_offset_y;
    uint32_t tint_color;
    uint32_t group_width;
    uint32_t group_height;
    float slab_origin_x;
    float slab_origin_y;
    float capture_width;
    float capture_height;
    float curvature;
    float beak_offset;
    float beak_width;
    float beak_height;
    uint32_t beak_side;
} frosted_comp_push;

static_assert(offsetof(frosted_comp_push, bounds) == 32,
              "frosted_comp_push.bounds must be 16-aligned");
static_assert(offsetof(frosted_comp_push, beak_side) == 124,
              "frosted_comp_push.beak_side offset drifted");
static_assert(sizeof(frosted_comp_push) == 128, "frosted_comp_push size drifted");
static_assert(sizeof(frosted_comp_push) <= OPTICS_GFX_PUSH_CONSTANT_BYTES,
              "frosted_comp_push exceeds OPTICS_GFX_PUSH_CONSTANT_BYTES");

typedef struct liquid_glass_comp_push {
    uint32_t input_handle;
    uint32_t blurred_handle;
    uint32_t sampler_handle;
    uint32_t output_handle;
    uint32_t width;
    uint32_t height;
    uint32_t origin_x;
    uint32_t origin_y;
    uint32_t region_width;
    uint32_t region_height;
    float slab_origin_x;
    float slab_origin_y;
    float capture_width;
    float capture_height;
    uint64_t bodies;
    uint64_t ids;
    uint32_t id_count;
    float refraction;
    float chromatic_aberration;
    float saturation;
    float brightness;
    float edge_width;
    float rim_light;
    float opacity;
    float size_reference;
    float size_scale_min;
    float tint_strength;
    float frost_strength;
    float policy_curvature;
    float contact_ao;
    float ambient_fresnel;
    float _pad;
} liquid_glass_comp_push;

static_assert(offsetof(liquid_glass_comp_push, bodies) == 56,
              "liquid_glass_comp_push.bodies must be 8-aligned at offset 56");
static_assert(offsetof(liquid_glass_comp_push, ids) == 64,
              "liquid_glass_comp_push.ids must be 8-aligned at offset 64");
static_assert(offsetof(liquid_glass_comp_push, id_count) == 72,
              "liquid_glass_comp_push.id_count offset drifted");
static_assert(offsetof(liquid_glass_comp_push, _pad) == 132,
              "liquid_glass_comp_push._pad offset drifted");
static_assert(sizeof(liquid_glass_comp_push) == 136, "liquid_glass_comp_push size drifted");
static_assert(sizeof(liquid_glass_comp_push) <= OPTICS_GFX_PUSH_CONSTANT_BYTES,
              "liquid_glass_comp_push exceeds OPTICS_GFX_PUSH_CONSTANT_BYTES");

typedef struct backdrop_stats_comp_push {
    uint32_t input_handle;
    uint32_t blurred_handle;
    uint32_t sampler_handle;
    uint32_t width;
    uint32_t height;
    uint32_t rect_x;
    uint32_t rect_y;
    uint32_t rect_width;
    uint32_t rect_height;
    uint32_t group_index;
    uint64_t stats;
} backdrop_stats_comp_push;

static_assert(offsetof(backdrop_stats_comp_push, stats) == 40,
              "backdrop_stats_comp_push.stats must be 8-aligned at offset 40");
static_assert(sizeof(backdrop_stats_comp_push) == 48, "backdrop_stats_comp_push size drifted");
static_assert(sizeof(backdrop_stats_comp_push) <= OPTICS_GFX_PUSH_CONSTANT_BYTES,
              "backdrop_stats_comp_push exceeds OPTICS_GFX_PUSH_CONSTANT_BYTES");

typedef struct workspace_glow_comp_push {
    uint32_t output_handle;
    uint32_t output_width;
    uint32_t output_height;
    uint32_t region_x;
    uint32_t region_y;
    uint32_t region_width;
    uint32_t region_height;
    uint32_t dst_x;
    uint32_t dst_y;
    float band_px;
    float corner_radius;
    float time_s;
    float intensity;
    float pulse;
    uint32_t reduced_motion;
    float _pad;
} workspace_glow_comp_push;

static_assert(offsetof(workspace_glow_comp_push, _pad) == 60,
              "workspace_glow_comp_push._pad offset drifted");
static_assert(sizeof(workspace_glow_comp_push) == 64, "workspace_glow_comp_push size drifted");
static_assert(sizeof(workspace_glow_comp_push) <= OPTICS_GFX_PUSH_CONSTANT_BYTES,
              "workspace_glow_comp_push exceeds OPTICS_GFX_PUSH_CONSTANT_BYTES");

#endif /* TESSERA_MATERIAL_PUSH_H */
