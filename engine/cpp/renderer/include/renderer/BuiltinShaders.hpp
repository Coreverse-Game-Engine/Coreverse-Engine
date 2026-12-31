#ifndef COREVERSE_RENDERER_RENDERER_BUILTINSHADERS_HPP
#define COREVERSE_RENDERER_RENDERER_BUILTINSHADERS_HPP

#include <cstdint>
#include <span>
#include <string_view>

#include "renderer/GraphicsPipeline.hpp"

namespace renderer {

/// The engine's built-in "colored mesh" shader: ONE SPIR-V module (compiled from colored_mesh.slang;
/// the Slang source and the generator script are in engine/cpp/renderer/shaders/) holding a vertex
/// entry point (kColoredMeshVertexEntry) and a fragment entry point (kColoredMeshFragmentEntry).
/// Vertex layout is ColoredVertex, the push constant block is one 4x4 matrix (the MVP, 64 bytes,
/// column-major like cv_math::Mat4). Normally obtained as a ShaderModule through
/// ShaderLoader::Load(kColoredMeshShaderName), which prefers a colored_mesh.spv from the VFS.
[[nodiscard]] std::span<const std::uint32_t> ColoredMeshShader() noexcept;

inline constexpr std::string_view kColoredMeshShaderName = "colored_mesh";
inline constexpr std::string_view kColoredMeshVertexEntry = "vertexMain";
inline constexpr std::string_view kColoredMeshFragmentEntry = "fragmentMain";

/// The built-in shader modules by logical name (the name ShaderLoader::Load() takes, without
/// directory or extension); an empty span if there is none of that name.
[[nodiscard]] std::span<const std::uint32_t> FindBuiltinShader(std::string_view name) noexcept;

/// Vertex for the colored mesh shaders: location 0 = position, location 1 = color.
struct ColoredVertex {
    float position[3];
    float color[3];
};
static_assert(sizeof(ColoredVertex) == 24, "ColoredVertex must be tightly packed");

/// The two attributes of ColoredVertex, for GraphicsPipelineDesc::vertexAttributes.
inline constexpr VertexAttribute kColoredVertexAttributes[] = {
    {.location = 0, .format = VertexFormat::Float3, .offset = 0},
    {.location = 1, .format = VertexFormat::Float3, .offset = 12},
};

/// Push constant size the colored mesh shaders expect (one mat4).
inline constexpr std::uint32_t kColoredMeshPushConstantSize = 64;

/// The built-in "textured mesh" shader (textured_mesh.slang): the renderer's reference user of Slang
/// ParameterBlocks. Same one-module-two-entry-points shape as the colored mesh shader. Its
/// resources, as reflection reports them (FindBuiltinReflection(kTexturedMeshShaderName)):
///  * set 0, `frame`: ParameterBlock<FrameParams> - one uniform buffer holding a
///    TexturedMeshFrameParams (view-projection matrix and a color tint);
///  * set 1, `material`: ParameterBlock<Material> - the albedo texture and its sampler;
///  * push constants: one mat4, the model matrix (kTexturedMeshPushConstantSize).
/// Vertex layout is TexturedVertex.
[[nodiscard]] std::span<const std::uint32_t> TexturedMeshShader() noexcept;

inline constexpr std::string_view kTexturedMeshShaderName = "textured_mesh";
inline constexpr std::string_view kTexturedMeshVertexEntry = "vertexMain";
inline constexpr std::string_view kTexturedMeshFragmentEntry = "fragmentMain";

/// Reflection JSON (what ParseShaderReflection() reads) of the built-in shader called `name`, pruned
/// to the parts the renderer uses; empty if there is none of that name. ShaderLoader::LoadReflection()
/// prefers a `<name>.reflection.json` from the VFS, like ShaderLoader::Load() does for the SPIR-V.
[[nodiscard]] std::string_view FindBuiltinReflection(std::string_view name) noexcept;

/// Vertex for the textured mesh shader: location 0 = position, location 1 = UV.
struct TexturedVertex {
    float position[3];
    float uv[2];
};
static_assert(sizeof(TexturedVertex) == 20, "TexturedVertex must be tightly packed");

inline constexpr VertexAttribute kTexturedVertexAttributes[] = {
    {.location = 0, .format = VertexFormat::Float3, .offset = 0},
    {.location = 1, .format = VertexFormat::Float2, .offset = 12},
};

/// Push constant size of the textured mesh shader (the model matrix).
inline constexpr std::uint32_t kTexturedMeshPushConstantSize = 64;

/// C++ mirror of the textured mesh shader's `FrameParams` uniform struct (set 0). Matrices are
/// column-major like cv_math::Mat4. tests/cpp/parameter_layout_test.cpp checks this struct against
/// the offsets and size in the shader's reflection, so a change on either side fails a test.
struct TexturedMeshFrameParams {
    float viewProjection[16];
    float tint[4];
};
static_assert(sizeof(TexturedMeshFrameParams) == 80, "TexturedMeshFrameParams mirrors a std140 struct");

/// The "bindless" variant of the textured mesh shader (renderer milestone M6): the same shading code
/// (textured_core.slang) linked with material_bindless.slang instead of material_bound.slang. Needs a
/// device with descriptor indexing (RenderDevice::GetBindlessCapabilities().supported); a device
/// without it uses TexturedMeshShader() and draws the same picture. Its descriptor sets, as
/// reflection reports them (FindBuiltinReflection(kTexturedMeshBindlessShaderName)):
///  * set 0, `frame`: identical to the bound variant (TexturedMeshFrameParams);
///  * set 1, `material`: ParameterBlock<Material> - ONE uniform buffer holding a
///    TexturedMeshBindlessMaterial (the texture and sampler indices);
///  * set 2, `bindless`: the global tables - a fixed array of kBindlessSamplerCapacity samplers and an
///    unsized texture array, backed by a BindlessTable (renderer/BindlessTable.hpp);
///  * push constants: one mat4, the model matrix, as in the bound variant.
/// Vertex layout is TexturedVertex, exactly as for TexturedMeshShader().
[[nodiscard]] std::span<const std::uint32_t> TexturedMeshBindlessShader() noexcept;

inline constexpr std::string_view kTexturedMeshBindlessShaderName = "textured_mesh_bindless";
inline constexpr std::string_view kTexturedMeshBindlessVertexEntry = "vertexMain";
inline constexpr std::string_view kTexturedMeshBindlessFragmentEntry = "fragmentMain";

/// The name of the textured mesh shader that fits the device: the bindless variant when `bindless`
/// is set (RenderDevice::GetBindlessCapabilities().supported), the M5 bound variant otherwise.
/// Pipelines built from either have different descriptor sets; see the two variants' comments.
[[nodiscard]] constexpr std::string_view TexturedMeshShaderName(bool bindless) noexcept
{
    return bindless ? kTexturedMeshBindlessShaderName : kTexturedMeshShaderName;
}

/// C++ mirror of the bindless variant's `Material` uniform struct (set 1): indices into the global
/// tables. Hand out the indices with BindlessTable::RegisterTexture()/RegisterSampler() and write
/// them with their handle's `index`. Checked against the shader's reflection by
/// tests/cpp/parameter_layout_test.cpp.
struct alignas(16) TexturedMeshBindlessMaterial {
    std::uint32_t albedoTexture;
    std::uint32_t albedoSampler;
};
// std140 rounds a uniform struct up to 16 bytes, and the shader's block (reflection: 16) is what a
// uniform buffer binding covers, so the mirror is padded to the same size.
static_assert(sizeof(TexturedMeshBindlessMaterial) == 16, "TexturedMeshBindlessMaterial mirrors a std140 struct");

/// Length of the bindless variant's sampler array (`SamplerState samplers[16]` in
/// material_bindless.slang). A BindlessTable built from that shader's reflection has exactly this
/// many sampler slots; the texture array's length is chosen at BindlessTable creation.
inline constexpr std::uint32_t kBindlessSamplerCapacity = 16;

/// Descriptor set of the bindless variant that holds the global tables.
inline constexpr std::uint32_t kTexturedMeshBindlessTableSet = 2;

/// Binding numbers of the textured mesh shader's material block (set 1), as Slang assigned them.
/// Code that has the reflection should look them up by name instead; these exist for code that
/// builds a layout by hand, and the layout test keeps them honest.
inline constexpr std::uint32_t kTexturedMeshFrameSet = 0;
inline constexpr std::uint32_t kTexturedMeshMaterialSet = 1;

} // namespace renderer

#endif // COREVERSE_RENDERER_RENDERER_BUILTINSHADERS_HPP
