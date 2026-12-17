// workspace_glow.comp.slang
// Minimalist cool-white perimeter glow for active Workspace Agent Interaction
// Domains (ADR-0315). Dispatched only over four disjoint border strips
// (top, bottom, left, right) so interior pixels incur zero compute or overdraw.

#ifdef TESSERA_MATERIAL_STORAGE_RGBA16F
#define OPTICS_GFX_BINDLESS_STORAGE_RGBA16F
#endif
#include "optics/gfx/shaders/optics_gfx_bindless.slang"

struct WorkspaceGlowPush {
    uint output_handle;
    uint output_width;
    uint output_height;
    uint region_x;
    uint region_y;
    uint region_width;
    uint region_height;
    uint dst_x;
    uint dst_y;
    float band_px;
    float corner_radius;
    float time_s;
    float intensity;
    float pulse;
    uint reduced_motion;
    float _pad;
};
[[vk::push_constant]] WorkspaceGlowPush pc;

// Interleaved Gradient Noise (Jimenez 2014) for banding-free 8-bit falloff.
float ign(float2 p) {
    float3 magic = float3(0.06711056, 0.00583715, 52.9829189);
    return frac(magic.z * frac(dot(p, magic.xy)));
}

// Signed distance inward from a rounded screen perimeter.
// Returns 0 at the outer rounded edge and increases inward (> 0 inside).
float inward_rrect_distance(float2 p, float2 size, float radius) {
    float2 half_size = size * 0.5;
    float r = min(radius, min(half_size.x, half_size.y));
    float2 q = abs(p - half_size) - (half_size - float2(r, r));
    float outside = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
    return max(0.0, -outside);
}

[numthreads(16, 16, 1)]
void main(uint3 dispatchThreadID : SV_DispatchThreadID)
{
    uint2 local = dispatchThreadID.xy;
    if (local.x >= pc.region_width || local.y >= pc.region_height) return;

    float2 screen_pos = float2(float(pc.region_x + local.x) + 0.5,
                               float(pc.region_y + local.y) + 0.5);
    float2 screen_size = float2(float(pc.output_width), float(pc.output_height));
    int2 dst = int2(int(pc.dst_x + local.x), int(pc.dst_y + local.y));

    float band = max(pc.band_px, 4.0);
    float d = inward_rrect_distance(screen_pos, screen_size, pc.corner_radius);

    // Smoothly window to exact zero at the inner edge of the strip so no hard
    // seam can ever appear where the strip ends.
    float t = saturate(d / band);
    float window = 1.0 - smoothstep(0.68, 1.0, t);

    // Dual-scale cool-white profile:
    //   1. Crisp architectural hairline right on the outer edge.
    //   2. Soft exponential glacier-white inner bloom.
    float core_w = max(1.6, band * 0.065);
    float bloom_w = max(6.0, band * 0.30);
    float rim = exp(-d / core_w);
    float bloom = exp(-d / bloom_w);

    // Perimeter phase for subtle, calm travelling light sheen.
    float2 centered = (screen_pos - screen_size * 0.5) / max(screen_size * 0.5, float2(1.0, 1.0));
    float theta = atan2(centered.y, centered.x);

    float sheen = 1.0;
    float breath = 1.0;
    float rim_glint = 0.0;
    if (pc.reduced_motion == 0u) {
        float speed = 0.85 + pc.pulse * 1.4;
        float w1 = 0.5 + 0.5 * sin(theta * 2.0 - pc.time_s * speed);
        float w2 = 0.5 + 0.5 * sin(theta * 3.0 + pc.time_s * (speed * 0.62) + 1.3);
        sheen = 0.82 + 0.18 * (0.65 * w1 + 0.35 * w2);
        breath = 0.90 + 0.10 * sin(pc.time_s * 1.65);
        rim_glint = 0.18 * pow(w1, 3.0);
    }

    float pulse_boost = 1.0 + pc.pulse * 0.45;
    float energy = (rim * (0.72 + rim_glint) + bloom * 0.46) * sheen * breath * pulse_boost * window;
    float alpha = saturate(energy * pc.intensity);

    // Minimalist cool-white palette: crisp ice-white core transitioning into a
    // subtle glacier-white bloom with a hint of cool blue.
    float3 core_col = float3(0.96, 0.985, 1.00);
    float3 bloom_col = float3(0.80, 0.91, 1.00);
    float core_mix = saturate(rim * 0.85 + pc.pulse * 0.15);
    float3 rgb = lerp(bloom_col, core_col, core_mix);

    // Banding-free IGN dithering on the low-alpha tail.
    float dither = (ign(screen_pos) - 0.5) * (1.0 / 255.0);
    float a = saturate(alpha + dither * step(0.001, alpha));
    // Premultiplied alpha for direct compositing onto Primary.
    optics_gfx_bindless_store(pc.output_handle, dst, float4(rgb * a, a));
}
