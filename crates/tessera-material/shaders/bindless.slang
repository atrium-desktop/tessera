/*
 * bindless.slang — Tessera material bindless descriptor helpers built on
 * Optics' published `<optics/gfx/shader_abi.h>` contract (Optics ADR-0210).
 *
 * Define `TESSERA_MATERIAL_STORAGE_RGBA16F` before including for the linear
 * 16F storage-image pipeline variant; otherwise `rgba8` is declared.
 */

#ifndef TESSERA_MATERIAL_BINDLESS_SLANG
#define TESSERA_MATERIAL_BINDLESS_SLANG

#include "optics/gfx/shader_abi.h"

[[vk::binding(OPTICS_GFX_SHADER_BINDING_SAMPLED_IMAGE, 0)]]
Texture2D<float4> bindless_sampled[];
#ifdef TESSERA_MATERIAL_STORAGE_RGBA16F
[[vk::binding(OPTICS_GFX_SHADER_BINDING_STORAGE_IMAGE, 0)]] [[vk::image_format("rgba16f")]]
RWTexture2D<float4> bindless_storage[];
#else
[[vk::binding(OPTICS_GFX_SHADER_BINDING_STORAGE_IMAGE, 0)]] [[vk::image_format("rgba8")]]
RWTexture2D<float4> bindless_storage[];
#endif
[[vk::binding(OPTICS_GFX_SHADER_BINDING_SAMPLER, 0)]]
SamplerState bindless_samplers[];

uint32_t bindless_slot(uint32_t handle)
{
    return handle & OPTICS_GFX_SHADER_SLOT_MASK;
}

float4 bindless_sample_level(uint32_t image_handle, uint32_t sampler_handle,
                             float2 uv, float lod)
{
    return bindless_sampled[bindless_slot(image_handle)]
        .SampleLevel(bindless_samplers[bindless_slot(sampler_handle)], uv, lod);
}

void bindless_store(uint32_t image_handle, int2 pixel, float4 value)
{
    bindless_storage[NonUniformResourceIndex(bindless_slot(image_handle))][pixel] = value;
}

#endif /* TESSERA_MATERIAL_BINDLESS_SLANG */
