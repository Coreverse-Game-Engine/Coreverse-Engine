#ifndef COREVERSE_RENDERER_RENDERER_UNIFORMRING_HPP
#define COREVERSE_RENDERER_RENDERER_UNIFORMRING_HPP

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <expected>
#include <type_traits>
#include <vector>

#include "renderer/Buffer.hpp"
#include "renderer/RenderError.hpp"

namespace renderer {

class RenderDevice;

struct UniformRingDesc {
    /// Bytes available to one frame in flight. Everything a frame allocates (camera, per-object
    /// data, ...) must fit, padding for alignment included. Rounded up to the device's uniform
    /// offset alignment.
    std::size_t sizePerFrame = std::size_t{64} * 1024;

    /// Number of frames in flight the ring serves: the FrameSync's GetFramesInFlight(). One region
    /// per frame, so the CPU never overwrites data the GPU may still be reading.
    std::uint32_t frameCount = 2;
};

/// A piece of the ring: a uniform buffer range to hand to ParameterBlock::SetBuffer().
struct UniformSlice {
    const Buffer* buffer = nullptr; ///< The ring's buffer; owned by the UniformRing.
    std::size_t offset = 0;         ///< Aligned to the device's uniform offset alignment.
    std::size_t size = 0;           ///< Exactly the size that was asked for.
};

/// Per-frame-in-flight bump allocator for small uniform data - the "uniform ring" behind frame and
/// per-object constant buffers. One host-visible buffer is split into `frameCount` equal regions;
/// BeginFrame(frameIndex) restarts the region of that frame (the FrameSync has just waited for the
/// GPU to finish the frame that used it, so overwriting is safe) and Allocate()/Push() hand out
/// aligned slices of it. Nothing is ever freed individually.
///
/// A slice is valid for the frame it was allocated in. Allocation is not thread-safe; use one ring
/// per recording thread, or serialize.
///
/// The UniformRing owns its Buffer, so it must be destroyed before the device's Shutdown(), and a
/// moved-from or destroyed ring invalidates the `buffer` pointers of its slices.
class UniformRing
{
public:
    UniformRing() noexcept = default;

    /// Creates the ring's buffer on `device`. Fails for a zero frame count or size, or a ring too
    /// big for the device.
    [[nodiscard]] static std::expected<UniformRing, RenderError>
    Create(RenderDevice& device, const UniformRingDesc& desc);

    UniformRing(const UniformRing&) = delete;
    UniformRing& operator=(const UniformRing&) = delete;
    UniformRing(UniformRing&&) noexcept = default;
    UniformRing& operator=(UniformRing&&) noexcept = default;
    ~UniformRing() = default;

    [[nodiscard]] bool IsValid() const noexcept
    {
        return m_buffer.IsValid();
    }

    /// Starts frame `frameIndex` (Frame::frameIndex): its region is empty again. Call it once per
    /// frame, right after FrameSync::BeginFrame(). An out-of-range index is ignored (and every
    /// later Allocate() of that frame fails) rather than corrupting another frame's region.
    void BeginFrame(std::uint32_t frameIndex) noexcept;

    /// Reserves `size` bytes (rounded up internally to keep the next slice aligned) in the current
    /// frame's region. Fails with RenderErrorCode::OutOfMemory when the region is full, and for a
    /// size of zero or one over the device's maximum uniform buffer range.
    [[nodiscard]] std::expected<UniformSlice, RenderError> Allocate(std::size_t size) noexcept;

    /// Allocate() + copy `size` bytes from `data` into it.
    [[nodiscard]] std::expected<UniformSlice, RenderError> Push(const void* data, std::size_t size) noexcept;

    /// Push() of one trivially copyable value, e.g. a struct mirroring a Slang uniform struct.
    template <typename T> [[nodiscard]] std::expected<UniformSlice, RenderError> Push(const T& value) noexcept
    {
        static_assert(std::is_trivially_copyable_v<T>, "a uniform struct must be trivially copyable");
        return Push(&value, sizeof(T));
    }

    /// The device's uniform offset alignment this ring uses.
    [[nodiscard]] std::size_t GetAlignment() const noexcept
    {
        return m_alignment;
    }

    /// Bytes of the current frame's region already handed out (alignment padding included).
    [[nodiscard]] std::size_t GetUsedBytes() const noexcept
    {
        return m_used;
    }

    /// Bytes available to one frame (after rounding).
    [[nodiscard]] std::size_t GetRegionSize() const noexcept
    {
        return m_regionSize;
    }

private:
    Buffer m_buffer;
    std::size_t m_regionSize = 0;
    std::size_t m_alignment = 1;
    std::size_t m_maxRange = 0;
    std::uint32_t m_frameCount = 0;
    std::uint32_t m_frame = 0;
    bool m_frameValid = false;
    std::size_t m_used = 0;
};

} // namespace renderer

#endif // COREVERSE_RENDERER_RENDERER_UNIFORMRING_HPP
