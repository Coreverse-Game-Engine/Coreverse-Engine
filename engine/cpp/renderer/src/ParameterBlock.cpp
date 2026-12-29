#include "renderer/ParameterBlock.hpp"

#include <string>

#include "renderer/Buffer.hpp"
#include "renderer/Image.hpp"
#include "renderer/RenderDevice.hpp"
#include "renderer/Sampler.hpp"

namespace renderer {

namespace {

std::unexpected<RenderError> Invalid(std::string detail)
{
    return std::unexpected(RenderError{.code = RenderErrorCode::InitializationFailed, .detail = std::move(detail)});
}

const char* TypeName(DescriptorType type) noexcept
{
    switch (type) {
        case DescriptorType::UniformBuffer:
            return "a uniform buffer";
        case DescriptorType::SampledImage:
            return "a sampled image";
        case DescriptorType::Sampler:
            return "a sampler";
    }
    return "an unknown descriptor";
}

std::string ElementMessage(const char* setter, std::uint32_t binding, std::uint32_t element, std::uint32_t count)
{
    return std::string(setter) + "(): array element " + std::to_string(element) + " is out of range, binding " +
           std::to_string(binding) + " holds " + std::to_string(count) + " descriptor" + (count == 1 ? "" : "s");
}

} // namespace

ParameterBlock::~ParameterBlock()
{
    Release();
}

ParameterBlock::ParameterBlock(ParameterBlock&& other) noexcept
    : m_device(other.m_device), m_nativeHandle(other.m_nativeHandle), m_desc(std::move(other.m_desc))
{
    other.m_device = nullptr;
    other.m_nativeHandle = nullptr;
    other.m_desc = {};
}

ParameterBlock& ParameterBlock::operator=(ParameterBlock&& other) noexcept
{
    if (this != &other) {
        Release();
        m_device = other.m_device;
        m_nativeHandle = other.m_nativeHandle;
        m_desc = std::move(other.m_desc);
        other.m_device = nullptr;
        other.m_nativeHandle = nullptr;
        other.m_desc = {};
    }
    return *this;
}

void ParameterBlock::Release() noexcept
{
    if (m_nativeHandle != nullptr && m_device != nullptr) {
        m_device->ReleaseParameterBlock(m_nativeHandle);
    }
    m_nativeHandle = nullptr;
    m_device = nullptr;
    m_desc = {};
}

std::expected<void, RenderError> ParameterBlock::SetBuffer(
    std::uint32_t binding, const Buffer& buffer, std::size_t offset, std::size_t size, std::uint32_t arrayElement
) noexcept
{
    if (m_device == nullptr || m_nativeHandle == nullptr) {
        return Invalid("SetBuffer() called on an invalid ParameterBlock");
    }
    const DescriptorBindingDesc* slot = m_desc.Find(binding);
    if (slot == nullptr) {
        return Invalid("SetBuffer(): the layout has no binding " + std::to_string(binding));
    }
    if (slot->type != DescriptorType::UniformBuffer) {
        return Invalid("SetBuffer(): binding " + std::to_string(binding) + " is " + TypeName(slot->type));
    }
    if (arrayElement >= slot->count) {
        return Invalid(ElementMessage("SetBuffer", binding, arrayElement, slot->count));
    }
    if (!buffer.IsValid() || RenderDevice::DeviceOf(buffer) != m_device) {
        return Invalid("SetBuffer() needs a valid Buffer created by the same device");
    }
    if (offset > buffer.GetSize()) {
        return Invalid("SetBuffer(): offset is past the end of the buffer");
    }
    const std::size_t range = size == kWholeBuffer ? buffer.GetSize() - offset : size;
    if (range == 0 || range > buffer.GetSize() - offset) {
        return Invalid("SetBuffer(): the range is empty or does not fit into the buffer");
    }
    return m_device->UpdateParameterBlockBuffer(m_nativeHandle, binding, arrayElement, buffer, offset, range);
}

std::expected<void, RenderError>
ParameterBlock::SetTexture(std::uint32_t binding, const Image& image, std::uint32_t arrayElement) noexcept
{
    if (m_device == nullptr || m_nativeHandle == nullptr) {
        return Invalid("SetTexture() called on an invalid ParameterBlock");
    }
    const DescriptorBindingDesc* slot = m_desc.Find(binding);
    if (slot == nullptr) {
        return Invalid("SetTexture(): the layout has no binding " + std::to_string(binding));
    }
    if (slot->type != DescriptorType::SampledImage) {
        return Invalid("SetTexture(): binding " + std::to_string(binding) + " is " + TypeName(slot->type));
    }
    if (arrayElement >= slot->count) {
        return Invalid(ElementMessage("SetTexture", binding, arrayElement, slot->count));
    }
    if (!image.IsValid() || RenderDevice::DeviceOf(image) != m_device) {
        return Invalid("SetTexture() needs a valid Image created by the same device");
    }
    return m_device->UpdateParameterBlockImage(m_nativeHandle, binding, arrayElement, image);
}

std::expected<void, RenderError>
ParameterBlock::SetSampler(std::uint32_t binding, const Sampler& sampler, std::uint32_t arrayElement) noexcept
{
    if (m_device == nullptr || m_nativeHandle == nullptr) {
        return Invalid("SetSampler() called on an invalid ParameterBlock");
    }
    const DescriptorBindingDesc* slot = m_desc.Find(binding);
    if (slot == nullptr) {
        return Invalid("SetSampler(): the layout has no binding " + std::to_string(binding));
    }
    if (slot->type != DescriptorType::Sampler) {
        return Invalid("SetSampler(): binding " + std::to_string(binding) + " is " + TypeName(slot->type));
    }
    if (arrayElement >= slot->count) {
        return Invalid(ElementMessage("SetSampler", binding, arrayElement, slot->count));
    }
    if (!sampler.IsValid() || RenderDevice::DeviceOf(sampler) != m_device) {
        return Invalid("SetSampler() needs a valid Sampler created by the same device");
    }
    return m_device->UpdateParameterBlockSampler(m_nativeHandle, binding, arrayElement, sampler);
}

} // namespace renderer
