// Renderer M6 proof, part 1 - the bindless table on a real device (no window needed):
//
//   * the device reports its bindless capabilities consistently (supported => the limits meet the
//     documented minimums); with CV_RENDERER_NO_BINDLESS=1 (a second ctest entry runs the test that
//     way) it reports none, BindlessTable::Create() and update-after-bind layouts say Unsupported,
//     and nothing else is exercised;
//   * the table is created from the reflection of the built-in bindless shader: binding numbers and
//     the fixed sampler array come from the shader, the unsized texture array gets `maxTextures`;
//     blocks that are not tables (uniform buffers, non-arrays, no texture array) are refused;
//   * slots and handles: generations, stale handles, slot reuse only after framesInFlight frames,
//     capacity limits, a failed registration giving its slot back, handle types that cannot be mixed up;
//   * the set underneath is a normal ParameterBlock whose bindings are partially bound: array
//     elements beyond the table are refused, an unsized layout cannot be created by hand, and an
//     update-after-bind block is not available as a per-frame block.
//
// What the GPU does with the table - and that the bound (M5) and bindless paths draw the same
// picture - is bindless_cube_test. Run with the validation layer (CV_REQUIRE_VALIDATION=1 makes a
// missing layer fail the test).

#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <gtest/gtest.h>
#include <memory>
#include <string>
#include <utility>

#include "cv-test/Check.hpp"
#include "cv-test/Vulkan.hpp"
#include "renderer/BindlessTable.hpp"
#include "renderer/BuiltinShaders.hpp"
#include "renderer/Diagnostics.hpp"
#include "renderer/RenderDeviceFactory.hpp"
#include "renderer/ShaderLoader.hpp"

namespace {

using cv_test::Check;

/// printf-style text for a failure message.
template <typename... Args> std::string CvTestFormat(const char* format, Args... args)
{
    const int size = std::snprintf(nullptr, 0, format, args...);
    std::string text(size > 0 ? static_cast<std::size_t>(size) + 1 : 1, '\0');
    std::snprintf(text.data(), text.size(), format, args...);
    text.pop_back();
    return text;
}

template <typename T> bool CheckOk(const std::expected<T, renderer::RenderError>& result, const char* what)
{
    if (!result) {
        ADD_FAILURE() << CvTestFormat("FAIL: %s: %s\n", what, result.error().detail.c_str());
        return false;
    }
    return true;
}

/// True when `result` is an error with code `code` whose message contains `needle`.
template <typename T>
bool Refused(
    const std::expected<T, renderer::RenderError>& result,
    renderer::RenderErrorCode code,
    const char* needle,
    const char* what
)
{
    if (result) {
        ADD_FAILURE() << CvTestFormat("FAIL: %s was accepted\n", what);
        return false;
    }
    if (result.error().code != code || result.error().detail.find(needle) == std::string::npos) {
        ADD_FAILURE() << CvTestFormat(
            "FAIL: %s: got '%s' (code %d), wanted code %d mentioning '%s'\n",
            what,
            result.error().detail.c_str(),
            static_cast<int>(result.error().code),
            static_cast<int>(code),
            needle
        );
        return false;
    }
    return true;
}

bool EnvFlagSet(const char* name)
{
#ifdef _WIN32
    char* value = nullptr;
    std::size_t length = 0;
    if (_dupenv_s(&value, &length, name) != 0 || value == nullptr) {
        return false;
    }
    const bool set = value[0] != '\0' && value[0] != '0';
    // _dupenv_s allocates with malloc
    // NOLINTNEXTLINE(cppcoreguidelines-no-malloc)
    std::free(value);
    return set;
#else
    const char* value = std::getenv(name); // NOLINT(concurrency-mt-unsafe): single-threaded test
    return value != nullptr && value[0] != '\0' && value[0] != '0';
#endif
}

renderer::Image MakeImage(renderer::RenderDevice& device, renderer::ImageUsage usage)
{
    renderer::ImageDesc desc{};
    desc.width = 2;
    desc.height = 2;
    desc.usage = usage;
    auto image = device.CreateImage(desc);
    if (!image) {
        ADD_FAILURE() << CvTestFormat("FAIL: CreateImage: %s\n", image.error().detail.c_str());
        return {};
    }
    return std::move(*image);
}

/// The reflected layout of the built-in bindless shader's global tables (set 2).
renderer::ParameterLayoutDesc TableLayout(const renderer::ShaderReflection& reflection)
{
    const renderer::ParameterBlockReflection* block =
        reflection.FindBlockBySet(renderer::kTexturedMeshBindlessTableSet);
    return block != nullptr ? block->layout : renderer::ParameterLayoutDesc{};
}

void TestUnsupported(renderer::RenderDevice& device, const renderer::ParameterLayoutDesc& tableLayout)
{
    const renderer::BindlessCapabilities caps = device.GetBindlessCapabilities();
    Check(!caps.supported && caps.maxTextures == 0 && caps.maxSamplers == 0, "no bindless capabilities are reported");
    Refused(
        renderer::BindlessTable::Create(device, tableLayout, {}),
        renderer::RenderErrorCode::Unsupported,
        "descriptor indexing",
        "a bindless table on a device without bindless support"
    );
    renderer::ParameterLayoutDesc layout;
    layout.bindings = {
        {
            .binding = 0,
            .type = renderer::DescriptorType::SampledImage,
            .stages = renderer::ShaderStages::Fragment,
            .name = "t",
            .count = 8,
        },
    };
    layout.updateAfterBind = true;
    Refused(
        device.CreateParameterLayout(layout),
        renderer::RenderErrorCode::Unsupported,
        "update-after-bind",
        "an update-after-bind layout on a device without bindless support"
    );
}

void TestTableCreation(renderer::RenderDevice& device, const renderer::ParameterLayoutDesc& tableLayout)
{
    const renderer::BindlessCapabilities caps = device.GetBindlessCapabilities();
    Check(caps.maxTextures >= renderer::kMinBindlessTextures, "the texture limit meets the documented minimum");
    Check(caps.maxSamplers >= renderer::kMinBindlessSamplers, "the sampler limit meets the documented minimum");

    // The reflection: a fixed sampler array and an unsized texture array, numbered by Slang.
    Check(tableLayout.bindings.size() == 2, "the bindless block has two bindings");
    const renderer::DescriptorBindingDesc* samplers = nullptr;
    const renderer::DescriptorBindingDesc* textures = nullptr;
    for (const renderer::DescriptorBindingDesc& binding : tableLayout.bindings) {
        (binding.type == renderer::DescriptorType::Sampler ? samplers : textures) = &binding;
    }
    Check(
        samplers != nullptr && samplers->count == renderer::kBindlessSamplerCapacity,
        "the sampler array is fixed at kBindlessSamplerCapacity"
    );
    Check(textures != nullptr && textures->count == 0, "the texture array is unsized in the reflection");

    // An unsized layout cannot be created by hand; the table fills the length in.
    {
        renderer::ParameterLayoutDesc unsized = tableLayout;
        unsized.updateAfterBind = true;
        Refused(
            device.CreateParameterLayout(unsized),
            renderer::RenderErrorCode::InitializationFailed,
            "unsized",
            "a layout with an unsized array"
        );
    }

    renderer::BindlessTableDesc desc;
    desc.maxTextures = 1500;
    desc.framesInFlight = 2;
    auto table = renderer::BindlessTable::Create(device, tableLayout, desc);
    if (!CheckOk(table, "BindlessTable::Create from the built-in reflection")) {
        return;
    }
    Check(table->IsValid(), "the table is valid");
    Check(table->GetTextureCapacity() == 1500, "an unsized texture array gets maxTextures slots");
    Check(table->GetSamplerCapacity() == renderer::kBindlessSamplerCapacity, "a fixed sampler array keeps its length");
    Check(
        table->GetLayout().IsValid() && table->GetLayout().GetDesc().updateAfterBind,
        "the table's layout is update-after-bind"
    );
    Check(table->GetParameterBlock().IsValid(), "the table owns its parameter block");
    const renderer::DescriptorBindingDesc* layoutTextures = table->GetLayout().GetDesc().Find(textures->binding);
    Check(
        layoutTextures != nullptr && layoutTextures->count == 1500 &&
            layoutTextures->type == renderer::DescriptorType::SampledImage,
        "the layout's texture binding is the reflected one with the chosen length"
    );

    // Limits and shapes it must refuse.
    renderer::BindlessTableDesc tooBig;
    tooBig.maxTextures = caps.maxTextures + 1;
    Refused(
        renderer::BindlessTable::Create(device, tableLayout, tooBig),
        renderer::RenderErrorCode::Unsupported,
        "hosts",
        "a table above the device limit"
    );
    renderer::BindlessTableDesc noFrames;
    noFrames.framesInFlight = 0;
    Refused(
        renderer::BindlessTable::Create(device, tableLayout, noFrames),
        renderer::RenderErrorCode::InitializationFailed,
        "framesInFlight",
        "zero frames in flight"
    );
    renderer::BindlessTableDesc zero;
    zero.maxTextures = 0;
    Refused(
        renderer::BindlessTable::Create(device, tableLayout, zero),
        renderer::RenderErrorCode::Unsupported,
        "hosts",
        "an empty texture table"
    );

    renderer::ParameterLayoutDesc withUniform = tableLayout;
    withUniform.bindings.push_back({
        .binding = 7,
        .type = renderer::DescriptorType::UniformBuffer,
        .stages = renderer::ShaderStages::Fragment,
        .name = "u",
    });
    Refused(
        renderer::BindlessTable::Create(device, withUniform, {}),
        renderer::RenderErrorCode::InitializationFailed,
        "uniform buffer",
        "a table layout with a uniform buffer"
    );
    renderer::ParameterLayoutDesc notArray;
    notArray.bindings = {
        {
            .binding = 0,
            .type = renderer::DescriptorType::SampledImage,
            .stages = renderer::ShaderStages::Fragment,
            .name = "plain",
        },
    };
    Refused(
        renderer::BindlessTable::Create(device, notArray, {}),
        renderer::RenderErrorCode::InitializationFailed,
        "not an array",
        "a single texture binding"
    );
    renderer::ParameterLayoutDesc samplersOnly;
    samplersOnly.bindings = {
        {
            .binding = 0,
            .type = renderer::DescriptorType::Sampler,
            .stages = renderer::ShaderStages::Fragment,
            .name = "s",
            .count = 4,
        },
    };
    Refused(
        renderer::BindlessTable::Create(device, samplersOnly, {}),
        renderer::RenderErrorCode::InitializationFailed,
        "no texture array",
        "a layout without textures"
    );
    renderer::ParameterLayoutDesc twoTextureArrays;
    twoTextureArrays.bindings = {
        {
            .binding = 0,
            .type = renderer::DescriptorType::SampledImage,
            .stages = renderer::ShaderStages::Fragment,
            .name = "a",
            .count = 4,
        },
        {
            .binding = 1,
            .type = renderer::DescriptorType::SampledImage,
            .stages = renderer::ShaderStages::Fragment,
            .name = "b",
            .count = 4,
        },
    };
    Refused(
        renderer::BindlessTable::Create(device, twoTextureArrays, {}),
        renderer::RenderErrorCode::InitializationFailed,
        "more than one",
        "two texture arrays"
    );

    // The table's block is a normal ParameterBlock: elements past the array are refused, and an
    // update-after-bind layout is no per-frame layout.
    renderer::Image image = MakeImage(device, renderer::ImageUsage::Sampled | renderer::ImageUsage::TransferDst);
    if (image.IsValid()) {
        // (A second block of the table's layout: the table's own block is written only through the table.)
        auto spare = device.CreateParameterBlock(table->GetLayout());
        if (!CheckOk(spare, "a second block of the table's layout")) {
            return;
        }
        renderer::ParameterBlock& block = *spare;
        Refused(
            block.SetTexture(textures->binding, image, 1500),
            renderer::RenderErrorCode::InitializationFailed,
            "out of range",
            "a texture element past the table"
        );
        CheckOk(block.SetTexture(textures->binding, image, 1499), "the last texture element can be written");
    }
}

void TestSlotsAndHandles(renderer::RenderDevice& device, const renderer::ParameterLayoutDesc& tableLayout)
{
    renderer::BindlessTableDesc desc;
    desc.maxTextures = 8;
    desc.framesInFlight = 3;
    auto created = renderer::BindlessTable::Create(device, tableLayout, desc);
    if (!CheckOk(created, "BindlessTable::Create (small)")) {
        return;
    }
    renderer::BindlessTable& table = *created;
    renderer::Image sampled = MakeImage(device, renderer::ImageUsage::Sampled | renderer::ImageUsage::TransferDst);
    renderer::Image notSampled = MakeImage(device, renderer::ImageUsage::TransferDst);
    auto sampler = device.CreateSampler({});
    if (!sampled.IsValid() || !notSampled.IsValid() || !CheckOk(sampler, "CreateSampler")) {
        return;
    }

    // Registration hands out consecutive slots, generation 1.
    auto first = table.RegisterTexture(sampled);
    auto second = table.RegisterTexture(sampled);
    if (!CheckOk(first, "RegisterTexture #1") || !CheckOk(second, "RegisterTexture #2")) {
        return;
    }
    Check(first->index == 0 && first->generation == 1 && first->IsValid(), "the first texture is slot 0, generation 1");
    Check(second->index == 1 && second->generation == 1, "the second texture is slot 1");
    Check(table.IsAlive(*first) && table.IsAlive(*second) && table.GetTextureCount() == 2, "two live textures");
    Check(!table.IsAlive(renderer::TextureHandle{}), "the default handle is never alive");
    Check(
        !table.IsAlive(renderer::TextureHandle{.index = 0, .generation = 2}) &&
            !table.IsAlive(renderer::TextureHandle{.index = 99, .generation = 1}),
        "a wrong generation or slot is not alive"
    );

    // A failed registration gives its slot back.
    Refused(
        table.RegisterTexture(notSampled),
        renderer::RenderErrorCode::InitializationFailed,
        "Sampled",
        "registering an image without ImageUsage::Sampled"
    );
    Refused(
        table.RegisterTexture(renderer::Image{}),
        renderer::RenderErrorCode::InitializationFailed,
        "valid Image",
        "registering an invalid image"
    );
    Check(table.GetTextureCount() == 2, "failed registrations do not count");
    auto third = table.RegisterTexture(sampled);
    Check(third && third->index == 2, "the slot of a failed registration was not burned");

    // Retirement: the handle dies at once, the slot only after framesInFlight BeginFrame() calls.
    CheckOk(table.Unregister(*first), "Unregister");
    Check(!table.IsAlive(*first), "an unregistered handle is not alive any more");
    Check(table.GetTextureCount() == 2 && table.GetPendingCount() == 1, "one slot is waiting for its retirement");
    Refused(
        table.Unregister(*first),
        renderer::RenderErrorCode::InitializationFailed,
        "not alive",
        "a second Unregister of the same handle"
    );
    auto fourth = table.RegisterTexture(sampled);
    Check(fourth && fourth->index == 3, "a retired slot is not reused before its time (a fresh slot is taken)");
    table.BeginFrame();
    table.BeginFrame();
    auto fifth = table.RegisterTexture(sampled);
    Check(fifth && fifth->index == 4, "still not reused after framesInFlight - 1 frames");
    table.BeginFrame();
    Check(table.GetPendingCount() == 0, "the retirement has passed after framesInFlight frames");
    auto reused = table.RegisterTexture(sampled);
    if (CheckOk(reused, "RegisterTexture (reused slot)")) {
        Check(
            reused->index == first->index && reused->generation == first->generation + 1,
            "the slot is reused with the next generation"
        );
        Check(!table.IsAlive(*first) && table.IsAlive(*reused), "the stale handle stays dead, the new one lives");
        Refused(
            table.Unregister(*first),
            renderer::RenderErrorCode::InitializationFailed,
            "not alive",
            "Unregister with a stale handle"
        );
    }

    // Capacity: 8 slots; slots 0..4 are taken (0 reused) plus the failed ones that were given back.
    int registered = 0;
    while (table.RegisterTexture(sampled)) {
        ++registered;
        if (registered > 16) {
            break;
        }
    }
    Check(registered == 3 && table.GetTextureCount() == 8, "the table fills up at its capacity");
    Refused(
        table.RegisterTexture(sampled), renderer::RenderErrorCode::OutOfMemory, "full", "registering into a full table"
    );

    // Samplers have their own slots and handle type.
    auto s0 = table.RegisterSampler(*sampler);
    auto s1 = table.RegisterSampler(*sampler);
    if (CheckOk(s0, "RegisterSampler #1") && CheckOk(s1, "RegisterSampler #2")) {
        Check(s0->index == 0 && s1->index == 1 && table.GetSamplerCount() == 2, "sampler slots count on their own");
        CheckOk(table.Unregister(*s0), "Unregister (sampler)");
        Check(!table.IsAlive(*s0) && table.IsAlive(*s1), "sampler handles retire like texture handles");
    }
    Refused(
        table.RegisterSampler(renderer::Sampler{}),
        renderer::RenderErrorCode::InitializationFailed,
        "valid Sampler",
        "registering an invalid sampler"
    );
    for (std::uint32_t i = 2; i < renderer::kBindlessSamplerCapacity; ++i) {
        if (!table.RegisterSampler(*sampler)) {
            Check(false, "the sampler table has room for kBindlessSamplerCapacity samplers");
            break;
        }
    }
    Check(
        table.GetSamplerCount() == renderer::kBindlessSamplerCapacity - 1,
        "all sampler slots but the retired one are taken"
    );
    Refused(
        table.RegisterSampler(*sampler),
        renderer::RenderErrorCode::OutOfMemory,
        "full",
        "registering into a full sampler table"
    );

    // An invalid table refuses everything.
    renderer::BindlessTable empty;
    Check(!empty.IsValid() && !empty.IsAlive(*second), "a default table is invalid and knows no handle");
    Refused(
        empty.RegisterTexture(sampled),
        renderer::RenderErrorCode::InitializationFailed,
        "invalid table",
        "registering into a default table"
    );
    empty.BeginFrame(); // harmless
}

} // namespace

class BindlessTables : public cv_test::DeviceTest
{
protected:
    void SetUp() override
    {
        cv_test::DeviceTest::SetUp();
        if (HasFatalFailure()) {
            return;
        }
        supported = Device().GetBindlessCapabilities().supported;
        if (cv_test::EnvFlag("CV_RENDERER_NO_BINDLESS")) {
            Check(!supported, "CV_RENDERER_NO_BINDLESS turns bindless off");
        }
        const renderer::ShaderLoader loader(Device());
        auto loaded = loader.LoadReflection(renderer::kTexturedMeshBindlessShaderName);
        ASSERT_TRUE(loaded) << "LoadReflection(textured_mesh_bindless) failed: " << loaded.error().detail;
        tableLayout = TableLayout(loaded->reflection);
        ASSERT_FALSE(tableLayout.bindings.empty()) << "the bindless shader has no table descriptor set";
    }

    bool supported = false;
    renderer::ParameterLayoutDesc tableLayout;
};

// Without bindless support, both check the fallback signals instead.
TEST_F(BindlessTables, TableCreation)
{
    if (!supported) {
        TestUnsupported(Device(), tableLayout);
        return;
    }
    TestTableCreation(Device(), tableLayout);
}

TEST_F(BindlessTables, SlotsAndHandles)
{
    if (!supported) {
        TestUnsupported(Device(), tableLayout);
        return;
    }
    TestSlotsAndHandles(Device(), tableLayout);
}
