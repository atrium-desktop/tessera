// frosted.comp.slang
// Classic non-distorting frosted glass material shader (ADR-0063, ADR-0156).

#ifdef TESSERA_MATERIAL_STORAGE_RGBA16F
#define OPTICS_GFX_BINDLESS_STORAGE_RGBA16F
#endif
#include "optics/gfx/shaders/optics_gfx_bindless.slang"
#include "optics/gfx/shaders/optics_gfx_sdf.slang"

struct FrostedPush {
    uint input_handle;
    uint blurred_handle;
    uint sampler_handle;
    uint output_handle;
    uint width;
    uint height;
    uint origin_x;
    uint origin_y;
    float4 bounds;
    float corner_radius;
    float opacity;
    float saturation;
    float tint_strength;
    float noise_intensity;
    float shadow_alpha;
    float shadow_blur;
    float shadow_offset_y;
    uint tint_color;
    uint group_width;
    uint group_height;
    float slab_origin_x;
    float slab_origin_y;
    float capture_width;
    float capture_height;
    float curvature;
    float beak_offset;
    float beak_width;
    float beak_height;
    uint beak_side;
};
[[vk::push_constant]] FrostedPush pc;

float3 unpack_rgb(uint c)
{
    return float3(
        float((c >> 16u) & 0xFFu) / 255.0,
        float((c >> 8u) & 0xFFu) / 255.0,
        float(c & 0xFFu) / 255.0
    );
}

float prng_dither(float2 uv)
{
    float n = frac(sin(dot(uv, float2(12.9898, 78.233))) * 43758.5453);
    return (n - 0.5);
}

float4 sample_image(uint handle, float2 uv)
{
    return optics_gfx_bindless_sample_level(
        handle,
        pc.sampler_handle,
        clamp(uv, float2(0.0), float2(1.0)),
        0.0
    );
}

void store_source_over(uint2 pixel, float4 source)
{
    uint handle = NonUniformResourceIndex(optics_gfx_bindless_slot(pc.output_handle));
    float4 destination = optics_gfx_bindless_storage[handle][pixel];
    optics_gfx_bindless_storage[handle][pixel] = source + destination * (1.0 - source.a);
}

float smin_cubic(float a, float b, float k)
{
    if (k <= 0.001f) return min(a, b);
    float h = max(k - abs(a - b), 0.0f) / k;
    return min(a, b) - h * h * h * k * (1.0f / 6.0f);
}

float beak_sdf(float2 p, float4 bounds, uint side, float offset, float height)
{
    float2 half_extent = max(bounds.zw * 0.5, float2(0.001));
    float2 centre = bounds.xy + half_extent;
    float2 uv;
    if (side == 1u) {
        uv = float2(p.x - (centre.x + offset), p.y - (centre.y + half_extent.y));
    } else if (side == 2u) {
        uv = float2(p.x - (centre.x + offset), (centre.y - half_extent.y) - p.y);
    } else if (side == 3u) {
        uv = float2(p.y - (centre.y + offset), (centre.x - half_extent.x) - p.x);
    } else {
        uv = float2(p.y - (centre.y + offset), p.x - (centre.x + half_extent.x));
    }
    float r_tip = height * 0.25f;
    float s = height * 0.92f;
    float reach = s * 1.41421356f - r_tip * 0.41421356f;
    float v_c = height - reach;
    float2 q = float2(uv.x, uv.y - v_c);
    float2 rot = float2(q.x + q.y, -q.x + q.y) * 0.70710678f;
    return optics_gfx_sdf_rrect(rot, float2(s, s), float4(r_tip), 0.0f);
}

float callout_sdf(float2 p, float4 bounds, float requested_radius, float curvature)
{
    float2 half_extent = max(bounds.zw * 0.5, float2(0.001));
    float2 centre = bounds.xy + half_extent;
    float d = optics_gfx_sdf_rrect(p - centre, half_extent, float4(requested_radius), curvature);
    if (pc.beak_side >= 1u && pc.beak_side <= 4u && pc.beak_height > 0.001f) {
        float db = beak_sdf(p, bounds, pc.beak_side, pc.beak_offset, pc.beak_height);
        d = smin_cubic(d, db, pc.beak_height * 0.55f);
    }
    return d;
}

[numthreads(16, 16, 1)]
void main(uint3 dispatchThreadID : SV_DispatchThreadID)
{
    uint2 local = dispatchThreadID.xy;
    if (local.x >= pc.group_width || local.y >= pc.group_height) return;

    uint2 pixel = local + uint2(pc.origin_x, pc.origin_y);
    if (pixel.x >= pc.width || pixel.y >= pc.height) return;

    float2 p = float2(pixel) + float2(0.5) + float2(pc.slab_origin_x, pc.slab_origin_y);
    float2 uv = p / max(float2(pc.capture_width, pc.capture_height), float2(1.0));

    float d = callout_sdf(p, pc.bounds, pc.corner_radius, pc.curvature);

    // Drop shadow computation: solid inside shadow footprint (sd <= 0), Gaussian falloff outside (sd > 0)
    float shadow_cov = 0.0;
    if (pc.shadow_alpha > 0.001 && pc.shadow_blur > 0.0) {
        float2 sp = p - float2(0.0, pc.shadow_offset_y);
        float sd = callout_sdf(sp, pc.bounds, pc.corner_radius, pc.curvature);
        float sigma = max(pc.shadow_blur * 0.5, 0.5);
        shadow_cov = pc.shadow_alpha * (sd <= 0.0 ? 1.0 : exp(-0.5 * (sd * sd) / (sigma * sigma)));
    }

    if (d > 1.5 && shadow_cov <= 0.001) return;

    // Body coverage with 1px smooth antialiasing
    float body_cov = clamp(0.5 - d, 0.0, 1.0) * pc.opacity;

    // Sample blurred backdrop
    float4 blurred = sample_image(pc.blurred_handle, uv);

    // Boost saturation
    float lum = dot(blurred.rgb, float3(0.2126, 0.7152, 0.0722));
    float3 sat_rgb = lerp(float3(lum), blurred.rgb, pc.saturation);

    // Blend tint
    float3 tint = unpack_rgb(pc.tint_color);
    float3 tinted = lerp(sat_rgb, tint, clamp(pc.tint_strength, 0.0, 1.0));

    // Dither against banding
    float grain = prng_dither(float2(pixel)) * pc.noise_intensity;
    float3 body_rgb = clamp(tinted + float3(grain), 0.0, 1.0);

    // Combine body and drop shadow
    float4 body_out = float4(body_rgb * body_cov, body_cov);
    float4 shadow_out = float4(float3(0.0), shadow_cov * (1.0 - body_cov));

    float4 final_color = body_out + shadow_out;
    if (final_color.a > 0.001) {
        store_source_over(pixel, final_color);
    }
}
