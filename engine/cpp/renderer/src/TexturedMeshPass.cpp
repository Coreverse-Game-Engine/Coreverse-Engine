#include "renderer/TexturedMeshPass.hpp"

#include <algorithm>
#include <cstddef>
#include <cstring>
#include <iterator>
#include <utility>

#include "renderer/Buffer.hpp"
#include "renderer/BuiltinMeshes.hpp"
#include "renderer/BuiltinShaders.hpp"
#include "renderer/CommandBuffer.hpp"
#include "renderer/Image.hpp"
#include "renderer/ParameterBlock.hpp"
#include "renderer/ParameterLayout.hpp"
#include "renderer/RenderDevice.hpp"
#include "renderer/Sampler.hpp"
#include "renderer/ShaderReflection.hpp"
#include "renderer/UniformRing.hpp"

namespace renderer {

namespace {

constexpr std::size_t kUniformRingBytesPerFrame = std::size_t{16} * 1024;

std::unexpected<RenderError> Error(std::string detail)
{
    return std::unexpected(RenderError{.code = RenderErrorCode::InitializationFailed, .detail = std::move(detail)});
}

/// Wraps a failed call's error with what the pass was doing; the code stays, so DeviceLost/Unsupported
/// still reach the host unchanged.
std::unexpected<RenderError> Wrap(const char* what, RenderError error)
{
    error.detail = std::string(what) + ": " + error.detail;
    return std::unexpected(std::move(error));
}

/// A block of the reflection must be exactly the shape this pass binds. `bindless` selects the variant.
/// Returns the description of the first mismatch, or nothing. This is what keeps a project's own
/// `textured_mesh.spv` from creating descriptor layouts the pass would then fill wrongly.
// TODO: split this function
// NOLINTNEXTLINE(readability-function-cognitive-complexity)
std::expected<void, std::string> CheckReflection(const ShaderReflection& reflection, bool bindless)
{
    const std::size_t expectedBlocks = bindless ? 3U : 2U;
    if (reflection.blocks.size() != expectedBlocks) {
        return std::unexpected(
            "the shader has " + std::to_string(reflection.blocks.size()) + " parameter block(s), expected " +
            std::to_string(expectedBlocks)
        );
    }
    const ParameterBlockReflection* frame = reflection.FindBlockBySet(kTexturedMeshFrameSet);
    const ParameterBlockReflection* material = reflection.FindBlockBySet(kTexturedMeshMaterialSet);
    if (frame == nullptr || material == nullptr) {
        return std::unexpected("the shader has no parameter block at set 0 (frame) and set 1 (material)");
    }

    // set 0: the frame block - one uniform struct that mirrors TexturedMeshFrameParams.
    if (!frame->hasUniformData || frame->uniformData.size != sizeof(TexturedMeshFrameParams)) {
        return std::unexpected(
            "the frame block (set 0) does not hold a " + std::to_string(sizeof(TexturedMeshFrameParams)) +
            "-byte uniform struct"
        );
    }
    const StructField* viewProjection = frame->uniformData.FindField("viewProjection");
    const StructField* tint = frame->uniformData.FindField("tint");
    if (viewProjection == nullptr || tint == nullptr ||
        viewProjection->offset != offsetof(TexturedMeshFrameParams, viewProjection) ||
        viewProjection->size != sizeof(TexturedMeshFrameParams::viewProjection) ||
        tint->offset != offsetof(TexturedMeshFrameParams, tint) ||
        tint->size != sizeof(TexturedMeshFrameParams::tint)) {
        return std::unexpected("the frame block's fields do not match TexturedMeshFrameParams (viewProjection, tint)");
    }

    // set 1: the material.
    if (bindless) {
        if (!material->hasUniformData || material->uniformData.size != sizeof(TexturedMeshBindlessMaterial)) {
            return std::unexpected(
                "the material block (set 1) does not hold a " + std::to_string(sizeof(TexturedMeshBindlessMaterial)) +
                "-byte index struct"
            );
        }
        const StructField* albedoTexture = material->uniformData.FindField("albedoTexture");
        const StructField* albedoSampler = material->uniformData.FindField("albedoSampler");
        if (albedoTexture == nullptr || albedoSampler == nullptr ||
            albedoTexture->offset != offsetof(TexturedMeshBindlessMaterial, albedoTexture) ||
            albedoSampler->offset != offsetof(TexturedMeshBindlessMaterial, albedoSampler)) {
            return std::unexpected("the material block's fields do not match TexturedMeshBindlessMaterial");
        }
        // What a table must look like is BindlessTable::Create()'s finding; only its presence is checked here.
        if (reflection.FindBlockBySet(kTexturedMeshBindlessTableSet) == nullptr) {
            return std::unexpected("the bindless shader has no table block at set 2");
        }
    } else {
        std::size_t images = 0;
        std::size_t samplers = 0;
        for (const DescriptorBindingDesc& binding : material->layout.bindings) {
            if (binding.count != 1) {
                return std::unexpected("the material block has an array binding");
            }
            if (binding.type == DescriptorType::SampledImage) {
                ++images;
            } else if (binding.type == DescriptorType::Sampler) {
                ++samplers;
            } else {
                return std::unexpected("the material block has a binding that is neither a texture nor a sampler");
            }
        }
        if (images != 1 || samplers != 1) {
            return std::unexpected("the material block must hold exactly one texture and one sampler");
        }
    }

    // push constants: the model matrix.
    if (!reflection.hasPushConstants || reflection.pushConstants.size != kTexturedMeshPushConstantSize) {
        return std::unexpected(
            "the shader's push constant block is not " + std::to_string(kTexturedMeshPushConstantSize) + " bytes"
        );
    }
    return {};
}

} // namespace

/// Everything the pass owns (declared in the header only as an incomplete type). Members are declared so that the
/// automatic teardown is a valid order (what refers to something goes before it): pipeline, blocks and layouts first,
/// then the table that points at the image and sampler, then those, then the buffers and the ring.
namespace detail {

struct TexturedMeshPassImpl {
    RenderDevice* device = nullptr;
    bool bindless = false;
    std::string shaderName;
    ShaderOrigin shaderOrigin = ShaderOrigin::Builtin;
    TextureOrigin textureOrigin = TextureOrigin::Builtin;
    std::vector<std::string> fallbackReasons;

    // Declaration order = reverse of teardown.
    UniformRing ring;
    Buffer vertexBuffer;
    Buffer indexBuffer;
    Image texture;
    Sampler sampler;
    BindlessTable table; // bindless path only
    TextureHandle textureHandle;
    SamplerHandle samplerHandle;
    Buffer materialIndices; // bindless path only: the buffer behind the material block
    ParameterLayout frameLayout;
    ParameterLayout materialLayout;
    ParameterBlock material;
    GraphicsPipeline pipeline;

    std::uint32_t frameUniformBinding = 0;

    TexturedMeshPassImpl() = default;
    TexturedMeshPassImpl(const TexturedMeshPassImpl&) = delete;
    TexturedMeshPassImpl& operator=(const TexturedMeshPassImpl&) = delete;
    TexturedMeshPassImpl(TexturedMeshPassImpl&&) = delete;
    TexturedMeshPassImpl& operator=(TexturedMeshPassImpl&&) = delete;

    ~TexturedMeshPassImpl()
    {
        if (device != nullptr) {
            // The GPU may still be executing frames that use these objects.
            device->WaitIdle();
        }
    }
};

} // namespace detail

using detail::TexturedMeshPassImpl;

namespace {

/// A shader module together with the reflection it was compiled with.
struct ShaderPair {
    ShaderModule module;
    ShaderReflection reflection;
    ShaderOrigin origin = ShaderOrigin::Builtin;
};

/// Loads shader `name` and its reflection from the reader, accepts the pair only when both come from the
/// same source and fit the pass, and otherwise uses the built-in pair. `reasons` collects why.
std::expected<ShaderPair, RenderError> LoadShaderPair(
    RenderDevice& device,
    const ShaderBinaryReader& reader,
    std::string_view name,
    bool bindless,
    std::vector<std::string>& reasons
)
{
    if (reader) {
        const ShaderLoader loader(device, reader);
        auto shader = loader.Load(name);
        if (!shader) {
            return std::unexpected(std::move(shader.error())); // not a bad file: those fall back inside Load()
        }
        auto reflection = loader.LoadReflection(name);
        if (!reflection) {
            return std::unexpected(std::move(reflection.error()));
        }

        // Why each half fell back to the built-in one (if it did), whatever happens next.
        std::vector<std::string> why;
        if (!shader->fallbackReason.empty()) {
            why.push_back(shader->fallbackReason);
        }
        if (!reflection->fallbackReason.empty()) {
            why.push_back(reflection->fallbackReason);
        }

        bool accepted = false;
        if (shader->origin != reflection->origin) {
            // One half came from the project and the other from the library: they describe different
            // shaders, so neither is used.
            why.push_back(
                "shader '" + std::string(name) +
                "': the .spv and its reflection come from different sources, using the built-in shader"
            );
        } else if (auto fits = CheckReflection(reflection->reflection, bindless); fits) {
            accepted = true;
        } else if (shader->origin == ShaderOrigin::Loaded) {
            why.push_back(
                "shader '" + std::string(name) + "' does not fit the textured mesh pass (" + fits.error() +
                "), using the built-in shader"
            );
        } else {
            return Error(
                "the built-in shader '" + std::string(name) + "' does not fit the textured mesh pass: " + fits.error()
            );
        }

        reasons.insert(reasons.end(), why.begin(), why.end());
        if (accepted) {
            return ShaderPair{
                .module = std::move(shader->module),
                .reflection = std::move(reflection->reflection),
                .origin = shader->origin,
            };
        }
    }

    const ShaderLoader builtinLoader(device);
    auto shader = builtinLoader.Load(name);
    if (!shader) {
        return std::unexpected(std::move(shader.error()));
    }
    auto reflection = builtinLoader.LoadReflection(name);
    if (!reflection) {
        return std::unexpected(std::move(reflection.error()));
    }
    if (auto fits = CheckReflection(reflection->reflection, bindless); !fits) {
        return Error(
            "the built-in shader '" + std::string(name) + "' does not fit the textured mesh pass: " + fits.error()
        );
    }
    return ShaderPair{
        .module = std::move(shader->module),
        .reflection = std::move(reflection->reflection),
        .origin = ShaderOrigin::Builtin,
    };
}

/// Builds the pipeline, layouts, material and (bindless) table for one path. On failure nothing is
/// half-built that matters: the caller drops `impl` or retries another path on a fresh Impl.
std::expected<void, RenderError>
// TODO: split this function
// NOLINTNEXTLINE(readability-function-cognitive-complexity)
BuildPath(TexturedMeshPassImpl& impl, const Swapchain& swapchain, const TexturedMeshPassDesc& desc, bool bindless)
{
    RenderDevice& device = *impl.device;
    impl.bindless = bindless;
    impl.shaderName = std::string(TexturedMeshShaderName(bindless));

    auto pair = LoadShaderPair(device, desc.shaderReader, impl.shaderName, bindless, impl.fallbackReasons);
    if (!pair) {
        return std::unexpected(std::move(pair.error()));
    }
    impl.shaderOrigin = pair->origin;

    const ParameterBlockReflection* frame = pair->reflection.FindBlockBySet(kTexturedMeshFrameSet);
    const ParameterBlockReflection* materialReflection = pair->reflection.FindBlockBySet(kTexturedMeshMaterialSet);
    impl.frameUniformBinding = frame->uniformBinding;

    auto frameLayout = device.CreateParameterLayout(frame->layout);
    if (!frameLayout) {
        return Wrap("frame layout", std::move(frameLayout.error()));
    }
    impl.frameLayout = std::move(*frameLayout);
    auto materialLayout = device.CreateParameterLayout(materialReflection->layout);
    if (!materialLayout) {
        return Wrap("material layout", std::move(materialLayout.error()));
    }
    impl.materialLayout = std::move(*materialLayout);

    std::vector<const ParameterLayout*> layouts = {&impl.frameLayout, &impl.materialLayout};
    if (bindless) {
        const ParameterBlockReflection* tables = pair->reflection.FindBlockBySet(kTexturedMeshBindlessTableSet);
        BindlessTableDesc tableDesc;
        tableDesc.maxTextures = std::min(desc.bindlessTextureCapacity, device.GetBindlessCapabilities().maxTextures);
        tableDesc.framesInFlight = desc.framesInFlight;
        auto table = BindlessTable::Create(device, tables->layout, tableDesc);
        if (!table) {
            return Wrap("bindless table", std::move(table.error()));
        }
        impl.table = std::move(*table);
        layouts.push_back(&impl.table.GetLayout());
    }

    GraphicsPipelineDesc pipelineDesc{};
    pipelineDesc.vertex = {.module = &pair->module, .entryPoint = kTexturedMeshVertexEntry};
    pipelineDesc.fragment = {.module = &pair->module, .entryPoint = kTexturedMeshFragmentEntry};
    pipelineDesc.vertexStride = sizeof(TexturedVertex);
    pipelineDesc.vertexAttributes = kTexturedVertexAttributes;
    pipelineDesc.pushConstantSize = kTexturedMeshPushConstantSize;
    pipelineDesc.parameterLayouts = layouts;
    pipelineDesc.cullMode = CullMode::Back;
    pipelineDesc.depthTest = true;
    pipelineDesc.depthWrite = true;
    auto pipeline = device.CreateGraphicsPipeline(swapchain, pipelineDesc);
    if (!pipeline) {
        return Wrap("graphics pipeline", std::move(pipeline.error()));
    }
    impl.pipeline = std::move(*pipeline);

    // The material.
    if (bindless) {
        auto textureHandle = impl.table.RegisterTexture(impl.texture);
        if (!textureHandle) {
            return Wrap("registering the texture", std::move(textureHandle.error()));
        }
        impl.textureHandle = *textureHandle;
        auto samplerHandle = impl.table.RegisterSampler(impl.sampler);
        if (!samplerHandle) {
            return Wrap("registering the sampler", std::move(samplerHandle.error()));
        }
        impl.samplerHandle = *samplerHandle;

        BufferDesc bufferDesc{};
        bufferDesc.size = sizeof(TexturedMeshBindlessMaterial);
        bufferDesc.usage = BufferUsage::UniformBuffer;
        bufferDesc.memoryUsage = BufferMemoryUsage::CpuToGpu;
        auto buffer = device.CreateBuffer(bufferDesc);
        if (!buffer) {
            return Wrap("material buffer", std::move(buffer.error()));
        }
        impl.materialIndices = std::move(*buffer);
        const TexturedMeshBindlessMaterial indices{
            .albedoTexture = impl.textureHandle.index,
            .albedoSampler = impl.samplerHandle.index,
        };
        if (auto written = impl.materialIndices.Write(&indices, sizeof(indices)); !written) {
            return Wrap("material buffer write", std::move(written.error()));
        }
        auto block = device.CreateParameterBlock(impl.materialLayout);
        if (!block) {
            return Wrap("material block", std::move(block.error()));
        }
        if (auto set = block->SetBuffer(materialReflection->uniformBinding, impl.materialIndices); !set) {
            return Wrap("material block (indices)", std::move(set.error()));
        }
        impl.material = std::move(*block);
    } else {
        auto block = device.CreateParameterBlock(impl.materialLayout);
        if (!block) {
            return Wrap("material block", std::move(block.error()));
        }
        // The material layout is one texture binding and one sampler binding, numbered by Slang
        // (CheckReflection() made sure of that).
        for (const DescriptorBindingDesc& binding : impl.materialLayout.GetDesc().bindings) {
            if (binding.type == DescriptorType::SampledImage) {
                if (auto set = block->SetTexture(binding.binding, impl.texture); !set) {
                    return Wrap("material block (texture)", std::move(set.error()));
                }
            } else if (binding.type == DescriptorType::Sampler) {
                if (auto set = block->SetSampler(binding.binding, impl.sampler); !set) {
                    return Wrap("material block (sampler)", std::move(set.error()));
                }
            }
        }
        impl.material = std::move(*block);
    }
    return {};
}

} // namespace

TexturedMeshPass::TexturedMeshPass() noexcept = default;
TexturedMeshPass::~TexturedMeshPass() = default;
TexturedMeshPass::TexturedMeshPass(TexturedMeshPass&& other) noexcept = default;
TexturedMeshPass& TexturedMeshPass::operator=(TexturedMeshPass&& other) noexcept = default;

std::expected<TexturedMeshPass, RenderError>
TexturedMeshPass::Create(RenderDevice& device, const Swapchain& swapchain, const TexturedMeshPassDesc& desc)
{
    if (desc.framesInFlight == 0) {
        return Error("TexturedMeshPassDesc::framesInFlight must be at least 1");
    }

    // The resources both paths share: the mesh, the texture (the VFS file or the built-in checker), the
    // sampler and the uniform ring. They are made once; a retry on another path reuses them.
    auto shared = std::make_unique<TexturedMeshPassImpl>();
    shared->device = &device;

    BufferDesc vertexDesc{};
    vertexDesc.size = sizeof(kTexturedCubeVertices);
    vertexDesc.usage = BufferUsage::VertexBuffer | BufferUsage::TransferDst;
    vertexDesc.memoryUsage = BufferMemoryUsage::GpuOnly;
    auto vertexBuffer = device.CreateBuffer(vertexDesc);
    if (!vertexBuffer) {
        return Wrap("vertex buffer", std::move(vertexBuffer.error()));
    }
    shared->vertexBuffer = std::move(*vertexBuffer);
    if (auto uploaded = device.UploadBuffer(shared->vertexBuffer, kTexturedCubeVertices, sizeof(kTexturedCubeVertices));
        !uploaded) {
        return Wrap("vertex buffer upload", std::move(uploaded.error()));
    }

    BufferDesc indexDesc{};
    indexDesc.size = sizeof(kTexturedCubeIndices);
    indexDesc.usage = BufferUsage::IndexBuffer | BufferUsage::TransferDst;
    indexDesc.memoryUsage = BufferMemoryUsage::GpuOnly;
    auto indexBuffer = device.CreateBuffer(indexDesc);
    if (!indexBuffer) {
        return Wrap("index buffer", std::move(indexBuffer.error()));
    }
    shared->indexBuffer = std::move(*indexBuffer);
    if (auto uploaded = device.UploadBuffer(shared->indexBuffer, kTexturedCubeIndices, sizeof(kTexturedCubeIndices));
        !uploaded) {
        return Wrap("index buffer upload", std::move(uploaded.error()));
    }

    const TextureLoader textureLoader(device, desc.textureReader);
    auto texture = textureLoader.Load(desc.textureName, desc.textureOptions);
    if (!texture) {
        return Wrap("texture", std::move(texture.error()));
    }
    shared->texture = std::move(texture->image);
    shared->textureOrigin = texture->origin;
    if (!texture->fallbackReason.empty()) {
        shared->fallbackReasons.push_back(std::move(texture->fallbackReason));
    }

    SamplerDesc samplerDesc{};
    samplerDesc.minFilter = FilterMode::Linear;
    samplerDesc.magFilter = FilterMode::Linear;
    samplerDesc.mipmapMode = MipmapMode::Linear;
    samplerDesc.addressModeU = AddressMode::ClampToEdge;
    samplerDesc.addressModeV = AddressMode::ClampToEdge;
    samplerDesc.maxAnisotropy = 4.0F;
    auto sampler = device.CreateSampler(samplerDesc);
    if (!sampler) {
        return Wrap("sampler", std::move(sampler.error()));
    }
    shared->sampler = std::move(*sampler);

    UniformRingDesc ringDesc;
    ringDesc.sizePerFrame = kUniformRingBytesPerFrame;
    ringDesc.frameCount = desc.framesInFlight;
    auto ring = UniformRing::Create(device, ringDesc);
    if (!ring) {
        return Wrap("uniform ring", std::move(ring.error()));
    }
    shared->ring = std::move(*ring);

    const bool bindless = desc.allowBindless && device.GetBindlessCapabilities().supported;
    auto built = BuildPath(*shared, swapchain, desc, bindless);
    if (!built && bindless && built.error().code == RenderErrorCode::Unsupported) {
        // The device advertises bindless but refused the table or the pipeline: draw the bound way. The
        // pieces the failed attempt left behind are replaced one by one, the shared ones are kept.
        shared->fallbackReasons.push_back("bindless path unavailable, using the bound path: " + built.error().detail);
        shared->pipeline = GraphicsPipeline{};
        shared->material = ParameterBlock{};
        shared->materialIndices = Buffer{};
        shared->materialLayout = ParameterLayout{};
        shared->frameLayout = ParameterLayout{};
        shared->table = BindlessTable{};
        shared->textureHandle = {};
        shared->samplerHandle = {};
        built = BuildPath(*shared, swapchain, desc, false);
    }
    if (!built) {
        return std::unexpected(std::move(built.error()));
    }

    TexturedMeshPass pass;
    pass.m_impl = std::move(shared);
    return pass;
}

std::expected<void, RenderError>
TexturedMeshPass::Record(FrameSync& frameSync, Frame& frame, const TexturedMeshDraw& draw)
{
    if (m_impl == nullptr) {
        return Error("TexturedMeshPass::Record() on a pass that was not created");
    }
    TexturedMeshPassImpl& impl = *m_impl;

    impl.ring.BeginFrame(frame.frameIndex);
    if (impl.bindless) {
        impl.table.BeginFrame();
    }

    TexturedMeshFrameParams params{};
    std::ranges::copy(draw.viewProjection, std::begin(params.viewProjection));
    std::ranges::copy(draw.tint, std::begin(params.tint));
    auto slice = impl.ring.Push(params);
    if (!slice) {
        return Wrap("uniform ring", std::move(slice.error()));
    }
    auto frameBlock = frameSync.AllocateParameterBlock(frame, impl.frameLayout);
    if (!frameBlock) {
        return Wrap("frame block", std::move(frameBlock.error()));
    }
    if (auto set = frameBlock->SetBuffer(impl.frameUniformBinding, *slice->buffer, slice->offset, slice->size); !set) {
        return Wrap("frame block (uniforms)", std::move(set.error()));
    }

    CommandBuffer& cb = frame.commandBuffer;
    if (auto r = cb.BindPipeline(impl.pipeline); !r) {
        return Wrap("bind pipeline", std::move(r.error()));
    }
    if (auto r = cb.BindVertexBuffer(impl.vertexBuffer); !r) {
        return Wrap("bind vertex buffer", std::move(r.error()));
    }
    if (auto r = cb.BindIndexBuffer(impl.indexBuffer, IndexType::U16); !r) {
        return Wrap("bind index buffer", std::move(r.error()));
    }
    if (auto r = cb.BindParameterBlock(impl.pipeline, kTexturedMeshFrameSet, *frameBlock); !r) {
        return Wrap("bind frame block", std::move(r.error()));
    }
    if (auto r = cb.BindParameterBlock(impl.pipeline, kTexturedMeshMaterialSet, impl.material); !r) {
        return Wrap("bind material", std::move(r.error()));
    }
    if (impl.bindless) {
        if (auto r =
                cb.BindParameterBlock(impl.pipeline, kTexturedMeshBindlessTableSet, impl.table.GetParameterBlock());
            !r) {
            return Wrap("bind bindless table", std::move(r.error()));
        }
    }
    if (auto r = cb.PushConstants(impl.pipeline, draw.model, kTexturedMeshPushConstantSize); !r) {
        return Wrap("push constants", std::move(r.error()));
    }
    if (auto r = cb.DrawIndexed(static_cast<std::uint32_t>(std::size(kTexturedCubeIndices))); !r) {
        return Wrap("draw", std::move(r.error()));
    }
    return {};
}

bool TexturedMeshPass::IsBindless() const noexcept
{
    return m_impl != nullptr && m_impl->bindless;
}

std::string_view TexturedMeshPass::GetShaderName() const noexcept
{
    return m_impl != nullptr ? std::string_view(m_impl->shaderName) : std::string_view{};
}

ShaderOrigin TexturedMeshPass::GetShaderOrigin() const noexcept
{
    return m_impl != nullptr ? m_impl->shaderOrigin : ShaderOrigin::Builtin;
}

TextureOrigin TexturedMeshPass::GetTextureOrigin() const noexcept
{
    return m_impl != nullptr ? m_impl->textureOrigin : TextureOrigin::Builtin;
}

const std::vector<std::string>& TexturedMeshPass::GetFallbackReasons() const noexcept
{
    static const std::vector<std::string> kNone;
    // both branches are live objects
    // NOLINTNEXTLINE(clang-analyzer-core.uninitialized.UndefReturn)
    return m_impl != nullptr ? m_impl->fallbackReasons : kNone;
}

std::uint32_t TexturedMeshPass::GetTextureWidth() const noexcept
{
    return m_impl != nullptr ? m_impl->texture.GetWidth() : 0;
}

std::uint32_t TexturedMeshPass::GetTextureHeight() const noexcept
{
    return m_impl != nullptr ? m_impl->texture.GetHeight() : 0;
}

std::uint32_t TexturedMeshPass::GetTextureMipLevels() const noexcept
{
    return m_impl != nullptr ? m_impl->texture.GetMipLevels() : 0;
}

const BindlessTable* TexturedMeshPass::GetBindlessTable() const noexcept
{
    return (m_impl != nullptr && m_impl->bindless) ? &m_impl->table : nullptr;
}

} // namespace renderer
