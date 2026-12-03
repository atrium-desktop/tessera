// storage_clear.comp.slang
// Region-limited transparent clear for persistent material outputs (ADR-0069, ADR-0156).

#ifdef TESSERA_MATERIAL_STORAGE_RGBA16F
#define OPTICS_GFX_BINDLESS_STORAGE_RGBA16F
#endif
#include "optics/gfx/shaders/optics_gfx_bindless.slang"

struct StorageClearPush {
    uint output_handle;
    uint width;
    uint height;
    uint origin_x;
    uint origin_y;
    uint region_width;
    uint region_height;
};
[[vk::push_constant]] StorageClearPush pc;

[numthreads(16, 16, 1)]
void main(uint3 dispatchThreadID : SV_DispatchThreadID)
{
    uint2 local = dispatchThreadID.xy;
    if (local.x >= pc.region_width || local.y >= pc.region_height) return;
    uint2 pixel = local + uint2(pc.origin_x, pc.origin_y);
    if (pixel.x >= pc.width || pixel.y >= pc.height) return;
    optics_gfx_bindless_store(pc.output_handle, int2(pixel), float4(0.0));
}
