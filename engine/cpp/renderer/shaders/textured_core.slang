// Built-in "textured mesh" shader: the renderer's reference user of Slang ParameterBlocks. Position
// + UV in, one texture lookup out, lit by nothing - it exists to prove the descriptor model end to
// end (see renderer/ParameterBlock.hpp and renderer/BindlessTable.hpp):
//
//   set 0  ParameterBlock<FrameParams>  camera matrix + tint (a uniform buffer; the renderer
//                                       writes it into a per-frame uniform ring)
//   set 1  ParameterBlock<Material>     what the material needs to find its albedo texture (see
//                                       material_interface.slang: the texture itself, or indices)
//   push   ObjectPush                   the model matrix (changes per draw)
//
// plus, in the bindless variant only, set 2 = the global texture/sampler tables.
//
// This file is the shared half. It declares `Material` as an *extern* type; the variant modules
// (material_bound.slang, material_bindless.slang) export the implementation, and the generator
// links this module with one of them to produce `textured_mesh` and `textured_mesh_bindless`.
//
// Every ParameterBlock becomes its own Vulkan descriptor set, so the renderer binds a block with
// one call and rebinds only the sets that changed. Binding numbers inside a set are assigned by
// Slang (ordinary data first, then resources in declaration order); the renderer never hard-codes
// them - it reads them from the reflection JSON the module is compiled to
// (<name>.reflection.json, see shaders/generate_builtin_shaders.py).
//
// Matrices are column-major (-matrix-layout-column-major), exactly like cv-math, so
// `mul(M, v)` is GLSL's `M * v`.

import material_interface;

struct FrameParams
{
    float4x4 viewProjection;
    float4 tint;
};

extern struct Material : IAlbedoSource;

struct ObjectPush
{
    float4x4 model;
};

ParameterBlock<FrameParams> frame;
ParameterBlock<Material> material;
[[vk::push_constant]] ConstantBuffer<ObjectPush> object;

struct VertexInput
{
    [[vk::location(0)]] float3 position : POSITION;
    [[vk::location(1)]] float2 uv : TEXCOORD0;
};

struct VertexOutput
{
    float4 position : SV_Position;
    [[vk::location(0)]] float2 uv : TEXCOORD0;
};

struct FragmentOutput
{
    [[vk::location(0)]] float4 color : SV_Target;
};

[shader("vertex")]
VertexOutput vertexMain(VertexInput input)
{
    VertexOutput output;
    float4 world = mul(object.model, float4(input.position, 1.0));
    output.position = mul(frame.viewProjection, world);
    output.uv = input.uv;
    return output;
}

[shader("fragment")]
FragmentOutput fragmentMain(VertexOutput input)
{
    FragmentOutput output;
    output.color = material.sampleAlbedo(input.uv) * frame.tint;
    return output;
}
