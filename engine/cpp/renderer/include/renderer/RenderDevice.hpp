#ifndef COREVERSE_RENDERER_RENDERER_RENDERDEVICE_HPP
#define COREVERSE_RENDERER_RENDERER_RENDERDEVICE_HPP

#include <cstddef>
#include <cstdint>
#include <expected>
#include <functional>
#include <span>
#include <string_view>

#include "renderer/BindlessCapabilities.hpp"
#include "renderer/Buffer.hpp"
#include "renderer/CommandBuffer.hpp"
#include "renderer/FrameSync.hpp"
#include "renderer/GraphicsAPI.hpp"
#include "renderer/GraphicsPipeline.hpp"
#include "renderer/Image.hpp"
#include "renderer/ParameterBlock.hpp"
#include "renderer/ParameterLayout.hpp"
#include "renderer/RenderError.hpp"
#include "renderer/Sampler.hpp"
#include "renderer/ShaderModule.hpp"
#include "renderer/Surface.hpp"
#include "renderer/Swapchain.hpp"

namespace renderer {

/// Abstract, backend-agnostic handle to a graphics device. Concrete
/// backends (VulkanRenderDevice, ...) own every API-specific resource
/// behind this interface; nothing declared here names a Vulkan/D3D/
/// Metal type, and no consumer of this header pulls one in transitively.
///
/// This is deliberately a *thin* common base, not a lowest-common-
/// denominator API: it only covers what every backend can do the same
/// way (report itself, tear itself down, allocate a buffer, create a
/// presentation surface, build a swapchain, keep frames in flight, record
/// and submit a minimal command buffer). Anything backend-specific stays out of this
/// interface entirely — callers who need it check GetAPI() and downcast
/// to the concrete backend type (e.g. VulkanRenderDevice::GetVkDevice())
/// rather than this class growing a GetNativeHandle()-style grab bag
/// that would have to be re-interpreted per backend anyway. That
/// downcast is the escape hatch: no backend's advanced functionality is
/// blocked by this abstraction existing.
///
/// Ownership: obtained via CreateRenderDevice() (RenderDeviceFactory.hpp)
/// as a std::unique_ptr<RenderDevice>. Non-copyable and non-movable —
/// it's used polymorphically through the base pointer, so neither
/// operation should be possible.
class RenderDevice
{
public:
    RenderDevice() = default;
    virtual ~RenderDevice() = default;

    RenderDevice(const RenderDevice&) = delete;
    RenderDevice& operator=(const RenderDevice&) = delete;
    RenderDevice(RenderDevice&&) = delete;
    RenderDevice& operator=(RenderDevice&&) = delete;

    /// Which backend this instance implements. Check this before
    /// downcasting to a concrete backend type for backend-specific
    /// functionality.
    [[nodiscard]] virtual GraphicsAPI GetAPI() const noexcept = 0;

    /// Human-readable name of the selected physical device (e.g. a GPU
    /// model string), for logging/diagnostics.
    [[nodiscard]] virtual std::string_view GetDeviceName() const noexcept = 0;

    /// Blocks until this device has finished all outstanding GPU work.
    /// Shutdown() calls this itself before releasing anything, and so do
    /// Swapchain::Recreate() and the FrameSync destructor; a caller that
    /// created its own backend-native sync objects (via the escape hatch)
    /// must call this before destroying those objects itself — this device
    /// has no way to track resources it didn't hand out.
    virtual void WaitIdle() noexcept = 0;

    /// Whether this device is running with the graphics API's validation
    /// layer active (Vulkan: VK_LAYER_KHRONOS_validation). Requested by
    /// the build (RENDERER_ENABLE_VALIDATION) and silently skipped when
    /// the layer is not installed, so this is the way to find out whether
    /// ValidationErrorCount() (Diagnostics.hpp) can actually catch anything.
    [[nodiscard]] virtual bool IsValidationEnabled() const noexcept
    {
        return false;
    }

    /// Severity of a message passed to a LogCallback — deliberately this
    /// library's own small enum rather than reusing some other crate's
    /// (e.g. cv-ffi's `Severity`, or a graphics-API-native one): renderer
    /// has no dependency on cv-ffi (see LogCallback's comment for why) and
    /// stays graphics-API-agnostic, so it can't reuse either. A caller that
    /// forwards these into another logging system maps this enum to that
    /// system's own severities — see ViewportRenderer::initialize() for the
    /// mapping into cv_ffi::Severity.
    enum class LogSeverity {
        Verbose,
        Info,
        Warning,
        Error,
    };

    /// Called for every backend log/validation message this device
    /// surfaces (Vulkan: every VK_EXT_debug_utils messenger callback this
    /// device's messenger is configured to receive — currently warnings and
    /// errors; see VulkanRenderDevice::SetupDebugMessenger for the exact
    /// filter. Informational/verbose driver chatter is filtered out before
    /// it ever reaches this callback, not silently dropped by it).
    /// Replaces any previously set
    /// callback; pass an empty std::function to stop receiving messages.
    ///
    /// This is a callback, not a dependency on any particular logging
    /// crate/library, on purpose: renderer is a standalone C++ library with
    /// no link to `ffi`/Rust (see the include/renderer/ directory's lack of
    /// any such include) — deliberately, so it stays usable outside an
    /// engine built around that logger (a headless tool, a future non-Rust
    /// host). The editor is what has an `ffi`-backed logger, so the editor
    /// is what supplies this callback; see ViewportRenderer::initialize().
    ///
    /// Called from whatever thread the backend's validation layer/driver
    /// calls its callback from — for Vulkan, that can be any thread the
    /// driver chooses, not necessarily the one that made the Vulkan call
    /// that triggered the message. A callback that touches anything not
    /// itself thread-safe must synchronize internally.
    ///
    /// The callback is not itself owned by/tied to any resource this device
    /// hands out — unlike Buffer/Surface/Swapchain/FrameSync, there is
    /// nothing here to release before Shutdown(); Shutdown() simply stops
    /// calling it (matching WaitIdle() having already drained in-flight
    /// backend work that could still produce messages).
    using LogCallback = std::function<void(LogSeverity severity, std::string_view message)>;
    virtual void SetLogCallback(LogCallback callback) noexcept = 0;

    /// Releases every backend resource this device owns. Safe to call
    /// more than once; the destructor calls it too, so an explicit call
    /// is only needed when teardown order must be controlled (e.g.
    /// before destroying a window this device's surface depends on).
    /// Every Buffer/Surface/Swapchain/FrameSync this device created must
    /// already be destroyed before this runs.
    virtual void Shutdown() noexcept = 0;

    /// Allocates a GPU buffer. The returned Buffer must be destroyed
    /// before this device's Shutdown() runs — same ordering rule as any
    /// other device-owned resource.
    [[nodiscard]] virtual std::expected<Buffer, RenderError> CreateBuffer(const BufferDesc& desc) noexcept = 0;

    /// Copies `size` bytes from CPU memory into `dst` at byte `dstOffset`, on the GPU, through an
    /// internal staging buffer: the way to fill a GpuOnly buffer (`dst` needs BufferUsage::TransferDst).
    /// Large uploads are split into staging-sized chunks transparently.
    ///
    /// Synchronous: it returns once the copy has finished on the GPU and the data is visible to
    /// everything submitted afterwards, so `data` may be freed or reused immediately and the buffer
    /// can be drawn from in the very next frame. That makes it the right call for loading time
    /// (meshes, constant tables) and the wrong one inside a frame - it stalls the calling thread
    /// for the duration of a GPU round trip. The caller must make sure the GPU is not still
    /// reading the destination range (same rule as Buffer::Write()). Like every call on this
    /// device it must come from the thread that drives the device. An empty upload (size 0) is a
    /// no-op; a range outside the buffer, a missing TransferDst, a null `data`, or a buffer of
    /// another device is an error.
    [[nodiscard]] virtual std::expected<void, RenderError>
    UploadBuffer(const Buffer& dst, const void* data, std::size_t size, std::size_t dstOffset = 0) noexcept = 0;

    /// Copies `size` bytes from `src` (needs BufferUsage::TransferSrc) to `dst` (needs TransferDst)
    /// on the GPU. Same synchronous contract as UploadBuffer(). Ranges inside the same buffer must
    /// not overlap. Typical use: read back a GpuOnly buffer by copying it into a GpuToCpu buffer and
    /// calling Buffer::Read() on that.
    [[nodiscard]] virtual std::expected<void, RenderError> CopyBuffer(
        const Buffer& src, const Buffer& dst, std::size_t size, std::size_t srcOffset = 0, std::size_t dstOffset = 0
    ) noexcept = 0;

    /// Creates a single-layer 2D image in device-local memory (ImageDesc has the rules; the Image
    /// class comment has the layout contract). Fails with Unsupported when the device cannot
    /// create that format/usage combination, with an error when the size or mip count is out of
    /// range (width, height >= 1, mipLevels <= FullMipChainLength, within the device's limits) or
    /// the usage is empty. Contents are undefined until UploadImage().
    [[nodiscard]] virtual std::expected<Image, RenderError> CreateImage(const ImageDesc& desc) noexcept = 0;

    /// Creates a sampler state object (see SamplerDesc). Rejects a maxLod below minLod, a negative
    /// minLod and a NaN anisotropy.
    [[nodiscard]] virtual std::expected<Sampler, RenderError> CreateSampler(const SamplerDesc& desc) noexcept = 0;

    /// Copies one mip level from CPU memory into `dst` (needs ImageUsage::TransferDst) through the
    /// staging buffer: `data` holds exactly image.GetMipSizeBytes(mipLevel) bytes, rows tightly
    /// packed, top row first, in the image's format. Replaces the whole level; levels not named are
    /// untouched. A level larger than the staging buffer is copied in bands of rows.
    ///
    /// Same synchronous contract as UploadBuffer(): returns once the copy is done and visible to
    /// everything submitted afterwards, so `data` can be freed at once; the image is back in its
    /// resting layout; the GPU must not still be reading the image; one thread. Wrong size, a level
    /// out of range, a missing TransferDst, null data, an empty Image or one of another device is
    /// an error.
    [[nodiscard]] virtual std::expected<void, RenderError>
    UploadImage(const Image& dst, const void* data, std::size_t size, std::uint32_t mipLevel = 0) noexcept = 0;

    /// Fills mip levels 1..N-1 of `image` from level 0 with successive 2:1 linear-filter blits
    /// (the level-0 contents must have been uploaded). The image needs both ImageUsage::TransferSrc
    /// and TransferDst and a format the device can blit with linear filtering (Unsupported
    /// otherwise). An image with a single level is a successful no-op. Same synchronous contract
    /// as UploadImage(). sRGB images are averaged in linear space.
    [[nodiscard]] virtual std::expected<void, RenderError> GenerateMips(const Image& image) noexcept = 0;

    /// Copies mip level `mipLevel` of `src` (needs ImageUsage::TransferSrc) into `dst` (needs
    /// BufferUsage::TransferDst) at byte `dstOffset`, tightly packed like UploadImage() expects
    /// it - the way to read an image back: copy into a GpuToCpu buffer, then Buffer::Read().
    /// `dstOffset` must be a multiple of 4 and of the format's bytes per pixel; the level must fit
    /// into the buffer. Same synchronous contract as CopyBuffer().
    [[nodiscard]] virtual std::expected<void, RenderError> CopyImageToBuffer(
        const Image& src, const Buffer& dst, std::uint32_t mipLevel = 0, std::size_t dstOffset = 0
    ) noexcept = 0;

    /// Creates a shader module from SPIR-V words (the Vulkan backend; other backends will take
    /// their own bytecode format here). The renderer checks the header (magic number, minimum size)
    /// and walks the instruction stream to learn the module's entry points - a malformed stream is
    /// rejected - but not the shader's contents: anything deeper is up to the driver and the
    /// validation layer. CreateGraphicsPipeline() later refuses an entry point name the module does
    /// not have, or one of the wrong stage. The words are copied, so the span need not outlive the
    /// call. The returned module must be destroyed before this device's Shutdown().
    [[nodiscard]] virtual std::expected<ShaderModule, RenderError>
    CreateShaderModule(std::span<const std::uint32_t> spirv) noexcept = 0;

    /// Compiles a graphics pipeline for rendering.md into `swapchain` (its color format and, if it
    /// has one, depth format). See GraphicsPipelineDesc. Returns RenderErrorCode::Unsupported
    /// if the device has no dynamic rendering.md (Vulkan 1.3). The pipeline must be destroyed
    /// before this device's Shutdown().
    [[nodiscard]] virtual std::expected<GraphicsPipeline, RenderError>
    CreateGraphicsPipeline(const Swapchain& swapchain, const GraphicsPipelineDesc& desc) noexcept = 0;

    /// Creates the backend's descriptor set layout for one ParameterLayoutDesc - normally one
    /// entry of ShaderReflection::blocks (see ParseShaderReflection()). Fails for an empty or
    /// duplicate-binding description or one the device cannot express. The layout must be
    /// destroyed before this device's Shutdown().
    [[nodiscard]] virtual std::expected<ParameterLayout, RenderError>
    CreateParameterLayout(const ParameterLayoutDesc& desc) noexcept = 0;

    /// Allocates a long-lived ParameterBlock (a material) against `layout`; fill it with
    /// ParameterBlock::Set*(). Its bindings start unwritten. For per-frame data use
    /// FrameSync::AllocateParameterBlock() instead - that memory is recycled automatically.
    [[nodiscard]] virtual std::expected<ParameterBlock, RenderError>
    CreateParameterBlock(const ParameterLayout& layout) noexcept = 0;

    /// What the device offers for bindless descriptor tables (BindlessTable): see BindlessCapabilities.
    /// Fixed after device creation. Setting the environment variable CV_RENDERER_NO_BINDLESS to "1" before
    /// the device is created makes it report no support, to exercise the
    /// fallback path on hardware that has the feature.
    [[nodiscard]] virtual BindlessCapabilities GetBindlessCapabilities() const noexcept = 0;

    /// `minUniformBufferOffsetAlignment` of the device: the granularity of the byte offsets a
    /// uniform buffer binding may start at. UniformRing aligns its allocations to it.
    [[nodiscard]] virtual std::size_t GetUniformBufferAlignment() const noexcept = 0;

    /// `maxUniformBufferRange` of the device: the largest range one uniform buffer binding may cover.
    [[nodiscard]] virtual std::size_t GetMaxUniformBufferRange() const noexcept = 0;

    /// Makes every later frame-level call (acquire, submit, present, Begin/EndFrame) fail with
    /// RenderErrorCode::DeviceLost, exactly like a real VK_ERROR_DEVICE_LOST would, so the
    /// recovery path (destroy everything, create a new device, rebuild resources) can be
    /// tested on a driver that never loses its device. Default: no-op. Never used in production.
    virtual void SimulateDeviceLossForTesting() noexcept {}

    /// Creates a presentation surface bound to a native window. `handle`
    /// is not validated or reinterpreted by this interface — it is
    /// handed straight to the backend, which reads whichever of its
    /// platform's fields are set (see NativeWindowHandle in Surface.hpp).
    /// The returned Surface must be destroyed before this device's
    /// Shutdown() runs — same ordering rule as Buffer.
    [[nodiscard]] virtual std::expected<Surface, RenderError>
    CreateSurface(const NativeWindowHandle& handle) noexcept = 0;

    /// Builds a swapchain on a previously created Surface, sized and
    /// formatted according to what that surface's capabilities actually
    /// allow (desc is a set of hints, not a guarantee — see
    /// SwapchainDesc in Swapchain.hpp). The returned Swapchain must be
    /// destroyed before its Surface, and before this device's
    /// Shutdown() — same ordering rule as Buffer/Surface.
    ///
    /// A swapchain whose surface changed size is rebuilt with
    /// Swapchain::Recreate(), not by creating a new one.
    [[nodiscard]] virtual std::expected<Swapchain, RenderError>
    CreateSwapchain(const Surface& surface, const SwapchainDesc& desc) noexcept = 0;

    /// Creates the per-frame synchronization state for a render loop
    /// presenting into `swapchain` — see FrameSync.hpp. `swapchain` is only
    /// used to size the per-image state; the FrameSync is not bound to it
    /// (a rebuilt swapchain is picked up automatically). The returned
    /// FrameSync must be destroyed before this device's Shutdown() — same
    /// ordering rule as Buffer/Surface/Swapchain.
    [[nodiscard]] virtual std::expected<FrameSync, RenderError>
    CreateFrameSync(const Swapchain& swapchain, const FrameSyncDesc& desc) noexcept = 0;

    /// Borrows a command buffer from a pool this device owns. Unlike
    /// Create*() above, the returned CommandBuffer is not RAII-owned —
    /// see CommandBuffer.hpp's class comment — so there is no matching
    /// Destroy call for it. Every call allocates a new one that lives
    /// until Shutdown(): call it once per long-lived use, never once per
    /// frame. A render loop gets its per-frame command buffers from
    /// FrameSync instead, which reuses them.
    [[nodiscard]] virtual std::expected<CommandBuffer, RenderError> AcquireCommandBuffer() noexcept = 0;

    /// Submits a recorded (Begin()/.../End()'d) command buffer to this
    /// device's graphics queue. `waitSemaphore`/`signalSemaphore`/`fence`
    /// are backend-native sync object handles (nullptr/VK_NULL_HANDLE-
    /// equivalent to skip any of them) — obtained through the backend's
    /// own escape hatch, since owning and pacing sync objects is
    /// render-loop-specific, not something this abstraction should
    /// impose a shape on this early.
    [[nodiscard]] virtual std::expected<void, RenderError>
    Submit(const CommandBuffer& commandBuffer, void* waitSemaphore, void* signalSemaphore, void* fence) noexcept = 0;

protected:
    friend class Buffer;
    friend class Surface;
    friend class Swapchain;
    friend class CommandBuffer;
    friend class FrameSync;
    friend class GraphicsPipeline;
    friend class ShaderModule;
    friend class Image;
    friend class Sampler;
    friend class ParameterLayout;
    friend class ParameterBlock;

    /// Lets a derived backend construct a Buffer. Buffer's constructor
    /// is private with only RenderDevice as a friend, and friendship
    /// does not extend to derived classes in C++ — this protected
    /// static helper is what a backend's CreateBuffer() override
    /// actually calls to produce the Buffer it returns.
    static Buffer MakeBuffer(RenderDevice* device, void* nativeHandle, std::size_t size) noexcept
    {
        return Buffer(device, nativeHandle, size);
    }

    /// Same purpose as MakeBuffer(), for Surface — see there.
    static Surface MakeSurface(RenderDevice* device, void* nativeHandle) noexcept
    {
        return Surface(device, nativeHandle);
    }

    /// Same purpose as MakeBuffer(), for Swapchain — see there.
    static Swapchain
    MakeSwapchain(RenderDevice* device, void* nativeHandle, std::uint32_t imageCount, Extent2D extent) noexcept
    {
        return Swapchain(device, nativeHandle, imageCount, extent);
    }

    /// Same purpose as MakeBuffer(), for CommandBuffer — see there.
    static CommandBuffer MakeCommandBuffer(RenderDevice* device, void* nativeHandle) noexcept
    {
        return CommandBuffer(device, nativeHandle);
    }

    /// Same purpose as MakeBuffer(), for FrameSync — see there.
    static FrameSync MakeFrameSync(RenderDevice* device, void* nativeHandle, std::uint32_t framesInFlight) noexcept
    {
        return FrameSync(device, nativeHandle, framesInFlight);
    }

    /// Same purpose as MakeBuffer(), for GraphicsPipeline - see there.
    static GraphicsPipeline
    MakeGraphicsPipeline(RenderDevice* device, void* nativeHandle, std::uint32_t pushConstantSize) noexcept
    {
        return GraphicsPipeline(device, nativeHandle, pushConstantSize);
    }

    /// Same purpose as MakeBuffer(), for ShaderModule - see there.
    static ShaderModule MakeShaderModule(RenderDevice* device, void* nativeHandle) noexcept
    {
        return ShaderModule(device, nativeHandle);
    }

    /// Same purpose as MakeBuffer(), for Image (`resolvedDesc.mipLevels` already resolved) and Sampler.
    static Image MakeImage(RenderDevice* device, void* nativeHandle, const ImageDesc& resolvedDesc) noexcept
    {
        return Image(device, nativeHandle, resolvedDesc);
    }
    static Sampler MakeSampler(RenderDevice* device, void* nativeHandle) noexcept
    {
        return Sampler(device, nativeHandle);
    }

    /// Same purpose as MakeBuffer(), for ParameterLayout and ParameterBlock (`desc` is copied into the object).
    static ParameterLayout
    MakeParameterLayout(RenderDevice* device, void* nativeHandle, ParameterLayoutDesc desc) noexcept
    {
        return ParameterLayout(device, nativeHandle, std::move(desc));
    }
    static ParameterBlock
    MakeParameterBlock(RenderDevice* device, void* nativeHandle, ParameterLayoutDesc desc) noexcept
    {
        return ParameterBlock(device, nativeHandle, std::move(desc));
    }

    static const RenderDevice* DeviceOf(const Image& image) noexcept
    {
        return image.m_device;
    }
    static const RenderDevice* DeviceOf(const Sampler& sampler) noexcept
    {
        return sampler.m_device;
    }
    static const RenderDevice* DeviceOf(const ParameterLayout& layout) noexcept
    {
        return layout.m_device;
    }
    static const RenderDevice* DeviceOf(const ParameterBlock& block) noexcept
    {
        return block.m_device;
    }

    /// The device that created `buffer` (nullptr for an empty buffer); see DeviceOf(ShaderModule).
    static const RenderDevice* DeviceOf(const Buffer& buffer) noexcept
    {
        return buffer.m_device;
    }

    /// The device that created `module` (nullptr for an empty module), so a backend can reject a
    /// module that belongs to another device before touching its native handle.
    static const RenderDevice* DeviceOf(const ShaderModule& module) noexcept
    {
        return module.m_device;
    }

    /// Releases the backend resource behind a Buffer's native handle.
    /// Called only by Buffer's destructor/move-assignment — never call
    /// this directly; release a buffer by letting its Buffer object be
    /// destroyed (or moved-from) instead.
    virtual void ReleaseBuffer(void* nativeHandle) noexcept = 0;

    /// Releases the backend resource behind a GraphicsPipeline's native handle; called only by
    /// GraphicsPipeline's destructor/move-assignment.
    virtual void ReleaseGraphicsPipeline(void* nativeHandle) noexcept = 0;

    /// Same contract, for ShaderModule - called only by its destructor/move-assignment.
    virtual void ReleaseShaderModule(void* nativeHandle) noexcept = 0;

    /// Same contract, for Image and Sampler.
    virtual void ReleaseImage(void* nativeHandle) noexcept = 0;
    virtual void ReleaseSampler(void* nativeHandle) noexcept = 0;
    virtual void ReleaseParameterLayout(void* nativeHandle) noexcept = 0;
    virtual void ReleaseParameterBlock(void* nativeHandle) noexcept = 0;

    /// Back FrameSync::AllocateParameterBlock() and ParameterBlock::Set*() - called only by those.
    virtual std::expected<ParameterBlock, RenderError> AllocateFrameParameterBlock(
        void* frameSyncHandle, std::uint32_t frameIndex, const ParameterLayout& layout
    ) noexcept = 0;
    virtual std::expected<void, RenderError> UpdateParameterBlockBuffer(
        void* blockHandle,
        std::uint32_t binding,
        std::uint32_t arrayElement,
        const Buffer& buffer,
        std::size_t offset,
        std::size_t size
    ) noexcept = 0;
    virtual std::expected<void, RenderError> UpdateParameterBlockImage(
        void* blockHandle, std::uint32_t binding, std::uint32_t arrayElement, const Image& image
    ) noexcept = 0;
    virtual std::expected<void, RenderError> UpdateParameterBlockSampler(
        void* blockHandle, std::uint32_t binding, std::uint32_t arrayElement, const Sampler& sampler
    ) noexcept = 0;

    /// Backs Buffer::Write() (bounds are already checked there).
    virtual std::expected<void, RenderError>
    WriteBufferData(void* bufferHandle, const void* data, std::size_t size, std::size_t offset) noexcept = 0;

    /// Backs Buffer::Read() (bounds are already checked there).
    virtual std::expected<void, RenderError>
    ReadBufferData(void* bufferHandle, void* data, std::size_t size, std::size_t offset) noexcept = 0;

    /// Same contract as ReleaseBuffer(), for Surface — called only by
    /// Surface's destructor/move-assignment.
    virtual void ReleaseSurface(void* nativeHandle) noexcept = 0;

    /// Same contract as ReleaseBuffer(), for Swapchain — called only by
    /// Swapchain's destructor/move-assignment.
    virtual void ReleaseSwapchain(void* nativeHandle) noexcept = 0;

    /// Same contract as ReleaseBuffer(), for FrameSync — called only by
    /// FrameSync's destructor/move-assignment.
    virtual void ReleaseFrameSync(void* nativeHandle) noexcept = 0;

    /// Backs FrameSync::BeginFrame()/EndFrame() — called only by
    /// FrameSync, never directly.
    virtual std::expected<BeginFrameResult, RenderError>
    BeginFrameSync(void* frameSyncHandle, Swapchain& swapchain) noexcept = 0;
    virtual std::expected<SwapchainStatus, RenderError>
    EndFrameSync(void* frameSyncHandle, Swapchain& swapchain, const Frame& frame) noexcept = 0;

    /// Backs Swapchain::Acquire() — called only by Swapchain, never
    /// directly. `signalSemaphore` is nullable; see Swapchain::Acquire()
    /// for what nullptr means, and for `timeoutNs`.
    virtual std::expected<AcquireResult, RenderError>
    AcquireSwapchainImage(void* nativeHandle, void* signalSemaphore, std::uint64_t timeoutNs) noexcept = 0;

    /// Backs Swapchain::Present() — called only by Swapchain, never
    /// directly.
    virtual std::expected<SwapchainStatus, RenderError>
    PresentSwapchainImage(void* nativeHandle, std::uint32_t imageIndex, void* waitSemaphore) noexcept = 0;

    /// Backs Swapchain::Recreate() — called only by Swapchain, never
    /// directly. Rebuilds the backend swapchain behind `nativeHandle` in
    /// place: the handle itself stays the same. `info` comes in holding
    /// the swapchain's current image count/extent and must leave holding
    /// its actual state, including after a failure that dropped the old
    /// resources. Failure semantics: see Swapchain::Recreate().
    virtual std::expected<void, RenderError> RebuildSwapchain(
        void* nativeHandle, const Surface& surface, const SwapchainDesc& desc, SwapchainInfo& info
    ) noexcept = 0;

    /// Backs Swapchain::GetImageNativeHandle() — called only by
    /// Swapchain, never directly.
    virtual void* GetSwapchainImageHandle(void* swapchainNativeHandle, std::uint32_t index) noexcept = 0;

    /// Backs CommandBuffer::Begin()/End()/ClearColor() — called only by
    /// CommandBuffer, never directly.
    virtual std::expected<void, RenderError> BeginCommandBuffer(void* commandBufferHandle) noexcept = 0;
    virtual std::expected<void, RenderError> EndCommandBuffer(void* commandBufferHandle) noexcept = 0;
    virtual std::expected<void, RenderError>
    RecordClearColor(void* commandBufferHandle, void* imageHandle, const ClearColor& color) noexcept = 0;

    /// Back CommandBuffer::BeginRendering() ... DrawIndexed() - called only by CommandBuffer.
    virtual std::expected<void, RenderError> RecordBeginRendering(
        void* commandBufferHandle, void* swapchainHandle, std::uint32_t imageIndex, const RenderingDesc& desc
    ) noexcept = 0;
    virtual std::expected<void, RenderError>
    RecordEndRendering(void* commandBufferHandle, void* swapchainHandle, std::uint32_t imageIndex) noexcept = 0;
    virtual std::expected<void, RenderError>
    RecordBindPipeline(void* commandBufferHandle, void* pipelineHandle) noexcept = 0;
    virtual std::expected<void, RenderError>
    RecordBindVertexBuffer(void* commandBufferHandle, void* bufferHandle, std::size_t offset) noexcept = 0;
    virtual std::expected<void, RenderError> RecordBindIndexBuffer(
        void* commandBufferHandle, void* bufferHandle, IndexType type, std::size_t offset
    ) noexcept = 0;
    virtual std::expected<void, RenderError> RecordPushConstants(
        void* commandBufferHandle, void* pipelineHandle, const void* data, std::uint32_t size
    ) noexcept = 0;
    virtual std::expected<void, RenderError> RecordBindParameterBlock(
        void* commandBufferHandle, void* pipelineHandle, std::uint32_t set, void* blockHandle
    ) noexcept = 0;
    virtual std::expected<void, RenderError> RecordCopySwapchainImageToBuffer(
        void* commandBufferHandle, void* swapchainHandle, std::uint32_t imageIndex, const Buffer& dst
    ) noexcept = 0;
    virtual SwapchainFormat GetSwapchainFormat(void* swapchainHandle) const noexcept = 0;
    virtual std::expected<void, RenderError> RecordDraw(
        void* commandBufferHandle,
        std::uint32_t vertexCount,
        std::uint32_t instanceCount,
        std::uint32_t firstVertex,
        std::uint32_t firstInstance
    ) noexcept = 0;
    virtual std::expected<void, RenderError> RecordDrawIndexed(
        void* commandBufferHandle,
        std::uint32_t indexCount,
        std::uint32_t instanceCount,
        std::uint32_t firstIndex,
        std::int32_t vertexOffset,
        std::uint32_t firstInstance
    ) noexcept = 0;
};

} // namespace renderer

#endif // COREVERSE_RENDERER_RENDERER_RENDERDEVICE_HPP
