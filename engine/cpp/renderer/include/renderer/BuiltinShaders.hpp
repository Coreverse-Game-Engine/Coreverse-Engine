#pragma once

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
    {0, VertexFormat::Float3, 0},
    {1, VertexFormat::Float3, 12},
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
    {0, VertexFormat::Float3, 0},
    {1, VertexFormat::Float2, 12},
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

/// Binding numbers of the textured mesh shader's material block (set 1), as Slang assigned them.
/// Code that has the reflection should look them up by name instead; these exist for code that
/// builds a layout by hand, and the layout test keeps them honest.
inline constexpr std::uint32_t kTexturedMeshFrameSet = 0;
inline constexpr std::uint32_t kTexturedMeshMaterialSet = 1;

} // namespace renderer
