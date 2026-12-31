#include "renderer/ShaderReflection.hpp"

#include <algorithm>
#include <utility>

#include "Json.hpp"

namespace renderer {

namespace {

std::unexpected<RenderError> Error(std::string detail)
{
    return std::unexpected(
        RenderError{.code = RenderErrorCode::InitializationFailed, .detail = "shader reflection: " + std::move(detail)}
    );
}

/// The `kind == uniform` size entry of a type's "sizes" list (the type's size in bytes), or 0.
std::uint32_t UniformSizeOf(const json::Value& type) noexcept
{
    const json::Value* sizes = type.Find("sizes");
    if (sizes == nullptr || !sizes->IsArray()) {
        return 0;
    }
    for (const json::Value& entry : sizes->array) {
        const json::Value* kind = entry.Find("kind");
        const json::Value* value = entry.Find("value");
        if (kind != nullptr && value != nullptr && kind->StringOr() == "uniform") {
            return value->Uint32Or(0);
        }
    }
    return 0;
}

/// Slang reports a binding either as one object ("binding") or, when a variable occupies several
/// kinds of slot, as a list ("bindings"). Calls `visit` for every entry.
template <typename Visit> void ForEachBinding(const json::Value& layout, const Visit& visit)
{
    if (const json::Value* single = layout.Find("binding"); single != nullptr && single->IsObject()) {
        visit(*single);
    }
    if (const json::Value* list = layout.Find("bindings"); list != nullptr && list->IsArray()) {
        for (const json::Value& entry : list->array) {
            visit(entry);
        }
    }
}

/// Reads the members of a struct type that sit in uniform memory into `out`.
void ReadUniformFields(const json::Value& structType, StructLayout& out)
{
    out.name =
        std::string(structType.Find("name") != nullptr ? structType.Find("name")->StringOr() : std::string_view{});
    out.size = UniformSizeOf(structType);
    const json::Value* fields = structType.Find("fields");
    if (fields == nullptr || !fields->IsArray()) {
        return;
    }
    for (const json::Value& field : fields->array) {
        const json::Value* binding = field.Find("binding");
        if (binding == nullptr || binding->Find("kind") == nullptr || binding->Find("kind")->StringOr() != "uniform") {
            continue;
        }
        StructField entry;
        entry.name = std::string(field.Find("name") != nullptr ? field.Find("name")->StringOr() : std::string_view{});
        entry.offset = binding->Find("offset") != nullptr ? binding->Find("offset")->Uint32Or(0) : 0;
        entry.size = binding->Find("size") != nullptr ? binding->Find("size")->Uint32Or(0) : 0;
        out.fields.push_back(std::move(entry));
    }
}

/// The element struct of a `parameterBlock` / `constantBuffer` type, or nullptr if it is not a struct.
const json::Value* ElementStruct(const json::Value& type)
{
    const json::Value* element = type.Find("elementType");
    if (element == nullptr || element->Find("kind") == nullptr || element->Find("kind")->StringOr() != "struct") {
        return nullptr;
    }
    return element;
}

// TODO: split this function
// NOLINTNEXTLINE(readability-function-cognitive-complexity)
std::expected<ParameterBlockReflection, RenderError> ReadParameterBlock(const json::Value& parameter, std::string name)
{
    const json::Value* binding = parameter.Find("binding");
    const json::Value* bindingKind = binding != nullptr ? binding->Find("kind") : nullptr;
    if (bindingKind == nullptr || bindingKind->StringOr() != "subElementRegisterSpace") {
        return Error("parameter block '" + name + "' has no descriptor set (register space) assigned");
    }

    const json::Value& type = *parameter.Find("type");
    const json::Value* element = ElementStruct(type);
    if (element == nullptr) {
        return Error("ParameterBlock '" + name + "' must wrap a struct");
    }

    ParameterBlockReflection block;
    block.set = binding->Find("index") != nullptr ? binding->Find("index")->Uint32Or(0) : 0;
    block.name = std::move(name);
    ReadUniformFields(*element, block.uniformData);

    // The implicit uniform buffer for the ordinary data members is the container's own slot.
    if (const json::Value* container = type.Find("containerVarLayout"); container != nullptr) {
        ForEachBinding(*container, [&](const json::Value& entry) {
            const json::Value* kind = entry.Find("kind");
            if (kind != nullptr && kind->StringOr() == "descriptorTableSlot") {
                block.hasUniformData = true;
                block.uniformBinding = entry.Find("index") != nullptr ? entry.Find("index")->Uint32Or(0) : 0;
            }
        });
    }
    if (!block.uniformData.fields.empty() && !block.hasUniformData) {
        return Error("ParameterBlock '" + block.name + "' has data members but no uniform buffer binding");
    }
    if (block.hasUniformData) {
        block.layout.bindings.push_back(
            DescriptorBindingDesc{
                .binding = block.uniformBinding,
                .type = DescriptorType::UniformBuffer,
                // empty stage mask is intended
                // NOLINTNEXTLINE(bugprone-invalid-enum-default-initialization)
                .stages = {},
                .name = block.name,
            }
        );
        // DescriptorBindingDesc's default stages are what we want; keep the explicit initializer readable.
        block.layout.bindings.back().stages = ShaderStages::Vertex | ShaderStages::Fragment;
    }

    const json::Value* fields = element->Find("fields");
    if (fields != nullptr && fields->IsArray()) {
        for (const json::Value& field : fields->array) {
            const json::Value* fieldBinding = field.Find("binding");
            const json::Value* fieldBindingKind = fieldBinding != nullptr ? fieldBinding->Find("kind") : nullptr;
            if (fieldBindingKind == nullptr || fieldBindingKind->StringOr() == "uniform") {
                continue;
            }
            const std::string fieldName(field.Find("name") != nullptr ? field.Find("name")->StringOr() : "");
            const std::string where = "'" + block.name + "." + fieldName + "'";
            if (fieldBindingKind->StringOr() != "descriptorTableSlot") {
                return Error(
                    where + " uses an unsupported binding kind '" + std::string(fieldBindingKind->StringOr()) + "'"
                );
            }
            const json::Value* fieldType = field.Find("type");
            std::string_view typeKind =
                fieldType != nullptr && fieldType->Find("kind") != nullptr ? fieldType->Find("kind")->StringOr() : "";

            DescriptorBindingDesc entry;
            entry.name = block.name + "." + fieldName;
            entry.binding = fieldBinding->Find("index") != nullptr ? fieldBinding->Find("index")->Uint32Or(0) : 0;
            // `Texture2D textures[16]` / `Texture2D textures[]`: an array reports its element count (0 =
            // unsized) and the kind of its element; the rest is judged on the element.
            if (typeKind == "array") {
                const json::Value* elementCount = fieldType->Find("elementCount");
                const json::Value* elementType = fieldType->Find("elementType");
                if (elementCount == nullptr || !elementCount->IsNumber() || elementType == nullptr) {
                    return Error(where + " is an array whose size or element type is not described");
                }
                entry.count = elementCount->Uint32Or(0);
                fieldType = elementType;
                typeKind = fieldType->Find("kind") != nullptr ? fieldType->Find("kind")->StringOr() : "";
                if (typeKind == "constantBuffer") {
                    return Error(where + " is an array of constant buffers, which the renderer cannot bind");
                }
            }
            if (typeKind == "samplerState") {
                entry.type = DescriptorType::Sampler;
            } else if (typeKind == "constantBuffer") {
                entry.type = DescriptorType::UniformBuffer;
            } else if (typeKind == "resource") {
                const json::Value* shape = fieldType->Find("baseShape");
                const json::Value* access = fieldType->Find("access");
                if (shape == nullptr || shape->StringOr() != "texture2D" ||
                    (access != nullptr && access->StringOr() != "read")) {
                    return Error(
                        where + " is a resource kind the renderer cannot bind (only Texture2D and SamplerState)"
                    );
                }
                entry.type = DescriptorType::SampledImage;
            } else {
                return Error(where + " has a type the renderer cannot bind as a descriptor");
            }
            block.layout.bindings.push_back(std::move(entry));
        }
    }

    std::ranges::sort(block.layout.bindings, {}, &DescriptorBindingDesc::binding);
    for (std::size_t i = 1; i < block.layout.bindings.size(); ++i) {
        if (block.layout.bindings[i].binding == block.layout.bindings[i - 1].binding) {
            return Error(
                "ParameterBlock '" + block.name + "' has two resources on binding " +
                std::to_string(block.layout.bindings[i].binding)
            );
        }
    }
    return block;
}

} // namespace

const StructField* StructLayout::FindField(std::string_view fieldName) const noexcept
{
    if (const auto it = std::ranges::find_if(fields, [&](const auto& field) { return field.name == fieldName; });
        it != std::ranges::end(fields)) {
        return &*it;
    }
    return nullptr;
}

const ParameterBlockReflection* ShaderReflection::FindBlock(std::string_view blockName) const noexcept
{
    if (const auto it = std::ranges::find_if(blocks, [&](const auto& block) { return block.name == blockName; });
        it != std::ranges::end(blocks)) {
        return &*it;
    }
    return nullptr;
}

const ParameterBlockReflection* ShaderReflection::FindBlockBySet(std::uint32_t set) const noexcept
{
    if (const auto it = std::ranges::find_if(blocks, [&](const auto& block) { return block.set == set; });
        it != std::ranges::end(blocks)) {
        return &*it;
    }
    return nullptr;
}

// TODO: split this function
// NOLINTNEXTLINE(readability-function-cognitive-complexity)
std::expected<ShaderReflection, RenderError> ParseShaderReflection(std::string_view jsonText)
{
    auto document = json::Parse(jsonText);
    if (!document) {
        return Error(document.error());
    }
    const json::Value* parameters = document->Find("parameters");
    if (parameters == nullptr || !parameters->IsArray()) {
        return Error("no \"parameters\" array (is this Slang's -reflection-json output?)");
    }

    ShaderReflection result;
    for (const json::Value& parameter : parameters->array) {
        const json::Value* nameValue = parameter.Find("name");
        const json::Value* type = parameter.Find("type");
        const json::Value* binding = parameter.Find("binding");
        if (nameValue == nullptr || type == nullptr || binding == nullptr || !nameValue->IsString()) {
            return Error("a parameter lacks its name, type or binding");
        }
        std::string name(nameValue->string);
        const std::string_view typeKind = type->Find("kind") != nullptr ? type->Find("kind")->StringOr() : "";
        const std::string_view bindingKind = binding->Find("kind") != nullptr ? binding->Find("kind")->StringOr() : "";

        if (typeKind == "parameterBlock") {
            auto block = ReadParameterBlock(parameter, std::move(name));
            if (!block) {
                return std::unexpected(std::move(block.error()));
            }
            if (result.FindBlockBySet(block->set) != nullptr) {
                return Error("two ParameterBlocks share descriptor set " + std::to_string(block->set));
            }
            result.blocks.push_back(std::move(*block));
        } else if (bindingKind == "pushConstantBuffer") {
            const json::Value* element = ElementStruct(*type);
            if (element == nullptr) {
                return Error("push constant block '" + name + "' must be a struct");
            }
            if (result.hasPushConstants) {
                return Error("more than one push constant block");
            }
            result.hasPushConstants = true;
            ReadUniformFields(*element, result.pushConstants);
        } else {
            return Error(
                "parameter '" + name + "' is a global resource outside a ParameterBlock; wrap it in ParameterBlock<T>"
            );
        }
    }
    std::ranges::sort(result.blocks, {}, &ParameterBlockReflection::set);
    return result;
}

} // namespace renderer
