// Renderer M5 proof, part 1 - what needs no GPU: Slang reflection -> descriptor layouts.
//
//   * the built-in textured mesh shader's reflection (the JSON the shader generator embeds) is
//     parsed into the two ParameterBlocks (set 0 = frame uniform buffer, set 1 = texture + sampler)
//     and the push constant block the shader declares;
//   * the offsets and sizes the shader compiler computed for the uniform struct and the push
//     constants equal `offsetof`/`sizeof` of the C++ structs that mirror them (the same pattern as
//     math_layout_test for cv-math), so a change on either side fails here instead of drawing garbage;
//   * a block that mixes data and resources gets the implicit uniform buffer on its own binding and
//     the resources behind it (Slang numbers them; the renderer never hard-codes binding numbers);
//   * unsupported or malformed reflection is rejected with a message naming the problem;
//   * ParameterLayoutDesc compatibility ignores names and order but not type, stage, binding,
//     descriptor count or the update-after-bind setting;
//   * (M6) the bindless variant's reflection: set 1 is a uniform buffer mirrored by
//     TexturedMeshBindlessMaterial, set 2 holds a fixed sampler array (kBindlessSamplerCapacity) and an
//     unsized texture array (count 0), array reflection that cannot be bound is rejected, and the
//     bound and bindless variants of the shader agree on everything they share (frame block, push
//     constants) - they are the same shading code.

#include <cstddef>
#include <cstdio>
#include <gtest/gtest.h>
#include <string>
#include <string_view>

#include "cv-test/Check.hpp"
#include "renderer/BuiltinShaders.hpp"
#include "renderer/ParameterLayout.hpp"
#include "renderer/ShaderReflection.hpp"

namespace {

using cv_test::Check;

/// printf-style text for a failure message.
template <typename... Args> std::string cv_test_format(const char* format, Args... args)
{
    const int size = std::snprintf(nullptr, 0, format, args...);
    std::string text(size > 0 ? static_cast<std::size_t>(size) + 1 : 1, '\0');
    std::snprintf(text.data(), text.size(), format, args...);
    text.pop_back();
    return text;
}

/// Reflection of `struct Mixed { float4 a; Texture2D t; SamplerState s; float4 b; }` as
/// ParameterBlock<Mixed> plus a mat4 push constant, pruned like the embedded copies are.
constexpr std::string_view kMixedReflection =
    R"json({"parameters":[{"binding":{"index":0,"kind":"subElementRegisterSpace"},"name":"mixed","type":{"containerVarLayout":{"bindings":[{"index":0,"kind":"descriptorTableSlot"},{"index":0,"kind":"subElementRegisterSpace"}]},"elementType":{"fields":[{"binding":{"elementStride":4,"kind":"uniform","offset":0,"size":16},"name":"a","type":{"elementCount":4,"elementType":{"kind":"scalar","scalarType":"float32"},"kind":"vector","sizes":[{"alignment":16,"kind":"uniform","value":16}]}},{"binding":{"index":1,"kind":"descriptorTableSlot"},"name":"t","type":{"baseShape":"texture2D","kind":"resource","resultType":{"elementCount":4,"elementType":{"kind":"scalar","scalarType":"float32"},"kind":"vector"},"sizes":[{"kind":"descriptorTableSlot","value":1}]}},{"binding":{"index":2,"kind":"descriptorTableSlot"},"name":"s","type":{"kind":"samplerState","sizes":[{"kind":"descriptorTableSlot","value":1}]}},{"binding":{"elementStride":4,"kind":"uniform","offset":16,"size":16},"name":"b","type":{"elementCount":4,"elementType":{"kind":"scalar","scalarType":"float32"},"kind":"vector","sizes":[{"alignment":16,"kind":"uniform","value":16}]}}],"kind":"struct","name":"Mixed","sizes":[{"kind":"descriptorTableSlot","value":2},{"alignment":16,"kind":"uniform","value":32}]},"kind":"parameterBlock","sizes":[{"kind":"subElementRegisterSpace","value":1}]}},{"binding":{"index":0,"kind":"pushConstantBuffer"},"name":"pc","type":{"containerVarLayout":{"binding":{"index":0,"kind":"pushConstantBuffer"}},"elementType":{"fields":[{"binding":{"elementStride":0,"kind":"uniform","offset":0,"size":64},"name":"m","type":{"columnCount":4,"elementType":{"kind":"scalar","scalarType":"float32"},"kind":"matrix","rowCount":4,"sizes":[{"alignment":16,"kind":"uniform","value":64}]}}],"kind":"struct","name":"PC","sizes":[{"alignment":16,"kind":"uniform","value":64}]},"kind":"constantBuffer","sizes":[{"kind":"pushConstantBuffer","value":1}]}}],"version":"1.1"})json";

/// True if parsing `json` fails and the message contains `needle`.
bool Rejects(std::string_view json, std::string_view needle, const char* what)
{
    const auto parsed = renderer::ParseShaderReflection(json);
    if (parsed) {
        ADD_FAILURE() << cv_test_format("FAIL: %s was accepted\n", what);
        return false;
    }
    if (!parsed.error().detail.contains(needle)) {
        ADD_FAILURE() << cv_test_format(
            "FAIL: %s: message '%s' does not mention '%s'\n",
            what,
            parsed.error().detail.c_str(),
            std::string(needle).c_str()
        );
        return false;
    }
    return true;
}

void TestTexturedMeshReflection()
{
    const auto parsed =
        renderer::ParseShaderReflection(renderer::FindBuiltinReflection(renderer::kTexturedMeshShaderName));
    if (!parsed) {
        ADD_FAILURE() << cv_test_format(
            "FAIL: built-in textured_mesh reflection does not parse: %s\n", parsed.error().detail.c_str()
        );
        return;
    }
    const renderer::ShaderReflection& reflection = *parsed;
    Check(reflection.blocks.size() == 2, "textured_mesh has two parameter blocks");
    if (reflection.blocks.size() != 2) {
        return;
    }

    const renderer::ParameterBlockReflection* frame = reflection.FindBlock("frame");
    const renderer::ParameterBlockReflection* material = reflection.FindBlock("material");
    Check(frame != nullptr && material != nullptr, "blocks 'frame' and 'material' exist");
    if (frame == nullptr || material == nullptr) {
        return;
    }
    Check(
        frame == reflection.FindBlockBySet(renderer::kTexturedMeshFrameSet), "frame is bound at kTexturedMeshFrameSet"
    );
    Check(
        material == reflection.FindBlockBySet(renderer::kTexturedMeshMaterialSet),
        "material is bound at kTexturedMeshMaterialSet"
    );
    Check(reflection.blocks[0].set == 0 && reflection.blocks[1].set == 1, "blocks are ordered by set");

    // set 0: one uniform buffer, mirrored by TexturedMeshFrameParams.
    Check(frame->hasUniformData, "frame has an implicit uniform buffer");
    Check(frame->layout.bindings.size() == 1, "frame has exactly one binding");
    Check(
        !frame->layout.bindings.empty() && frame->layout.bindings[0].type == renderer::DescriptorType::UniformBuffer &&
            frame->layout.bindings[0].binding == frame->uniformBinding,
        "frame's only binding is the uniform buffer"
    );
    Check(
        frame->uniformData.size == sizeof(renderer::TexturedMeshFrameParams),
        "FrameParams size equals sizeof(TexturedMeshFrameParams)"
    );
    const renderer::StructField* viewProjection = frame->uniformData.FindField("viewProjection");
    const renderer::StructField* tint = frame->uniformData.FindField("tint");
    Check(viewProjection != nullptr && tint != nullptr, "FrameParams has viewProjection and tint");
    if (viewProjection != nullptr && tint != nullptr) {
        Check(
            viewProjection->offset == offsetof(renderer::TexturedMeshFrameParams, viewProjection) &&
                viewProjection->size == sizeof(renderer::TexturedMeshFrameParams::viewProjection),
            "viewProjection offset/size match the C++ struct"
        );
        Check(
            tint->offset == offsetof(renderer::TexturedMeshFrameParams, tint) &&
                tint->size == sizeof(renderer::TexturedMeshFrameParams::tint),
            "tint offset/size match the C++ struct"
        );
    }
    Check(frame->uniformData.fields.size() == 2, "FrameParams has exactly two members");

    // set 1: a texture and a sampler, no ordinary data.
    Check(!material->hasUniformData, "material has no uniform buffer");
    Check(material->layout.bindings.size() == 2, "material has texture + sampler");
    if (material->layout.bindings.size() == 2) {
        Check(
            material->layout.bindings[0].type == renderer::DescriptorType::SampledImage,
            "material binding 0 is the texture"
        );
        Check(
            material->layout.bindings[1].type == renderer::DescriptorType::Sampler, "material binding 1 is the sampler"
        );
        Check(
            material->layout.bindings[0].name == "material.albedoTexture", "texture binding is named after its member"
        );
    }

    // push constants: the model matrix.
    Check(reflection.hasPushConstants, "textured_mesh has push constants");
    Check(
        reflection.pushConstants.size == renderer::kTexturedMeshPushConstantSize,
        "push constant size matches kTexturedMeshPushConstantSize"
    );
    const renderer::StructField* model = reflection.pushConstants.FindField("model");
    Check(model != nullptr && model->offset == 0 && model->size == 64, "push constant 'model' is a mat4 at offset 0");
}

void TestBoundVariantHasNoArrays()
{
    const auto parsed =
        renderer::ParseShaderReflection(renderer::FindBuiltinReflection(renderer::kTexturedMeshShaderName));
    if (!parsed) {
        return; // reported by TestTexturedMeshReflection()
    }
    for (const renderer::ParameterBlockReflection& block : parsed->blocks) {
        for (const renderer::DescriptorBindingDesc& binding : block.layout.bindings) {
            Check(binding.count == 1, "every binding of the bound variant is a plain (count 1) descriptor");
        }
        Check(!block.layout.updateAfterBind, "reflection never asks for update-after-bind by itself");
    }
}

void TestBindlessVariantReflection()
{
    const auto bound =
        renderer::ParseShaderReflection(renderer::FindBuiltinReflection(renderer::kTexturedMeshShaderName));
    const auto bindless =
        renderer::ParseShaderReflection(renderer::FindBuiltinReflection(renderer::kTexturedMeshBindlessShaderName));
    if (!bound || !bindless) {
        ADD_FAILURE() << cv_test_format("FAIL: a built-in textured mesh reflection does not parse\n");
        return;
    }
    Check(bindless->blocks.size() == 3, "the bindless variant has three parameter blocks");
    const renderer::ParameterBlockReflection* frame = bindless->FindBlockBySet(renderer::kTexturedMeshFrameSet);
    const renderer::ParameterBlockReflection* material = bindless->FindBlockBySet(renderer::kTexturedMeshMaterialSet);
    const renderer::ParameterBlockReflection* tables =
        bindless->FindBlockBySet(renderer::kTexturedMeshBindlessTableSet);
    Check(frame != nullptr && material != nullptr && tables != nullptr, "sets 0, 1 and 2 exist");
    if (frame == nullptr || material == nullptr || tables == nullptr) {
        return;
    }
    Check(
        tables->name == "bindless" && material->name == "material" && frame->name == "frame",
        "the blocks keep their shader names"
    );

    // The shading code is shared: the frame block and the push constants are the bound variant's.
    const renderer::ParameterBlockReflection* boundFrame = bound->FindBlockBySet(renderer::kTexturedMeshFrameSet);
    Check(
        boundFrame != nullptr && frame->layout.IsCompatibleWith(boundFrame->layout),
        "the frame block is identical in both variants"
    );
    Check(
        boundFrame != nullptr && frame->uniformData.size == boundFrame->uniformData.size &&
            frame->uniformData.size == sizeof(renderer::TexturedMeshFrameParams),
        "the frame uniform struct is identical in both variants"
    );
    Check(
        bindless->hasPushConstants && bindless->pushConstants.size == renderer::kTexturedMeshPushConstantSize,
        "the push constants are the bound variant's"
    );

    // set 1: two indices, mirrored by TexturedMeshBindlessMaterial.
    Check(
        material->hasUniformData && material->layout.bindings.size() == 1, "the bindless material is one uniform buffer"
    );
    Check(
        material->uniformData.size == sizeof(renderer::TexturedMeshBindlessMaterial),
        "its size equals sizeof(TexturedMeshBindlessMaterial)"
    );
    const renderer::StructField* albedoTexture = material->uniformData.FindField("albedoTexture");
    const renderer::StructField* albedoSampler = material->uniformData.FindField("albedoSampler");
    Check(albedoTexture != nullptr && albedoSampler != nullptr, "the material has albedoTexture and albedoSampler");
    if (albedoTexture != nullptr && albedoSampler != nullptr) {
        Check(
            albedoTexture->offset == offsetof(renderer::TexturedMeshBindlessMaterial, albedoTexture) &&
                albedoTexture->size == sizeof(std::uint32_t),
            "albedoTexture offset/size match the C++ struct"
        );
        Check(
            albedoSampler->offset == offsetof(renderer::TexturedMeshBindlessMaterial, albedoSampler) &&
                albedoSampler->size == sizeof(std::uint32_t),
            "albedoSampler offset/size match the C++ struct"
        );
    }

    // set 2: a fixed sampler array and an unsized texture array, no ordinary data.
    Check(!tables->hasUniformData && tables->layout.bindings.size() == 2, "the table block is two descriptor arrays");
    const renderer::DescriptorBindingDesc* samplers = nullptr;
    const renderer::DescriptorBindingDesc* textures = nullptr;
    for (const renderer::DescriptorBindingDesc& binding : tables->layout.bindings) {
        (binding.type == renderer::DescriptorType::Sampler ? samplers : textures) = &binding;
    }
    Check(samplers != nullptr && samplers->type == renderer::DescriptorType::Sampler, "the table has a sampler array");
    Check(
        textures != nullptr && textures->type == renderer::DescriptorType::SampledImage, "the table has a texture array"
    );
    if (samplers != nullptr && textures != nullptr) {
        Check(
            samplers->count == renderer::kBindlessSamplerCapacity, "the sampler array is kBindlessSamplerCapacity long"
        );
        Check(textures->count == 0, "the texture array is unsized (count 0)");
        Check(samplers->binding != textures->binding, "the arrays sit on different bindings");
        Check(
            samplers->name == "bindless.samplers" && textures->name == "bindless.textures",
            "the array bindings are named after their members"
        );
    }
}

void TestColoredMeshReflection()
{
    const auto parsed =
        renderer::ParseShaderReflection(renderer::FindBuiltinReflection(renderer::kColoredMeshShaderName));
    Check(static_cast<bool>(parsed), "built-in colored_mesh reflection parses");
    if (!parsed) {
        return;
    }
    Check(parsed->blocks.empty(), "colored_mesh uses no descriptor sets");
    Check(
        parsed->hasPushConstants && parsed->pushConstants.size == renderer::kColoredMeshPushConstantSize,
        "colored_mesh push constants are one mat4"
    );
    Check(renderer::FindBuiltinReflection("no_such_shader").empty(), "an unknown shader has no built-in reflection");
}

void TestMixedBlock()
{
    const auto parsed = renderer::ParseShaderReflection(kMixedReflection);
    if (!parsed) {
        ADD_FAILURE() << cv_test_format("FAIL: mixed reflection does not parse: %s\n", parsed.error().detail.c_str());
        return;
    }
    Check(parsed->blocks.size() == 1 && parsed->blocks[0].name == "mixed", "one block called 'mixed'");
    if (parsed->blocks.size() != 1) {
        return;
    }
    const renderer::ParameterBlockReflection& block = parsed->blocks[0];
    // Slang puts the implicit uniform buffer first and numbers the resources behind it.
    Check(block.hasUniformData && block.uniformBinding == 0, "the data members share the uniform buffer at binding 0");
    Check(block.layout.bindings.size() == 3, "uniform buffer + texture + sampler");
    if (block.layout.bindings.size() == 3) {
        Check(
            block.layout.bindings[0].type == renderer::DescriptorType::UniformBuffer &&
                block.layout.bindings[0].binding == 0,
            "binding 0 = uniform buffer"
        );
        Check(
            block.layout.bindings[1].type == renderer::DescriptorType::SampledImage &&
                block.layout.bindings[1].binding == 1,
            "binding 1 = texture"
        );
        Check(
            block.layout.bindings[2].type == renderer::DescriptorType::Sampler && block.layout.bindings[2].binding == 2,
            "binding 2 = sampler"
        );
    }
    // Two float4 members around the resources: both live in the uniform buffer, 16 bytes apart.
    const renderer::StructField* a = block.uniformData.FindField("a");
    const renderer::StructField* b = block.uniformData.FindField("b");
    Check(
        a != nullptr && b != nullptr && a->offset == 0 && b->offset == 16 && block.uniformData.size == 32,
        "uniform data layout of Mixed is a@0, b@16, 32 bytes"
    );
    Check(parsed->hasPushConstants && parsed->pushConstants.size == 64, "mixed has a 64-byte push constant block");
}

void TestRejections()
{
    Rejects("", "byte", "empty input");
    Rejects("{", "byte", "truncated JSON");
    Rejects("[]", "parameters", "a JSON array instead of an object");
    Rejects(R"json({"parameters":3})json", "parameters", "'parameters' that is not an array");
    Rejects(R"json({"parameters":[{"name":"x"}]})json", "lacks", "a parameter without type and binding");
    Rejects(
        R"json({"parameters":[{"name":"tex","type":{"kind":"resource","baseShape":"texture2D"},"binding":{"kind":"descriptorTableSlot","index":0}}]})json",
        "outside a ParameterBlock",
        "a loose global texture"
    );
    Rejects(
        R"json({"parameters":[{"name":"b","binding":{"kind":"subElementRegisterSpace","index":0},"type":{"kind":"parameterBlock","elementType":{"kind":"scalar"}}}]})json",
        "must wrap a struct",
        "a ParameterBlock around a non-struct"
    );
    // A Texture3D inside a block is a resource kind the renderer cannot bind.
    Rejects(
        R"json({"parameters":[{"name":"b","binding":{"kind":"subElementRegisterSpace","index":0},"type":{"kind":"parameterBlock","containerVarLayout":{"bindings":[{"kind":"subElementRegisterSpace"}]},"elementType":{"kind":"struct","fields":[{"name":"vol","binding":{"kind":"descriptorTableSlot","index":0},"type":{"kind":"resource","baseShape":"texture3D"}}]}}}]})json",
        "b.vol",
        "a Texture3D member"
    );
    // The same set twice.
    Rejects(
        R"json({"parameters":[
            {"name":"a","binding":{"kind":"subElementRegisterSpace","index":0},"type":{"kind":"parameterBlock","elementType":{"kind":"struct","fields":[]}}},
            {"name":"b","binding":{"kind":"subElementRegisterSpace","index":0},"type":{"kind":"parameterBlock","elementType":{"kind":"struct","fields":[]}}}]})json",
        "share descriptor set",
        "two blocks on one set"
    );
    // Arrays (M6): only arrays of samplers / Texture2D are descriptor arrays.
    constexpr std::string_view kArrayPrefix =
        R"json({"parameters":[{"name":"b","binding":{"kind":"subElementRegisterSpace","index":0},"type":{"kind":"parameterBlock","containerVarLayout":{"bindings":[{"kind":"subElementRegisterSpace"}]},"elementType":{"kind":"struct","fields":[{"name":"arr","binding":{"kind":"descriptorTableSlot","index":0},"type":)json";
    constexpr std::string_view kArraySuffix = R"json(}]}}}]})json";
    Rejects(
        std::string(kArrayPrefix) +
            R"json({"kind":"array","elementCount":4,"elementType":{"kind":"constantBuffer"}})json" +
            std::string(kArraySuffix),
        "array of constant buffers",
        "an array of constant buffers"
    );
    Rejects(
        std::string(kArrayPrefix) +
            R"json({"kind":"array","elementCount":4,"elementType":{"kind":"resource","baseShape":"texture3D"}})json" +
            std::string(kArraySuffix),
        "b.arr",
        "an array of Texture3D"
    );
    Rejects(
        std::string(kArrayPrefix) + R"json({"kind":"array","elementType":{"kind":"samplerState"}})json" +
            std::string(kArraySuffix),
        "not described",
        "an array without an element count"
    );
    {
        const auto ok = renderer::ParseShaderReflection(
            std::string(kArrayPrefix) +
            R"json({"kind":"array","elementCount":0,"elementType":{"kind":"resource","baseShape":"texture2D"}})json" +
            std::string(kArraySuffix)
        );
        Check(
            ok && ok->blocks.size() == 1 && ok->blocks[0].layout.bindings.size() == 1 &&
                ok->blocks[0].layout.bindings[0].count == 0,
            "an unsized Texture2D array parses to count 0"
        );
    }
    // JSON details: nesting limit and a stray comma.
    Rejects(std::string(200, '['), "deeply", "excessive nesting");
    Rejects(R"json({"parameters":[],})json", "key", "a trailing comma");
    // Valid but empty reflection is fine: no blocks, no push constants.
    const auto empty = renderer::ParseShaderReflection(R"json({"parameters":[]})json");
    Check(
        empty && empty->blocks.empty() && !empty->hasPushConstants, "reflection without parameters parses to nothing"
    );
}

void TestCompatibility()
{
    using renderer::DescriptorBindingDesc;
    using renderer::DescriptorType;
    using renderer::ShaderStages;

    renderer::ParameterLayoutDesc a;
    a.bindings = {
        DescriptorBindingDesc{
            .binding = 0,
            .type = DescriptorType::UniformBuffer,
            .stages = ShaderStages::Vertex | ShaderStages::Fragment,
            .name = "a",
        },
        DescriptorBindingDesc{
            .binding = 1,
            .type = DescriptorType::SampledImage,
            .stages = ShaderStages::Fragment,
            .name = "b",
        },
    };
    renderer::ParameterLayoutDesc renamedAndReordered;
    renamedAndReordered.bindings = {a.bindings[1], a.bindings[0]};
    renamedAndReordered.bindings[0].name = "other";
    Check(
        a.IsCompatibleWith(renamedAndReordered) && renamedAndReordered.IsCompatibleWith(a),
        "names and order do not matter"
    );

    renderer::ParameterLayoutDesc otherType = a;
    otherType.bindings[1].type = DescriptorType::Sampler;
    Check(!a.IsCompatibleWith(otherType), "a different descriptor type is incompatible");
    renderer::ParameterLayoutDesc otherStage = a;
    otherStage.bindings[1].stages = ShaderStages::Vertex;
    Check(!a.IsCompatibleWith(otherStage), "different stages are incompatible");
    renderer::ParameterLayoutDesc otherBinding = a;
    otherBinding.bindings[1].binding = 5;
    Check(!a.IsCompatibleWith(otherBinding), "a different binding number is incompatible");
    renderer::ParameterLayoutDesc shorter = a;
    shorter.bindings.pop_back();
    Check(!a.IsCompatibleWith(shorter) && !shorter.IsCompatibleWith(a), "a different binding count is incompatible");
    Check(a.Find(1) != nullptr && a.Find(2) == nullptr, "Find() looks bindings up by number");

    renderer::ParameterLayoutDesc otherCount = a;
    otherCount.bindings[1].count = 4;
    Check(!a.IsCompatibleWith(otherCount), "a different descriptor count is incompatible");
    renderer::ParameterLayoutDesc otherFlag = a;
    otherFlag.updateAfterBind = true;
    Check(
        !a.IsCompatibleWith(otherFlag) && !otherFlag.IsCompatibleWith(a), "update-after-bind is part of compatibility"
    );
    Check(a.bindings[0].count == 1, "a binding's default count is 1");
}

} // namespace

TEST(ParameterLayout, TexturedMeshReflection)
{
    TestTexturedMeshReflection();
}

TEST(ParameterLayout, BoundVariantHasNoArrays)
{
    TestBoundVariantHasNoArrays();
}

TEST(ParameterLayout, BindlessVariantReflection)
{
    TestBindlessVariantReflection();
}

TEST(ParameterLayout, ColoredMeshReflection)
{
    TestColoredMeshReflection();
}

TEST(ParameterLayout, MixedBlock)
{
    TestMixedBlock();
}

TEST(ParameterLayout, Rejections)
{
    TestRejections();
}

TEST(ParameterLayout, Compatibility)
{
    TestCompatibility();
}
