#include "renderer/BindlessTable.hpp"

#include <algorithm>
#include <string>
#include <utility>

#include "renderer/Image.hpp"
#include "renderer/RenderDevice.hpp"
#include "renderer/Sampler.hpp"

namespace renderer {

namespace {

std::unexpected<RenderError> Error(RenderErrorCode code, std::string detail)
{
    return std::unexpected(RenderError{.code = code, .detail = "BindlessTable: " + std::move(detail)});
}

/// The next generation after `generation`: never 0, which marks "no registration".
std::uint32_t NextGeneration(std::uint32_t generation) noexcept
{
    return generation == 0xFFFFFFFFU ? 1U : generation + 1U;
}

} // namespace

bool BindlessTable::SlotPool::Take(std::uint32_t& index) noexcept
{
    if (!freeList.empty()) {
        index = freeList.back();
        freeList.pop_back();
    } else if (used < capacity) {
        index = used++;
        generation.push_back(1); // the first registration of a slot is generation 1
    } else {
        return false;
    }
    ++live;
    return true;
}

bool BindlessTable::SlotPool::IsAlive(std::uint32_t index, std::uint32_t gen) const noexcept
{
    if (gen == 0 || index >= generation.size() || generation[index] != gen) {
        return false;
    }
    // A retired slot has already moved on to the next generation, so a matching generation means live;
    // one that sits in the free list is handed out again only after Take() - never alive in between.
    return std::ranges::none_of(retired, [index](const Retired& entry) { return entry.index == index; }) &&
           std::ranges::find(freeList, index) == freeList.end();
}

void BindlessTable::SlotPool::Retire(std::uint32_t index, std::uint64_t reusableAtFrame)
{
    generation[index] = NextGeneration(generation[index]);
    retired.push_back(Retired{.index = index, .reusableAtFrame = reusableAtFrame});
    --live;
}

void BindlessTable::SlotPool::Recycle(std::uint64_t frame)
{
    std::size_t ready = 0;
    while (ready < retired.size() && retired[ready].reusableAtFrame <= frame) {
        freeList.push_back(retired[ready].index);
        ++ready;
    }
    retired.erase(retired.begin(), retired.begin() + static_cast<std::ptrdiff_t>(ready));
}

std::expected<BindlessTable, RenderError>
// TODO: split this function
// NOLINTNEXTLINE(readability-function-cognitive-complexity)
BindlessTable::Create(RenderDevice& device, const ParameterLayoutDesc& layout, const BindlessTableDesc& desc)
{
    const BindlessCapabilities capabilities = device.GetBindlessCapabilities();
    if (!capabilities.supported) {
        return Error(
            RenderErrorCode::Unsupported,
            "this device has no descriptor indexing support; use the bound (M5) material path instead"
        );
    }
    if (desc.framesInFlight == 0) {
        return Error(RenderErrorCode::InitializationFailed, "framesInFlight must be at least 1");
    }

    // The shape of a bindless table: exactly one SampledImage array, at most one Sampler array.
    ParameterLayoutDesc patched = layout;
    patched.updateAfterBind = true;
    const DescriptorBindingDesc* textureBinding = nullptr;
    const DescriptorBindingDesc* samplerBinding = nullptr;
    for (DescriptorBindingDesc& binding : patched.bindings) {
        if (binding.type == DescriptorType::UniformBuffer) {
            return Error(
                RenderErrorCode::InitializationFailed,
                "'" + binding.name + "' is a uniform buffer; a bindless table holds only textures and samplers"
            );
        }
        const bool isTexture = binding.type == DescriptorType::SampledImage;
        const DescriptorBindingDesc*& slot = isTexture ? textureBinding : samplerBinding;
        if (slot != nullptr) {
            return Error(
                RenderErrorCode::InitializationFailed,
                std::string("more than one ") + (isTexture ? "texture" : "sampler") + " array in the block"
            );
        }
        if (binding.count == 1) {
            return Error(
                RenderErrorCode::InitializationFailed,
                "'" + binding.name + "' is not an array (declare it as T name[N] or T name[])"
            );
        }
        if (binding.count == 0) {
            binding.count = isTexture ? desc.maxTextures : desc.maxSamplers; // unsized: the table decides
        }
        const std::uint32_t limit = isTexture ? capabilities.maxTextures : capabilities.maxSamplers;
        if (binding.count == 0 || binding.count > limit) {
            return Error(
                RenderErrorCode::Unsupported,
                "'" + binding.name + "' would hold " + std::to_string(binding.count) +
                    " descriptors, the device hosts 1.." + std::to_string(limit)
            );
        }
        slot = &binding;
    }
    if (textureBinding == nullptr) {
        return Error(RenderErrorCode::InitializationFailed, "the block has no texture array");
    }

    BindlessTable table;
    table.m_framesInFlight = desc.framesInFlight;
    table.m_textures.binding = textureBinding->binding;
    table.m_textures.capacity = textureBinding->count;
    if (samplerBinding != nullptr) {
        table.m_samplers.binding = samplerBinding->binding;
        table.m_samplers.capacity = samplerBinding->count;
    }

    auto parameterLayout = device.CreateParameterLayout(patched);
    if (!parameterLayout) {
        return std::unexpected(std::move(parameterLayout.error()));
    }
    table.m_layout = std::move(*parameterLayout);
    auto block = device.CreateParameterBlock(table.m_layout);
    if (!block) {
        return std::unexpected(std::move(block.error()));
    }
    table.m_block = std::move(*block);
    return table;
}

std::expected<TextureHandle, RenderError> BindlessTable::RegisterTexture(const Image& image) noexcept
{
    if (!IsValid()) {
        return Error(RenderErrorCode::InitializationFailed, "RegisterTexture() on an invalid table");
    }
    std::uint32_t index = 0;
    if (!m_textures.Take(index)) {
        return Error(
            RenderErrorCode::OutOfMemory,
            "the texture table is full (" + std::to_string(m_textures.capacity) + " slots)"
        );
    }
    if (auto written = m_block.SetTexture(m_textures.binding, image, index); !written) {
        --m_textures.live;
        m_textures.freeList.push_back(index); // nothing was written; the slot is free again
        return std::unexpected(std::move(written.error()));
    }
    return TextureHandle{.index = index, .generation = m_textures.generation[index]};
}

std::expected<SamplerHandle, RenderError> BindlessTable::RegisterSampler(const Sampler& sampler) noexcept
{
    if (!IsValid()) {
        return Error(RenderErrorCode::InitializationFailed, "RegisterSampler() on an invalid table");
    }
    if (m_samplers.capacity == 0) {
        return Error(RenderErrorCode::InitializationFailed, "the shader's bindless block has no sampler array");
    }
    std::uint32_t index = 0;
    if (!m_samplers.Take(index)) {
        return Error(
            RenderErrorCode::OutOfMemory,
            "the sampler table is full (" + std::to_string(m_samplers.capacity) + " slots)"
        );
    }
    if (auto written = m_block.SetSampler(m_samplers.binding, sampler, index); !written) {
        --m_samplers.live;
        m_samplers.freeList.push_back(index);
        return std::unexpected(std::move(written.error()));
    }
    return SamplerHandle{.index = index, .generation = m_samplers.generation[index]};
}

std::expected<void, RenderError> BindlessTable::Unregister(TextureHandle handle) noexcept
{
    if (!IsAlive(handle)) {
        return Error(
            RenderErrorCode::InitializationFailed,
            "Unregister(): the texture handle is not alive (stale, retired or invalid)"
        );
    }
    m_textures.Retire(handle.index, m_frame + m_framesInFlight);
    return {};
}

std::expected<void, RenderError> BindlessTable::Unregister(SamplerHandle handle) noexcept
{
    if (!IsAlive(handle)) {
        return Error(
            RenderErrorCode::InitializationFailed,
            "Unregister(): the sampler handle is not alive (stale, retired or invalid)"
        );
    }
    m_samplers.Retire(handle.index, m_frame + m_framesInFlight);
    return {};
}

bool BindlessTable::IsAlive(TextureHandle handle) const noexcept
{
    return IsValid() && m_textures.IsAlive(handle.index, handle.generation);
}

bool BindlessTable::IsAlive(SamplerHandle handle) const noexcept
{
    return IsValid() && m_samplers.IsAlive(handle.index, handle.generation);
}

void BindlessTable::BeginFrame() noexcept
{
    ++m_frame;
    m_textures.Recycle(m_frame);
    m_samplers.Recycle(m_frame);
}

std::uint32_t BindlessTable::GetTextureCount() const noexcept
{
    return m_textures.live;
}

std::uint32_t BindlessTable::GetSamplerCount() const noexcept
{
    return m_samplers.live;
}

std::uint32_t BindlessTable::GetPendingCount() const noexcept
{
    return static_cast<std::uint32_t>(m_textures.retired.size() + m_samplers.retired.size());
}

} // namespace renderer
