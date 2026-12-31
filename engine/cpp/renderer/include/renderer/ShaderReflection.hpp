#ifndef COREVERSE_RENDERER_RENDERER_SHADERREFLECTION_HPP
#define COREVERSE_RENDERER_RENDERER_SHADERREFLECTION_HPP

#include <cstdint>
#include <expected>
#include <string>
#include <string_view>
#include <vector>

#include "renderer/ParameterLayout.hpp"
#include "renderer/RenderError.hpp"

namespace renderer {

/// One member of a uniform/push-constant struct as the shader compiler laid it out.
struct StructField {
    std::string name;
    std::uint32_t offset = 0; ///< Byte offset from the start of the struct.
    std::uint32_t size = 0;   ///< Size in bytes of the member itself (no trailing padding).
};

/// The memory layout of a struct that lives in a uniform buffer or in the push constant block.
/// This is what a C++ mirror struct has to match; see tests/cpp/parameter_layout_test.cpp, which
/// compares it against `offsetof`/`sizeof` of the real structs.
struct StructLayout {
    std::string name;
    std::uint32_t size = 0; ///< Size in bytes of the whole struct as declared (the uniform buffer range to bind).
    std::vector<StructField> fields;

    /// The member called `name`, or nullptr.
    [[nodiscard]] const StructField* FindField(std::string_view fieldName) const noexcept;
};

/// What one Slang `ParameterBlock<T>` global turned into.
struct ParameterBlockReflection {
    std::string name;           ///< The shader variable ("frame").
    std::uint32_t set = 0;      ///< Descriptor set index; the position GraphicsPipelineDesc::parameterLayouts expects.
    ParameterLayoutDesc layout; ///< Every binding of the set, ordered by binding number.

    /// Ordinary (non-resource) members of `T` are packed by Slang into one implicit uniform
    /// buffer. False if `T` has only resources (a texture + sampler "material").
    bool hasUniformData = false;
    std::uint32_t uniformBinding = 0; ///< The binding of that implicit uniform buffer (in `layout`).
    StructLayout uniformData;         ///< Its layout; only meaningful when hasUniformData.
};

/// The result of parsing Slang's `-reflection-json` output for one shader module.
struct ShaderReflection {
    /// All parameter blocks, ordered by set. The sets are not required to be dense, but a
    /// pipeline needs one layout per set from 0 to the highest one it uses.
    std::vector<ParameterBlockReflection> blocks;

    bool hasPushConstants = false;
    StructLayout pushConstants; ///< Only meaningful when hasPushConstants.

    /// The block called `name` / bound at `set`, or nullptr.
    [[nodiscard]] const ParameterBlockReflection* FindBlock(std::string_view blockName) const noexcept;
    [[nodiscard]] const ParameterBlockReflection* FindBlockBySet(std::uint32_t set) const noexcept;
};

/// Parses Slang reflection JSON (`slangc ... -reflection-json file`, which the shader generator also
/// embeds for the built-in shaders, see BuiltinShaders.hpp) into the structures above.
///
/// Only what the renderer binds is understood: `ParameterBlock<T>` globals whose members are plain
/// data, `Texture2D` and `SamplerState`, plus one `[[vk::push_constant]]` block. Anything else - a
/// loose global resource outside a ParameterBlock, arrays of resources, other resource kinds - is
/// an error that names the offending parameter, not something to guess about. Returns
/// RenderErrorCode::InitializationFailed with a description for malformed or unsupported input.
[[nodiscard]] std::expected<ShaderReflection, RenderError> ParseShaderReflection(std::string_view json);

} // namespace renderer

#endif // COREVERSE_RENDERER_RENDERER_SHADERREFLECTION_HPP
