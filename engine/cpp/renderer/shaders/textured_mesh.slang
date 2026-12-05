// Built-in "textured mesh" shader: the first user of Slang ParameterBlocks. Position + UV in,
// one texture lookup out, lit by nothing - it exists to prove the descriptor model end to end
// (see renderer/ParameterBlock.hpp and docs/src/rendering.md):
//
//   set 0  ParameterBlock<FrameParams>  camera matrix + tint (a uniform buffer; the renderer
//                                       writes it into a per-frame uniform ring)
//   set 1  ParameterBlock<Material>     albedo texture + sampler (changes per material)
//   push   ObjectPush                   the model matrix (changes per draw)
//
// Every ParameterBlock becomes its own Vulkan descriptor set, so the renderer binds a block
// with one call and rebinds only the sets that changed. Binding numbers inside a set are
// assigned by Slang (ordinary data first, then resources in declaration order); the renderer
// never hard-codes them - it reads them from the reflection JSON this file is compiled to
// (textured_mesh.reflection.json, see shaders/generate_builtin_shaders.py).
//
// Matrices are column-major (-matrix-layout-column-major), exactly like cv-math, so
// `mul(M, v)` is GLSL's `M * v`.

struct FrameParams
{
    float4x4 viewProjection;
    float4 tint;
};

struct Material
{
    Texture2D albedoTexture;
    SamplerState albedoSampler;
};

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
    output.color = material.albedoTexture.Sample(material.albedoSampler, input.uv) * frame.tint;
    return output;
}
