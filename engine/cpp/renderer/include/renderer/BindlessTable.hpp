#ifndef COREVERSE_RENDERER_RENDERER_BINDLESSTABLE_HPP
#define COREVERSE_RENDERER_RENDERER_BINDLESSTABLE_HPP

#include <cstdint>
#include <expected>
#include <vector>

#include "renderer/ParameterBlock.hpp"
#include "renderer/ParameterLayout.hpp"
#include "renderer/RenderError.hpp"

namespace renderer {

class Image;
class RenderDevice;
class Sampler;

/// A reference to something registered in a BindlessTable: the slot number a shader indexes with
/// (`index`) plus a `generation` that changes every time the slot is given to something else, so a
/// stale handle is recognised instead of silently naming the new occupant. A default handle
/// (generation 0) is invalid; the first registration of every slot has generation 1.
///
/// Texture and sampler handles are distinct types, so one cannot be passed for the other.
template <typename Tag> struct BindlessHandle {
    std::uint32_t index = 0;
    std::uint32_t generation = 0;

    [[nodiscard]] constexpr bool IsValid() const noexcept
    {
        return generation != 0;
    }

    friend constexpr bool operator==(const BindlessHandle&, const BindlessHandle&) noexcept = default;
};

struct TextureHandleTag;
struct SamplerHandleTag;
using TextureHandle = BindlessHandle<TextureHandleTag>;
using SamplerHandle = BindlessHandle<SamplerHandleTag>;

struct BindlessTableDesc {
    /// Slots in the texture table when the shader leaves the array unsized (`Texture2D textures[]`);
    /// ignored for a fixed-size array. At most RenderDevice::GetBindlessCapabilities().maxTextures.
    std::uint32_t maxTextures = 4096;

    /// Same for the sampler table; ignored for a fixed-size array, which is what the built-in
    /// bindless shader uses (kBindlessSamplerCapacity).
    std::uint32_t maxSamplers = 64;

    /// The frame-in-flight count of the FrameSync that drives the frames (FrameSync::GetFramesInFlight()):
    /// a slot freed by Unregister...() is not given out again until that many BeginFrame() calls
    /// have passed, so frames still executing on the GPU never see their descriptor change.
    std::uint32_t framesInFlight = 2;
};

/// The global texture and sampler tables of bindless rendering: ONE descriptor set holding every
/// registered texture and sampler, bound once per frame, indexed by plain integers in the shader
/// (see material_bindless.slang). A material stores the indices of its textures instead of its own
/// descriptors, so drawing with a different material rebinds nothing.
///
/// RegisterTexture()/RegisterSampler() write an image or sampler into a free slot of the live
/// set (update-after-bind: no need to wait for the GPU) and return a handle whose `index` goes into
/// the material's uniform data. Unregister...() retires the slot; it becomes reusable once every frame
/// that may still read it has finished, which BeginFrame() tracks - call it once per frame, right after
/// FrameSync::BeginFrame(). Until then the old descriptor stays untouched, so frames in flight keep
/// drawing with the old texture; a shader must of course not read a slot after its Unregister call
/// *takes effect*, i.e. frames recorded afterwards must stop using the index.
///
/// The table does not own what is registered: an Image or Sampler must stay alive until the slot has
/// been recycled (the retirement delay, not just the Unregister call, ends the GPU's use of it).
///
/// The layout is built from the shader's reflection (ParameterBlockReflection::layout of the
/// bindless block), so binding numbers and array lengths come from the shader, never from constants
/// in the renderer; an unsized array gets `maxTextures`/`maxSamplers` slots, a fixed one keeps its
/// length. The block must consist of one SampledImage array and optionally one Sampler array.
///
/// Not thread-safe. Needs RenderDevice::GetBindlessCapabilities().supported; Create() reports
/// RenderErrorCode::Unsupported otherwise, which is the signal to take the M5 (bound) path.
/// Destroy it before the device's Shutdown().
class BindlessTable
{
public:
    BindlessTable() noexcept = default;
    ~BindlessTable() = default;

    BindlessTable(const BindlessTable&) = delete;
    BindlessTable& operator=(const BindlessTable&) = delete;
    BindlessTable(BindlessTable&&) noexcept = default;
    BindlessTable& operator=(BindlessTable&&) noexcept = default;

    /// Creates the table from the reflection of a bindless ParameterBlock (`layout` is
    /// ParameterBlockReflection::layout). Fails with Unsupported without descriptor indexing or when
    /// the requested sizes exceed the device's limits, and with InitializationFailed when the layout is
    /// not a bindless table (no sampled image array, two image arrays, a uniform buffer, ...).
    [[nodiscard]] static std::expected<BindlessTable, RenderError>
    Create(RenderDevice& device, const ParameterLayoutDesc& layout, const BindlessTableDesc& desc);

    [[nodiscard]] bool IsValid() const noexcept
    {
        return m_block.IsValid();
    }

    /// Puts `image` (ImageUsage::Sampled) into a free texture slot. OutOfMemory when the table is full.
    [[nodiscard]] std::expected<TextureHandle, RenderError> RegisterTexture(const Image& image) noexcept;

    /// Puts `sampler` into a free sampler slot. OutOfMemory when the table is full.
    [[nodiscard]] std::expected<SamplerHandle, RenderError> RegisterSampler(const Sampler& sampler) noexcept;

    /// Retires the slot. The handle is invalid at once (IsAlive() turns false, a second Unregister is an
    /// error); the slot itself is reused after framesInFlight BeginFrame() calls.
    [[nodiscard]] std::expected<void, RenderError> Unregister(TextureHandle handle) noexcept;
    [[nodiscard]] std::expected<void, RenderError> Unregister(SamplerHandle handle) noexcept;

    /// True while `handle` names a live registration (right generation, not retired).
    [[nodiscard]] bool IsAlive(TextureHandle handle) const noexcept;
    [[nodiscard]] bool IsAlive(SamplerHandle handle) const noexcept;

    /// Starts a frame: recycles every slot whose retirement has been outlived by framesInFlight frames.
    /// Call once per frame after FrameSync::BeginFrame().
    void BeginFrame() noexcept;

    /// The ParameterLayout to hand to GraphicsPipelineDesc::parameterLayouts (as the element at the
    /// bindless block's set) and the block to bind with CommandBuffer::BindParameterBlock().
    [[nodiscard]] const ParameterLayout& GetLayout() const noexcept
    {
        return m_layout;
    }
    [[nodiscard]] const ParameterBlock& GetParameterBlock() const noexcept
    {
        return m_block;
    }

    [[nodiscard]] std::uint32_t GetTextureCapacity() const noexcept
    {
        return m_textures.capacity;
    }
    [[nodiscard]] std::uint32_t GetSamplerCapacity() const noexcept
    {
        return m_samplers.capacity;
    }
    /// Live registrations / slots waiting for their retirement to pass.
    [[nodiscard]] std::uint32_t GetTextureCount() const noexcept;
    [[nodiscard]] std::uint32_t GetSamplerCount() const noexcept;
    [[nodiscard]] std::uint32_t GetPendingCount() const noexcept;

private:
    /// Slot bookkeeping of one table (textures or samplers).
    struct SlotPool {
        struct Retired {
            std::uint32_t index = 0;
            std::uint64_t reusableAtFrame = 0;
        };

        std::uint32_t binding = 0;
        std::uint32_t capacity = 0;
        std::uint32_t used = 0;                ///< Slots handed out so far (never given back, only recycled).
        std::vector<std::uint32_t> generation; ///< Per slot; 0 only for a slot never handed out.
        std::vector<std::uint32_t> freeList;   ///< Slots ready to be handed out again.
        std::vector<Retired> retired;          ///< Oldest first.
        std::uint32_t live = 0;

        /// A slot to register into, or false when the table is full.
        [[nodiscard]] bool Take(std::uint32_t& index) noexcept;
        [[nodiscard]] bool IsAlive(std::uint32_t index, std::uint32_t gen) const noexcept;
        /// Retires a live slot; its generation changes at once.
        void Retire(std::uint32_t index, std::uint64_t reusableAtFrame);
        void Recycle(std::uint64_t frame);
    };

    ParameterLayout m_layout;
    ParameterBlock m_block;
    SlotPool m_textures;
    SlotPool m_samplers;
    std::uint32_t m_framesInFlight = 2;
    std::uint64_t m_frame = 0;
};

} // namespace renderer

#endif // COREVERSE_RENDERER_RENDERER_BINDLESSTABLE_HPP
