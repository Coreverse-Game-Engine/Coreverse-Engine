#include "renderer/UniformRing.hpp"

#include <algorithm>
#include <limits>
#include <string>
#include <utility>

#include "renderer/RenderDevice.hpp"

namespace renderer {

namespace {

constexpr std::size_t AlignUp(std::size_t value, std::size_t alignment) noexcept
{
    return (value + alignment - 1) / alignment * alignment;
}

std::unexpected<RenderError> Invalid(RenderErrorCode code, std::string detail)
{
    return std::unexpected(RenderError{.code = code, .detail = std::move(detail)});
}

} // namespace

std::expected<UniformRing, RenderError> UniformRing::Create(RenderDevice& device, const UniformRingDesc& desc)
{
    if (desc.frameCount == 0 || desc.sizePerFrame == 0) {
        return Invalid(
            RenderErrorCode::InitializationFailed, "UniformRing needs at least one frame and a non-zero size"
        );
    }
    const std::size_t alignment = device.GetUniformBufferAlignment() == 0 ? 1 : device.GetUniformBufferAlignment();
    const std::size_t region = AlignUp(desc.sizePerFrame, alignment);
    if (region > std::numeric_limits<std::size_t>::max() / desc.frameCount) {
        return Invalid(RenderErrorCode::InitializationFailed, "UniformRing size overflows");
    }

    BufferDesc bufferDesc;
    bufferDesc.size = region * desc.frameCount;
    bufferDesc.usage = BufferUsage::UniformBuffer;
    bufferDesc.memoryUsage = BufferMemoryUsage::CpuToGpu;
    auto buffer = device.CreateBuffer(bufferDesc);
    if (!buffer) {
        return std::unexpected(std::move(buffer.error()));
    }

    UniformRing ring;
    ring.m_buffer = std::move(*buffer);
    ring.m_regionSize = region;
    ring.m_alignment = alignment;
    ring.m_maxRange = device.GetMaxUniformBufferRange();
    ring.m_frameCount = desc.frameCount;
    return ring;
}

void UniformRing::BeginFrame(std::uint32_t frameIndex) noexcept
{
    m_used = 0;
    m_frame = frameIndex;
    m_frameValid = frameIndex < m_frameCount;
}

std::expected<UniformSlice, RenderError> UniformRing::Allocate(std::size_t size) noexcept
{
    if (!IsValid() || !m_frameValid) {
        return Invalid(
            RenderErrorCode::InitializationFailed, "UniformRing::Allocate() needs a valid ring and a BeginFrame() first"
        );
    }
    if (size == 0 || size > m_maxRange) {
        return Invalid(
            RenderErrorCode::InitializationFailed,
            "UniformRing::Allocate(): size is zero or above the device's uniform range"
        );
    }
    if (size > m_regionSize - m_used) {
        return Invalid(RenderErrorCode::OutOfMemory, "UniformRing: this frame's region is full");
    }
    const std::size_t offset = (static_cast<std::size_t>(m_frame) * m_regionSize) + m_used;
    // The next slice must start aligned; the last one may use the region's remainder unpadded.
    m_used = std::min(AlignUp(m_used + size, m_alignment), m_regionSize);
    return UniformSlice{.buffer = &m_buffer, .offset = offset, .size = size};
}

std::expected<UniformSlice, RenderError> UniformRing::Push(const void* data, std::size_t size) noexcept
{
    if (data == nullptr) {
        return Invalid(RenderErrorCode::InitializationFailed, "UniformRing::Push() needs data");
    }
    auto slice = Allocate(size);
    if (!slice) {
        return slice;
    }
    if (auto written = m_buffer.Write(data, size, slice->offset); !written) {
        return std::unexpected(std::move(written.error()));
    }
    return slice;
}

} // namespace renderer
