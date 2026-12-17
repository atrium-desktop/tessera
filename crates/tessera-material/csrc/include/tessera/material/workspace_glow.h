/*
 * material/workspace_glow.h — minimalist cool-white perimeter glow for active
 * Workspace Agent Interaction Domains (ADR-0315).
 *
 * Evaluates an analytic rounded-rectangle perimeter SDF over four disjoint
 * border strips packed into two compact slabs (horizontal top/bottom and
 * vertical left/right). Interior pixels are never allocated, dispatched, or
 * blended.
 */

#ifndef TESSERA_MATERIAL_WORKSPACE_GLOW_H
#define TESSERA_MATERIAL_WORKSPACE_GLOW_H

#include <tessera/material/types.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct tessera_material_workspace_glow_desc {
    tessera_material_struct_type type; /* TESSERA_MATERIAL_TYPE_WORKSPACE_GLOW_DESC */
    const void *next;
    uint32_t output_width;   /* full physical output width in pixels */
    uint32_t output_height;  /* full physical output height in pixels */
    uint32_t band_px;        /* inward glow strip thickness in physical pixels */
    float corner_radius;     /* rounded screen-corner SDF radius in physical pixels */
    float time_s;            /* monotonic animation phase in seconds */
    float intensity;         /* overall visibility / fade [0, 1] */
    float pulse;             /* transient action boost [0, 1] */
    uint32_t reduced_motion; /* 1 = static steady cool-white glow, 0 = subtle shimmer */
} tessera_material_workspace_glow_desc;

#define TESSERA_MATERIAL_WORKSPACE_GLOW_DESC_INIT                                                   \
    {.type = TESSERA_MATERIAL_TYPE_WORKSPACE_GLOW_DESC,                                             \
     .band_px = 36u,                                                                                \
     .corner_radius = 18.0f,                                                                        \
     .time_s = 0.0f,                                                                                \
     .intensity = 1.0f,                                                                             \
     .pulse = 0.0f,                                                                                 \
     .reduced_motion = 0u}

/* Two compact slabs carrying the four disjoint edge strips.
 *
 * - `horiz`: width >= output_width, height >= 2 * band_px
 *     y in [0, band_px)           -> top edge    (0, 0, output_width, band_px)
 *     y in [band_px, 2 * band_px) -> bottom edge (0, output_height - band_px, output_width, band_px)
 * - `vert`:  width >= 2 * band_px, height >= inner_h (nullptr when inner_h == 0)
 *     x in [0, band_px)           -> left edge   (0, band_px, band_px, inner_h)
 *     x in [band_px, 2 * band_px) -> right edge  (output_width - band_px, band_px, band_px, inner_h)
 */
typedef struct tessera_material_workspace_glow_output {
    optics_gfx_image *horiz;
    optics_gfx_image *vert;
    uint32_t output_width;
    uint32_t output_height;
    uint32_t band_px;
    uint32_t inner_height;
} tessera_material_workspace_glow_output;

typedef struct tessera_material_workspace_glow_filter tessera_material_workspace_glow_filter;

TESSERA_MATERIAL_NODISCARD TESSERA_MATERIAL_API optics_gfx_result
tessera_material_workspace_glow_filter_create(optics_gfx_device *device,
                                              tessera_material_workspace_glow_filter **out);

TESSERA_MATERIAL_NODISCARD TESSERA_MATERIAL_API tessera_material_workspace_glow_filter *
tessera_material_workspace_glow_filter_retain(tessera_material_workspace_glow_filter *filter);

TESSERA_MATERIAL_API void
tessera_material_workspace_glow_filter_release(tessera_material_workspace_glow_filter *filter);

typedef struct tessera_material_workspace_glow_apply_opts {
    optics_gfx_frame *frame;
    const tessera_material_workspace_glow_desc *desc;
    tessera_material_workspace_glow_output *out;
} tessera_material_workspace_glow_apply_opts;

TESSERA_MATERIAL_NODISCARD TESSERA_MATERIAL_API optics_gfx_result
tessera_material_workspace_glow_filter_apply(
    tessera_material_workspace_glow_filter *filter,
    const tessera_material_workspace_glow_apply_opts *opts);

#ifdef __cplusplus
}
#endif

#endif /* TESSERA_MATERIAL_WORKSPACE_GLOW_H */
