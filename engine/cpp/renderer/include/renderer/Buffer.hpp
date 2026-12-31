#ifndef COREVERSE_RENDERER_RENDERER_BUFFER_HPP
#define COREVERSE_RENDERER_RENDERER_BUFFER_HPP

#include <cstddef>
#include <cstdint>
#include <expected>

#include "renderer/RenderError.hpp"

namespace renderer {

class RenderDevice;

/// Bitmask describing what a buffer will be used for. Covers only the
/// handful of uses every backend supports the same way — anything more
/// exotic goes through the escape hatch on the concrete RenderDevice,
/// not through this enum (see RenderDevice.hpp's class comment).
///
/// TransferDst is what RenderDevice::UploadBuffer() and CopyBuffer() need on the buffer they
/// write to, TransferSrc what CopyBuffer() needs on the buffer it reads from; a buffer that is
/// only ever written with Buffer::Write() needs neither.
enum class BufferUsage : std::uint32_t {
    None = 0,
    VertexBuffer = 1U << 0,
    IndexBuffer = 1U << 1,
    UniformBuffer = 1U << 2,
    TransferSrc = 1U << 3,
    TransferDst = 1U << 4,
};

constexpr BufferUsage operator|(BufferUsage lhs, BufferUsage rhs) noexcept
{
    return static_cast<BufferUsage>(static_cast<std::uint32_t>(lhs) | static_cast<std::uint32_t>(rhs));
}

constexpr bool HasFlag(BufferUsage value, BufferUsage flag) noexcept
{
    return (static_cast<std::uint32_t>(value) & static_cast<std::uint32_t>(flag)) != 0;
}

/// Where a buffer's memory should live: device-local for the GPU to read fastest, or host-visible
/// for direct CPU access in one direction or the other.
enum class BufferMemoryUsage {
    /// Device-local; the CPU cannot touch it (Buffer::Write()/Read() return Unsupported). Fill it
    /// with RenderDevice::UploadBuffer() (CPU data, through a staging buffer) or CopyBuffer()
    /// (from another buffer) - the buffer needs BufferUsage::TransferDst for that. This is where
    /// static vertex/index data belongs.
    GpuOnly,
    CpuToGpu, ///< Host-visible, optimized for sequential CPU writes (per-frame data).
    GpuToCpu, ///< Host-visible, optimized for CPU reads (readback).
};

struct BufferDesc {
    std::size_t size = 0;
    BufferUsage usage = BufferUsage::None;
    BufferMemoryUsage memoryUsage = BufferMemoryUsage::GpuOnly;
};

/// Move-only RAII handle to a GPU buffer. Construction happens through
/// RenderDevice::CreateBuffer(); the destructor releases the backend
/// resource automatically, so there is no explicit Destroy() to forget
/// or call twice.
///
/// A Buffer must be destroyed before the RenderDevice that created it
/// calls Shutdown() — same ordering rule as any other device-owned
/// resource; the device does not track buffers it handed out, so
/// nothing else enforces this.
class Buffer
{
public:
    Buffer() noexcept = default;
    ~Buffer();

    Buffer(const Buffer&) = delete;
    Buffer& operator=(const Buffer&) = delete;

    Buffer(Buffer&& other) noexcept;
    Buffer& operator=(Buffer&& other) noexcept;

    [[nodiscard]] std::size_t GetSize() const noexcept
    {
        return m_size;
    }

    [[nodiscard]] bool IsValid() const noexcept
    {
        return m_nativeHandle != nullptr;
    }

    /// Copies `size` bytes from `data` into the buffer at byte `offset`. Only valid for
    /// host-visible buffers (BufferMemoryUsage::CpuToGpu / GpuToCpu); a GpuOnly buffer
    /// returns RenderErrorCode::Unsupported (use RenderDevice::UploadBuffer()). The range must lie
    /// inside the buffer. The caller must make sure the GPU is not still reading the range (write
    /// before the frame that uses it, or double-buffer) - there is no staging or synchronization
    /// here.
    [[nodiscard]] std::expected<void, RenderError>
    Write(const void* data, std::size_t size, std::size_t offset = 0) noexcept;

    /// Copies `size` bytes starting at byte `offset` out of the buffer into `data`. Same rules as
    /// Write(): host-visible buffers only (GpuOnly returns Unsupported - copy it into a GpuToCpu
    /// buffer with RenderDevice::CopyBuffer() first), range inside the buffer, and the GPU must be
    /// done writing the range (UploadBuffer()/CopyBuffer() return only after the copy finished, a
    /// frame's results are there once its fence has signaled / after WaitIdle()).
    [[nodiscard]] std::expected<void, RenderError>
    Read(void* data, std::size_t size, std::size_t offset = 0) const noexcept;

    /// Backend-owned opaque resource pointer. Not for general use — it
    /// exists so a concrete backend's own APIs (e.g. a Vulkan command
    /// recording call needing the underlying VkBuffer) can retrieve it
    /// through their own accessor after checking RenderDevice::GetAPI().
    [[nodiscard]] void* GetNativeHandle() const noexcept
    {
        return m_nativeHandle;
    }

private:
    friend class RenderDevice;

    Buffer(RenderDevice* device, void* nativeHandle, std::size_t size) noexcept
        : m_device(device), m_nativeHandle(nativeHandle), m_size(size)
    {}

    void Release() noexcept;

    RenderDevice* m_device = nullptr;
    void* m_nativeHandle = nullptr;
    std::size_t m_size = 0;
};

} // namespace renderer

#endif // COREVERSE_RENDERER_RENDERER_BUFFER_HPP
