// Renderer M5 proof, part 2 - descriptor objects on a real device, no window needed:
//
//   * ParameterLayout is made from the reflection of the built-in textured mesh shader (loaded
//     through ShaderLoader::LoadReflection()); empty, duplicate-binding and stage-less layouts are
//     refused;
//   * ParameterBlock: SetBuffer/SetTexture/SetSampler accept what the layout declares and refuse a
//     wrong descriptor type, an unknown binding, a buffer without BufferUsage::UniformBuffer, an
//     image without ImageUsage::Sampled, a misaligned / empty / oversized buffer range and
//     resources of another device - with a message, never by leaving it to the validation layer;
//   * the pool behind long-lived blocks grows past one pool (200 blocks), recycles freed sets, and
//     a block stays usable after its layout object is gone;
//   * UniformRing: aligned slices, one region per frame in flight (no overlap, data stays where it
//     was written), exhaustion reported as OutOfMemory, BeginFrame() resets only its own region.
//
// BindParameterBlock() and the per-frame pools need a swapchain; descriptor_cube_test covers them.
// Run with the validation layer (CV_REQUIRE_VALIDATION=1 makes a missing layer fail the test).

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <gtest/gtest.h>
#include <memory>
#include <string>
#include <utility>
#include <vector>

#include "cv-test/Check.hpp"
#include "cv-test/Vulkan.hpp"
#include "renderer/BuiltinShaders.hpp"
#include "renderer/Diagnostics.hpp"
#include "renderer/RenderDeviceFactory.hpp"
#include "renderer/ShaderLoader.hpp"
#include "renderer/UniformRing.hpp"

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

/// True when `result` is an error whose message contains `needle` ("" = any error).
template <typename T>
bool Refused(const std::expected<T, renderer::RenderError>& result, const char* needle, const char* what)
{
    if (result) {
        ADD_FAILURE() << CvTestFormat("FAIL: %s was accepted\n", what);
        return false;
    }
    if (result.error().detail.find(needle) == std::string::npos) {
        ADD_FAILURE() << CvTestFormat(
            "FAIL: %s: message '%s' does not mention '%s'\n", what, result.error().detail.c_str(), needle
        );
        return false;
    }
    return true;
}

/// True when the environment variable is set to something other than "" or "0".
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

renderer::Buffer MakeBuffer(
    renderer::RenderDevice& device, std::size_t size, renderer::BufferUsage usage, renderer::BufferMemoryUsage memory
)
{
    renderer::BufferDesc desc{};
    desc.size = size;
    desc.usage = usage;
    desc.memoryUsage = memory;
    auto buffer = device.CreateBuffer(desc);
    if (!buffer) {
        ADD_FAILURE() << CvTestFormat("FAIL: CreateBuffer: %s\n", buffer.error().detail.c_str());
        return {};
    }
    return std::move(*buffer);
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

void TestLayouts(renderer::RenderDevice& device, const renderer::ShaderReflection& reflection)
{
    for (const renderer::ParameterBlockReflection& block : reflection.blocks) {
        const auto layout = device.CreateParameterLayout(block.layout);
        CheckOk(layout, "CreateParameterLayout from reflection");
        if (layout) {
            Check(
                layout->IsValid() && layout->GetDesc().IsCompatibleWith(block.layout),
                "the layout keeps its description"
            );
        }
    }
    Refused(device.CreateParameterLayout({}), "at least one binding", "an empty layout");

    renderer::ParameterLayoutDesc duplicate;
    duplicate.bindings = {
        {
            .binding = 0,
            .type = renderer::DescriptorType::UniformBuffer,
            .stages = renderer::ShaderStages::Vertex,
            .name = "a",
        },
        {
            .binding = 0,
            .type = renderer::DescriptorType::Sampler,
            .stages = renderer::ShaderStages::Fragment,
            .name = "b",
        },
    };
    Refused(device.CreateParameterLayout(duplicate), "twice", "a layout with a duplicate binding");

    renderer::ParameterLayoutDesc noStage;
    noStage.bindings = {
        {
            .binding = 0,
            .type = renderer::DescriptorType::UniformBuffer,
            .stages = static_cast<renderer::ShaderStages>(0),
            .name = "a",
        },
    };
    Refused(device.CreateParameterLayout(noStage), "no stage", "a binding visible to no stage");

    // A default-constructed (invalid) layout cannot create blocks.
    const renderer::ParameterLayout invalid;
    Check(!invalid.IsValid(), "a default ParameterLayout is invalid");
    Refused(device.CreateParameterBlock(invalid), "valid ParameterLayout", "a block from an invalid layout");
}

void TestBlockSetters(renderer::RenderDevice& device, const renderer::ShaderReflection& reflection)
{
    const renderer::ParameterBlockReflection& frameInfo = *reflection.FindBlock("frame");
    const renderer::ParameterBlockReflection& materialInfo = *reflection.FindBlock("material");
    auto frameLayout = device.CreateParameterLayout(frameInfo.layout);
    auto materialLayout = device.CreateParameterLayout(materialInfo.layout);
    if (!CheckOk(frameLayout, "frame layout") || !CheckOk(materialLayout, "material layout")) {
        return;
    }
    auto frameBlock = device.CreateParameterBlock(*frameLayout);
    auto materialBlock = device.CreateParameterBlock(*materialLayout);
    if (!CheckOk(frameBlock, "frame block") || !CheckOk(materialBlock, "material block")) {
        return;
    }

    const std::size_t alignment = device.GetUniformBufferAlignment();
    const std::size_t maxRange = device.GetMaxUniformBufferRange();
    Check(alignment >= 1 && maxRange >= 16384, "the uniform buffer limits are plausible (Vulkan guarantees 16 KiB)");

    const std::uint32_t ubo = frameInfo.uniformBinding;
    const std::uint32_t texture = materialInfo.layout.bindings[0].binding;
    const std::uint32_t sampler = materialInfo.layout.bindings[1].binding;

    renderer::Buffer uniform = MakeBuffer(
        device,
        4 * std::max<std::size_t>(alignment, 256),
        renderer::BufferUsage::UniformBuffer,
        renderer::BufferMemoryUsage::CpuToGpu
    );
    renderer::Buffer vertexOnly =
        MakeBuffer(device, 256, renderer::BufferUsage::VertexBuffer, renderer::BufferMemoryUsage::CpuToGpu);
    renderer::Image sampled = MakeImage(device, renderer::ImageUsage::Sampled | renderer::ImageUsage::TransferDst);
    renderer::Image storageOnly = MakeImage(device, renderer::ImageUsage::TransferDst);
    auto samplerObject = device.CreateSampler({});
    if (!uniform.IsValid() || !vertexOnly.IsValid() || !sampled.IsValid() || !storageOnly.IsValid() ||
        !CheckOk(samplerObject, "CreateSampler")) {
        return;
    }

    // What is allowed.
    CheckOk(frameBlock->SetBuffer(ubo, uniform), "SetBuffer (whole buffer)");
    CheckOk(frameBlock->SetBuffer(ubo, uniform, alignment, 80), "SetBuffer (aligned offset, explicit size)");
    CheckOk(materialBlock->SetTexture(texture, sampled), "SetTexture");
    CheckOk(materialBlock->SetSampler(sampler, *samplerObject), "SetSampler");

    // What is not: wrong kind of binding, unknown binding.
    Refused(frameBlock->SetTexture(ubo, sampled), "uniform buffer", "SetTexture on a uniform buffer binding");
    Refused(materialBlock->SetBuffer(texture, uniform), "sampled image", "SetBuffer on a texture binding");
    Refused(materialBlock->SetSampler(texture, *samplerObject), "sampled image", "SetSampler on a texture binding");
    Refused(materialBlock->SetTexture(sampler, sampled), "sampler", "SetTexture on a sampler binding");
    Refused(frameBlock->SetBuffer(99, uniform), "no binding 99", "an unknown binding");

    // Buffer range and usage.
    Refused(frameBlock->SetBuffer(ubo, vertexOnly), "UniformBuffer", "a buffer without BufferUsage::UniformBuffer");
    if (alignment > 1) {
        Refused(frameBlock->SetBuffer(ubo, uniform, 1, 16), "alignment", "a misaligned offset");
    }
    Refused(frameBlock->SetBuffer(ubo, uniform, 0, 0), "empty", "an empty range");
    Refused(frameBlock->SetBuffer(ubo, uniform, uniform.GetSize() + 1), "past the end", "an offset past the end");
    Refused(frameBlock->SetBuffer(ubo, uniform, 0, uniform.GetSize() + 1), "does not fit", "a range past the end");
    renderer::Buffer huge =
        MakeBuffer(device, maxRange + 4096, renderer::BufferUsage::UniformBuffer, renderer::BufferMemoryUsage::GpuOnly);
    if (huge.IsValid()) {
        Refused(
            frameBlock->SetBuffer(ubo, huge), "maximum uniform buffer range", "a range above maxUniformBufferRange"
        );
    }

    // Image usage; invalid objects.
    Refused(materialBlock->SetTexture(texture, storageOnly), "Sampled", "an image without ImageUsage::Sampled");
    Refused(materialBlock->SetTexture(texture, renderer::Image{}), "valid Image", "an invalid image");
    Refused(frameBlock->SetBuffer(ubo, renderer::Buffer{}), "valid Buffer", "an invalid buffer");
    Refused(materialBlock->SetSampler(sampler, renderer::Sampler{}), "valid Sampler", "an invalid sampler");
    renderer::ParameterBlock invalidBlock;
    Check(!invalidBlock.IsValid(), "a default ParameterBlock is invalid");
    Refused(invalidBlock.SetBuffer(0, uniform), "invalid ParameterBlock", "SetBuffer on an invalid block");

    // Resources of another device.
    auto other = renderer::CreateRenderDevice(renderer::GraphicsAPI::Vulkan);
    if (CheckOk(other, "second device")) {
        renderer::Buffer foreign =
            MakeBuffer(**other, 256, renderer::BufferUsage::UniformBuffer, renderer::BufferMemoryUsage::CpuToGpu);
        if (foreign.IsValid()) {
            Refused(frameBlock->SetBuffer(ubo, foreign), "same device", "a buffer of another device");
        }
        {
            auto foreignLayout = (*other)->CreateParameterLayout(frameInfo.layout);
            if (CheckOk(foreignLayout, "foreign layout")) {
                Refused(
                    device.CreateParameterBlock(*foreignLayout), "this device", "a block from another device's layout"
                );
            }
        }
        foreign = renderer::Buffer{};
        (*other)->Shutdown();
    }

    // Blocks, buffers and images may outlive their layout object and be moved around.
    renderer::ParameterBlock moved = std::move(*materialBlock);
    Check(!materialBlock->IsValid() && moved.IsValid(), "moving a block empties the source");
    *materialLayout = renderer::ParameterLayout{};
    CheckOk(moved.SetSampler(sampler, *samplerObject), "a block still works after its layout was destroyed");
}

void TestPoolGrowth(renderer::RenderDevice& device, const renderer::ShaderReflection& reflection)
{
    const renderer::ParameterBlockReflection& materialInfo = *reflection.FindBlock("material");
    auto layout = device.CreateParameterLayout(materialInfo.layout);
    renderer::Image image = MakeImage(device, renderer::ImageUsage::Sampled | renderer::ImageUsage::TransferDst);
    auto sampler = device.CreateSampler({});
    if (!CheckOk(layout, "pool test layout") || !image.IsValid() || !CheckOk(sampler, "pool test sampler")) {
        return;
    }
    const std::uint32_t texture = materialInfo.layout.bindings[0].binding;
    const std::uint32_t samplerBinding = materialInfo.layout.bindings[1].binding;

    // 200 sets do not fit into one pool (64 sets each): the device has to add pools.
    std::vector<renderer::ParameterBlock> blocks;
    for (int i = 0; i < 200; ++i) {
        auto block = device.CreateParameterBlock(*layout);
        if (!CheckOk(block, "CreateParameterBlock (pool growth)")) {
            return;
        }
        CheckOk(block->SetTexture(texture, image), "SetTexture (pool growth)");
        CheckOk(block->SetSampler(samplerBinding, *sampler), "SetSampler (pool growth)");
        blocks.push_back(std::move(*block));
    }
    // Freed sets are reused: drop every second block and allocate as many again.
    for (std::size_t i = 0; i < blocks.size(); i += 2) {
        blocks[i] = renderer::ParameterBlock{};
    }
    for (std::size_t i = 0; i < blocks.size(); i += 2) {
        auto block = device.CreateParameterBlock(*layout);
        if (!CheckOk(block, "CreateParameterBlock (after freeing)")) {
            return;
        }
        blocks[i] = std::move(*block);
    }
    Check(blocks.size() == 200 && blocks[0].IsValid() && blocks[199].IsValid(), "all 200 blocks are alive");
}

void TestUniformRing(renderer::RenderDevice& device)
{
    Refused(
        renderer::UniformRing::Create(device, {.sizePerFrame = 0, .frameCount = 2}), "non-zero", "a ring of size zero"
    );
    Refused(
        renderer::UniformRing::Create(device, {.sizePerFrame = 1024, .frameCount = 0}),
        "non-zero",
        "a ring of zero frames"
    );

    renderer::UniformRingDesc desc;
    desc.sizePerFrame = 1000;
    desc.frameCount = 3;
    auto created = renderer::UniformRing::Create(device, desc);
    if (!CheckOk(created, "UniformRing::Create")) {
        return;
    }
    renderer::UniformRing& ring = *created;
    const std::size_t alignment = device.GetUniformBufferAlignment();
    Check(ring.GetAlignment() == alignment, "the ring uses the device alignment");
    Check(
        ring.GetRegionSize() >= 1000 && ring.GetRegionSize() % alignment == 0,
        "the region is rounded up to the alignment"
    );

    Refused(ring.Allocate(16), "BeginFrame", "Allocate() before BeginFrame()");

    ring.BeginFrame(0);
    auto first = ring.Allocate(100);
    auto second = ring.Allocate(100);
    if (!CheckOk(first, "Allocate #1") || !CheckOk(second, "Allocate #2")) {
        return;
    }
    Check(first->offset == 0 && first->size == 100 && first->buffer != nullptr, "the first slice starts the region");
    Check(second->offset % alignment == 0 && second->offset >= 100, "the second slice is aligned and does not overlap");
    Refused(ring.Allocate(0), "zero", "a zero-sized allocation");
    Refused(ring.Allocate(device.GetMaxUniformBufferRange() + 1), "range", "an allocation above maxUniformBufferRange");
    Refused(ring.Allocate(ring.GetRegionSize()), "full", "an allocation that no longer fits");

    // Frames own disjoint regions and keep their data.
    const std::uint32_t pattern0[4] = {0x11111111U, 0x22222222U, 0x33333333U, 0x44444444U};
    const std::uint32_t pattern1[4] = {0xAAAAAAAAU, 0xBBBBBBBBU, 0xCCCCCCCCU, 0xDDDDDDDDU};
    ring.BeginFrame(0);
    auto slice0 = ring.Push(pattern0, sizeof(pattern0));
    ring.BeginFrame(1);
    auto slice1 = ring.Push(pattern1, sizeof(pattern1));
    if (!CheckOk(slice0, "Push frame 0") || !CheckOk(slice1, "Push frame 1")) {
        return;
    }
    Check(slice1->offset == ring.GetRegionSize(), "frame 1 starts at its own region");
    std::uint32_t read0[4] = {};
    std::uint32_t read1[4] = {};
    CheckOk(slice0->buffer->Read(read0, sizeof(read0), slice0->offset), "Read frame 0 data");
    CheckOk(slice1->buffer->Read(read1, sizeof(read1), slice1->offset), "Read frame 1 data");
    Check(std::memcmp(read0, pattern0, sizeof(pattern0)) == 0, "frame 0 data is intact after frame 1 wrote");
    Check(std::memcmp(read1, pattern1, sizeof(pattern1)) == 0, "frame 1 data is intact");

    // The typed overload, and BeginFrame() resetting only its own region.
    struct Params {
        float values[4];
    };
    ring.BeginFrame(0);
    Check(ring.GetUsedBytes() == 0, "BeginFrame() empties the region");
    auto typed = ring.Push(Params{{1.0F, 2.0F, 3.0F, 4.0F}});
    if (CheckOk(typed, "Push<T>")) {
        Check(
            typed->offset == 0 && typed->size == sizeof(Params),
            "after BeginFrame(0) the allocation restarts at the region start"
        );
    }
    std::uint32_t still1[4] = {};
    CheckOk(slice1->buffer->Read(still1, sizeof(still1), slice1->offset), "Read frame 1 data again");
    Check(std::memcmp(still1, pattern1, sizeof(pattern1)) == 0, "resetting frame 0 left frame 1 alone");

    ring.BeginFrame(7); // out of range: ignored, every allocation fails
    Refused(ring.Allocate(16), "BeginFrame", "an allocation for an out-of-range frame");
}

} // namespace

class ParameterBlocks : public cv_test::DeviceTest
{
protected:
    void SetUp() override
    {
        cv_test::DeviceTest::SetUp();
        if (HasFatalFailure()) {
            return;
        }
        const renderer::ShaderLoader loader(Device());
        auto loaded = loader.LoadReflection(renderer::kTexturedMeshShaderName);
        ASSERT_TRUE(loaded) << "LoadReflection(textured_mesh) failed: " << loaded.error().detail;
        ASSERT_TRUE(
            loaded->origin == renderer::ShaderOrigin::Builtin && loaded->reflection.FindBlock("frame") != nullptr &&
            loaded->reflection.FindBlock("material") != nullptr
        ) << "unexpected built-in reflection of textured_mesh";
        reflection = std::move(loaded->reflection);
    }

    renderer::ShaderReflection reflection;
};

TEST_F(ParameterBlocks, Layouts)
{
    TestLayouts(Device(), reflection);
}

TEST_F(ParameterBlocks, BlockSetters)
{
    TestBlockSetters(Device(), reflection);
}

TEST_F(ParameterBlocks, PoolGrowth)
{
    TestPoolGrowth(Device(), reflection);
}

TEST_F(ParameterBlocks, UniformRing)
{
    TestUniformRing(Device());
}
