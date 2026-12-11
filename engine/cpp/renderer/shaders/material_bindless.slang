// Material variant "bindless" (renderer milestone M6): the material's ParameterBlock (set 1) holds
// only two indices; the Texture2Ds and SamplerStates live in the global tables of one big
// update-after-bind descriptor set (set 2, BindlessTable on the C++ side). Registering a texture in
// the table hands out an index, nothing is rebound per material.
//
// The table's shape, as the renderer reads it from the reflection:
//   * samplers: a fixed array (kBindlessSamplerCapacity in BuiltinShaders.hpp mirrors the 16 below),
//   * textures: an unsized array - its length is chosen when the BindlessTable is created.
// An unsized array has to be the last member of its struct, which is why the samplers are the
// fixed-size ones.
//
// NonUniformResourceIndex is required: neighbouring pixels of one draw may read different indices
// once a mesh is drawn with several materials. See material_interface.slang.
import material_interface;

struct BindlessTables
{
    SamplerState samplers[16];
    Texture2D textures[];
};

ParameterBlock<BindlessTables> bindless;

export struct Material : IAlbedoSource
{
    uint albedoTexture; // index into bindless.textures
    uint albedoSampler; // index into bindless.samplers

    float4 sampleAlbedo(float2 uv)
    {
        return bindless.textures[NonUniformResourceIndex(albedoTexture)]
            .Sample(bindless.samplers[NonUniformResourceIndex(albedoSampler)], uv);
    }
};
