#ifndef COREVERSE_RENDERER_RENDERER_PARAMETERBLOCK_HPP
#define COREVERSE_RENDERER_RENDERER_PARAMETERBLOCK_HPP

#include <cstddef>
#include <cstdint>
#include <expected>
#include <utility>

#include "renderer/ParameterLayout.hpp"
#include "renderer/RenderError.hpp"

namespace renderer {

class Buffer;
class Image;
class RenderDevice;
class Sampler;

/// "Use the rest of the buffer" for ParameterBlock::SetBuffer()'s `size`.
inline constexpr std::size_t kWholeBuffer = ~std::size_t{0};

/// Move-only RAII handle to one descriptor set: the resources one Slang `ParameterBlock<T>` binds
/// at once. Created against a ParameterLayout, filled with SetBuffer()/SetTexture()/SetSampler(),
/// bound with CommandBuffer::BindParameterBlock().
///
/// There are two kinds, told apart by who owns the memory behind them:
///  * RenderDevice::CreateParameterBlock() - a long-lived block (a material). Freed when the
///    object is destroyed.
///  * FrameSync::AllocateParameterBlock() - a per-frame block (camera/frame data). It comes from
///    the frame's own pool, which is reset wholesale when that in-flight slot is reused, so it is
///    only valid for the frame it was allocated in: do not keep it, do not bind it in a later
///    frame. Destroying the object is still correct (and free).
///
/// A block does not own what it points at. The buffers, images and samplers passed to the Set*()
/// calls must stay alive until the GPU has finished every frame that bound the block. Updating a
/// long-lived block that a pending frame still uses is a race the caller must avoid (write a new
/// block, or wait for the frame - FrameSync does); per-frame blocks are written before use, which
/// is always safe.
///
/// Every binding of the layout must be written before the block is bound; binding a half-written
/// block is reported as an error instead of being left to the GPU. (A block of an updateAfterBind
/// layout - BindlessTable's - is the exception: its bindings are partially bound by design, so it
/// may be bound with any number of elements written, and elements may be rewritten at any time as
/// long as the GPU is not reading the one being written. Only BindlessTable should do that.)
class ParameterBlock
{
public:
    ParameterBlock() noexcept = default;
    ~ParameterBlock();

    ParameterBlock(const ParameterBlock&) = delete;
    ParameterBlock& operator=(const ParameterBlock&) = delete;

    ParameterBlock(ParameterBlock&& other) noexcept;
    ParameterBlock& operator=(ParameterBlock&& other) noexcept;

    [[nodiscard]] bool IsValid() const noexcept
    {
        return m_nativeHandle != nullptr;
    }

    /// The layout description this block was created against.
    [[nodiscard]] const ParameterLayoutDesc& GetLayoutDesc() const noexcept
    {
        return m_desc;
    }

    /// Points a UniformBuffer binding at `size` bytes of `buffer` starting at `offset`
    /// (kWholeBuffer = to the end). The buffer needs BufferUsage::UniformBuffer; `offset` must be a
    /// multiple of RenderDevice::GetUniformBufferAlignment() and the range at most
    /// RenderDevice::GetMaxUniformBufferRange(). `arrayElement` selects the element of an array
    /// binding (DescriptorBindingDesc::count > 1); it must be 0 for a plain binding.
    [[nodiscard]] std::expected<void, RenderError> SetBuffer(
        std::uint32_t binding,
        const Buffer& buffer,
        std::size_t offset = 0,
        std::size_t size = kWholeBuffer,
        std::uint32_t arrayElement = 0
    ) noexcept;

    /// Points a SampledImage binding (element `arrayElement` of it) at `image` (needs
    /// ImageUsage::Sampled; read in its resting layout, so it must not be in the middle of an upload).
    [[nodiscard]] std::expected<void, RenderError>
    SetTexture(std::uint32_t binding, const Image& image, std::uint32_t arrayElement = 0) noexcept;

    /// Points a Sampler binding (element `arrayElement` of it) at `sampler`.
    [[nodiscard]] std::expected<void, RenderError>
    SetSampler(std::uint32_t binding, const Sampler& sampler, std::uint32_t arrayElement = 0) noexcept;

    /// Backend-owned opaque handle; same contract as Buffer::GetNativeHandle().
    [[nodiscard]] void* GetNativeHandle() const noexcept
    {
        return m_nativeHandle;
    }

private:
    friend class RenderDevice;

    ParameterBlock(RenderDevice* device, void* nativeHandle, ParameterLayoutDesc desc) noexcept
        : m_device(device), m_nativeHandle(nativeHandle), m_desc(std::move(desc))
    {}

    void Release() noexcept;

    RenderDevice* m_device = nullptr;
    void* m_nativeHandle = nullptr;
    ParameterLayoutDesc m_desc;
};

} // namespace renderer

#endif // COREVERSE_RENDERER_RENDERER_PARAMETERBLOCK_HPP
