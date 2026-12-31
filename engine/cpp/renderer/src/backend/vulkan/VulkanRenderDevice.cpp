#include "backend/vulkan/VulkanRenderDevice.hpp"

#include <algorithm>
#include <bit>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <iterator>
#include <memory>
#include <new>
#include <optional>
#include <span>
#include <string>
#include <utility>
#include <vector>

#include "renderer/Diagnostics.hpp"

namespace renderer::backend::vulkan {

namespace {

constexpr const char* kValidationLayerName = "VK_LAYER_KHRONOS_validation";

/// How long FrameSync::BeginFrame() waits for a swapchain image before
/// reporting FrameStatus::NotReady. Long enough to ride out a vsync
/// interval (even a 30 Hz one) without spurious skips, short enough that a
/// GUI thread driving the loop from a timer stays responsive when the
/// window is hidden or occluded and the presentation engine hands no
/// images back.
constexpr std::uint64_t kFrameAcquireTimeoutNs = 100'000'000; // 100 ms

/// How long the CPU waits for the GPU to finish a frame's work (a fence) before it gives up. A frame
/// that does not finish within this is a hung GPU, not a slow one (an OS driver watchdog resets the GPU
/// after a couple of seconds anyway); waiting forever (UINT64_MAX) would freeze the application with no
/// way to recover, whereas reporting DeviceLost lets the render loop rebuild the device.
constexpr std::uint64_t kFenceWaitTimeoutNs = 10'000'000'000; // 10 s

/// UploadBuffer()'s staging buffer: starts at the smallest size that covers the first upload,
/// doubles when a later upload needs more, and stops at the maximum - anything bigger is copied in
/// chunks of that size (each chunk is one synchronous submit). Small enough to be a non-event on
/// any GPU, big enough that a mesh or a texture mip chain takes a handful of round trips.
constexpr std::size_t kMinStagingBytes = std::size_t{256} * 1024;
constexpr std::size_t kMaxStagingBytes = std::size_t{16} * 1024 * 1024;

/// True when the environment variable `name` is set to "1". std::getenv is flagged as unsafe by
/// MSVC (C4996), hence the _dupenv_s there.
bool EnvFlagSet(const char* name) noexcept
{
#ifdef _WIN32
    char* value = nullptr;
    std::size_t length = 0;
    if (_dupenv_s(&value, &length, name) != 0 || value == nullptr) {
        return false;
    }
    const bool set = value[0] == '1';
    // _dupenv_s allocates with malloc
    // NOLINTNEXTLINE(cppcoreguidelines-no-malloc)
    std::free(value);
    return set;
#else
    const char* value = std::getenv(name);
    return value != nullptr && value[0] == '1';
#endif
}

// The stage/access flags below exist twice: as 64-bit synchronization2 flags and as the legacy
// 32-bit ones, and for every flag this file uses the two are bit-for-bit the same value. The
// barrier helpers rely on that to feed one description to either API; these asserts make the
// assumption a compile error instead of a silent mis-synchronization if it ever stops holding.
constexpr bool SameBits(std::uint64_t sync2, std::uint64_t legacy) noexcept
{
    return sync2 == legacy;
}
static_assert(SameBits(VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT));
static_assert(SameBits(VK_PIPELINE_STAGE_2_BOTTOM_OF_PIPE_BIT, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT));
static_assert(SameBits(VK_PIPELINE_STAGE_2_TRANSFER_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT));
static_assert(SameBits(VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT));
static_assert(SameBits(VK_PIPELINE_STAGE_2_EARLY_FRAGMENT_TESTS_BIT, VK_PIPELINE_STAGE_EARLY_FRAGMENT_TESTS_BIT));
static_assert(SameBits(VK_PIPELINE_STAGE_2_LATE_FRAGMENT_TESTS_BIT, VK_PIPELINE_STAGE_LATE_FRAGMENT_TESTS_BIT));
static_assert(SameBits(VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT));
static_assert(SameBits(VK_PIPELINE_STAGE_2_HOST_BIT, VK_PIPELINE_STAGE_HOST_BIT));
static_assert(SameBits(VK_ACCESS_2_HOST_READ_BIT, VK_ACCESS_HOST_READ_BIT));
static_assert(SameBits(VK_ACCESS_2_TRANSFER_WRITE_BIT, VK_ACCESS_TRANSFER_WRITE_BIT));
static_assert(SameBits(VK_ACCESS_2_TRANSFER_READ_BIT, VK_ACCESS_TRANSFER_READ_BIT));
static_assert(SameBits(VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT, VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT));
static_assert(SameBits(VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_READ_BIT, VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_READ_BIT));
static_assert(SameBits(VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT, VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT));
static_assert(SameBits(VK_ACCESS_2_MEMORY_READ_BIT, VK_ACCESS_MEMORY_READ_BIT));
static_assert(SameBits(VK_ACCESS_2_MEMORY_WRITE_BIT, VK_ACCESS_MEMORY_WRITE_BIT));

/// One image layout transition plus its execution/memory dependency. Stage masks must be non-zero
/// (use TOP_OF_PIPE / BOTTOM_OF_PIPE with an access mask of 0 where "nothing" is meant), which is
/// what keeps the same description legal for the legacy API as well.
struct ImageBarrier {
    VkImage image = VK_NULL_HANDLE;
    VkImageSubresourceRange range{};
    VkImageLayout oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    VkImageLayout newLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    VkPipelineStageFlags2 srcStage = 0;
    VkAccessFlags2 srcAccess = 0;
    VkPipelineStageFlags2 dstStage = 0;
    VkAccessFlags2 dstAccess = 0;
};

/// Records `barrier` with vkCmdPipelineBarrier2 when `synchronization2` is set, with
/// vkCmdPipelineBarrier otherwise.
void CmdImageBarrier(VkCommandBuffer commandBuffer, bool synchronization2, const ImageBarrier& barrier) noexcept
{
    if (synchronization2) {
        VkImageMemoryBarrier2 imageBarrier{};
        imageBarrier.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
        imageBarrier.srcStageMask = barrier.srcStage;
        imageBarrier.srcAccessMask = barrier.srcAccess;
        imageBarrier.dstStageMask = barrier.dstStage;
        imageBarrier.dstAccessMask = barrier.dstAccess;
        imageBarrier.oldLayout = barrier.oldLayout;
        imageBarrier.newLayout = barrier.newLayout;
        imageBarrier.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        imageBarrier.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        imageBarrier.image = barrier.image;
        imageBarrier.subresourceRange = barrier.range;
        VkDependencyInfo dependency{};
        dependency.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
        dependency.imageMemoryBarrierCount = 1;
        dependency.pImageMemoryBarriers = &imageBarrier;
        vkCmdPipelineBarrier2(commandBuffer, &dependency);
        return;
    }
    VkImageMemoryBarrier imageBarrier{};
    imageBarrier.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
    imageBarrier.srcAccessMask = static_cast<VkAccessFlags>(barrier.srcAccess);
    imageBarrier.dstAccessMask = static_cast<VkAccessFlags>(barrier.dstAccess);
    imageBarrier.oldLayout = barrier.oldLayout;
    imageBarrier.newLayout = barrier.newLayout;
    imageBarrier.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    imageBarrier.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    imageBarrier.image = barrier.image;
    imageBarrier.subresourceRange = barrier.range;
    vkCmdPipelineBarrier(
        commandBuffer,
        static_cast<VkPipelineStageFlags>(barrier.srcStage),
        static_cast<VkPipelineStageFlags>(barrier.dstStage),
        0,
        0,
        nullptr,
        0,
        nullptr,
        1,
        &imageBarrier
    );
}

/// Makes everything a transfer wrote to `buffer` visible to every later command in the queue
/// (vertex fetch, shader reads, further copies, ...) and to the host (Buffer::Read() on a
/// host-visible destination, after the caller's fence wait). Deliberately coarse - ALL_COMMANDS
/// | HOST with MEMORY_READ|MEMORY_WRITE|HOST_READ - because it closes an upload, which is a
/// synchronization point anyway, and the buffer's later use is not known here. (ALL_COMMANDS does
/// not include the HOST stage, hence the extra bit.)
void CmdMakeTransferWritesVisible(
    VkCommandBuffer commandBuffer, bool synchronization2, VkBuffer buffer, VkDeviceSize offset, VkDeviceSize size
) noexcept
{
    constexpr VkPipelineStageFlags2 kDstStage = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT | VK_PIPELINE_STAGE_2_HOST_BIT;
    constexpr VkAccessFlags2 kDstAccess =
        VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT | VK_ACCESS_2_HOST_READ_BIT;
    if (synchronization2) {
        VkBufferMemoryBarrier2 bufferBarrier{};
        bufferBarrier.sType = VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER_2;
        bufferBarrier.srcStageMask = VK_PIPELINE_STAGE_2_TRANSFER_BIT;
        bufferBarrier.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
        bufferBarrier.dstStageMask = kDstStage;
        bufferBarrier.dstAccessMask = kDstAccess;
        bufferBarrier.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        bufferBarrier.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        bufferBarrier.buffer = buffer;
        bufferBarrier.offset = offset;
        bufferBarrier.size = size;
        VkDependencyInfo dependency{};
        dependency.sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
        dependency.bufferMemoryBarrierCount = 1;
        dependency.pBufferMemoryBarriers = &bufferBarrier;
        vkCmdPipelineBarrier2(commandBuffer, &dependency);
        return;
    }
    VkBufferMemoryBarrier bufferBarrier{};
    bufferBarrier.sType = VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER;
    bufferBarrier.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
    bufferBarrier.dstAccessMask = static_cast<VkAccessFlags>(kDstAccess);
    bufferBarrier.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    bufferBarrier.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    bufferBarrier.buffer = buffer;
    bufferBarrier.offset = offset;
    bufferBarrier.size = size;
    vkCmdPipelineBarrier(
        commandBuffer,
        VK_PIPELINE_STAGE_TRANSFER_BIT,
        static_cast<VkPipelineStageFlags>(kDstStage),
        0,
        0,
        nullptr,
        1,
        &bufferBarrier,
        0,
        nullptr
    );
}

// ---- images ----

VkFormat ToVkFormat(ImageFormat format) noexcept
{
    switch (format) {
        case ImageFormat::R8Unorm:
            return VK_FORMAT_R8_UNORM;
        case ImageFormat::Rg8Unorm:
            return VK_FORMAT_R8G8_UNORM;
        case ImageFormat::Rgba8Unorm:
            return VK_FORMAT_R8G8B8A8_UNORM;
        case ImageFormat::Rgba8Srgb:
            return VK_FORMAT_R8G8B8A8_SRGB;
        case ImageFormat::Rgba16Float:
            return VK_FORMAT_R16G16B16A16_SFLOAT;
    }
    return VK_FORMAT_UNDEFINED;
}

VkImageUsageFlags ToVkImageUsage(ImageUsage usage) noexcept
{
    VkImageUsageFlags flags = 0;
    if (HasFlag(usage, ImageUsage::Sampled)) {
        flags |= VK_IMAGE_USAGE_SAMPLED_BIT;
    }
    if (HasFlag(usage, ImageUsage::TransferSrc)) {
        flags |= VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
    }
    if (HasFlag(usage, ImageUsage::TransferDst)) {
        flags |= VK_IMAGE_USAGE_TRANSFER_DST_BIT;
    }
    return flags;
}

/// Where an image rests between device calls: the layout shaders read it in, or GENERAL for an
/// image that is only ever transferred to/from.
VkImageLayout RestingLayoutFor(ImageUsage usage) noexcept
{
    return HasFlag(usage, ImageUsage::Sampled) ? VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL : VK_IMAGE_LAYOUT_GENERAL;
}

VkImageSubresourceRange ColorRange(std::uint32_t baseMipLevel, std::uint32_t levelCount) noexcept
{
    return {
        .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT,
        .baseMipLevel = baseMipLevel,
        .levelCount = levelCount,
        .baseArrayLayer = 0,
        .layerCount = 1,
    };
}

constexpr VkPipelineStageFlags2 kAllCommandsStage = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
constexpr VkAccessFlags2 kMemoryReadWrite = VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT;

/// A transition that starts a transfer on `range`: ordered after everything earlier in the queue
/// (execution dependency only - reads need no availability), into `dstStage`/`dstAccess`.
ImageBarrier BeginTransfer(
    VkImage image,
    VkImageSubresourceRange range,
    VkImageLayout oldLayout,
    VkImageLayout newLayout,
    VkPipelineStageFlags2 dstStage,
    VkAccessFlags2 dstAccess
) noexcept
{
    return {
        .image = image,
        .range = range,
        .oldLayout = oldLayout,
        .newLayout = newLayout,
        .srcStage = kAllCommandsStage,
        .srcAccess = 0,
        .dstStage = dstStage,
        .dstAccess = dstAccess,
    };
}

/// A transition that ends a transfer on `range` and hands the levels to everything later in the
/// queue (shaders, further transfers).
ImageBarrier EndTransfer(
    VkImage image,
    VkImageSubresourceRange range,
    VkImageLayout oldLayout,
    VkImageLayout newLayout,
    VkPipelineStageFlags2 srcStage,
    VkAccessFlags2 srcAccess
) noexcept
{
    return {
        .image = image,
        .range = range,
        .oldLayout = oldLayout,
        .newLayout = newLayout,
        .srcStage = srcStage,
        .srcAccess = srcAccess,
        .dstStage = kAllCommandsStage,
        .dstAccess = kMemoryReadWrite,
    };
}

VkFilter ToVkFilter(FilterMode mode) noexcept
{
    return mode == FilterMode::Nearest ? VK_FILTER_NEAREST : VK_FILTER_LINEAR;
}

VkSamplerAddressMode ToVkAddressMode(AddressMode mode) noexcept
{
    switch (mode) {
        case AddressMode::Repeat:
            return VK_SAMPLER_ADDRESS_MODE_REPEAT;
        case AddressMode::MirroredRepeat:
            return VK_SAMPLER_ADDRESS_MODE_MIRRORED_REPEAT;
        case AddressMode::ClampToEdge:
            return VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
    }
    return VK_SAMPLER_ADDRESS_MODE_REPEAT;
}

/// Turns a failed Vulkan call into a RenderError. Device loss and memory
/// exhaustion get their own codes (a render loop reacts to them very
/// differently from anything else); everything else keeps `fallback`, and
/// the VkResult is always in the detail string.
RenderError MakeVkError(RenderErrorCode fallback, const char* call, VkResult result)
{
    RenderErrorCode code = fallback;
    switch (result) {
        case VK_ERROR_DEVICE_LOST:
            code = RenderErrorCode::DeviceLost;
            break;
        case VK_ERROR_SURFACE_LOST_KHR:
            code = RenderErrorCode::SurfaceLost;
            break;
        case VK_ERROR_OUT_OF_HOST_MEMORY:
        case VK_ERROR_OUT_OF_DEVICE_MEMORY:
            code = RenderErrorCode::OutOfMemory;
            break;
        default:
            break;
    }
    return RenderError{.code = code, .detail = std::string(call) + " failed (VkResult=" + std::to_string(result) + ")"};
}

/// vkWaitForFences with kFenceWaitTimeoutNs; a timeout is reported as DeviceLost.
std::expected<void, RenderError> WaitForFence(VkDevice device, VkFence fence)
{
    const VkResult result = vkWaitForFences(device, 1, &fence, VK_TRUE, kFenceWaitTimeoutNs);
    if (result == VK_SUCCESS) {
        return {};
    }
    if (result == VK_TIMEOUT) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::DeviceLost,
                .detail = "vkWaitForFences timed out after 10 s: the GPU is not finishing its work (hung?)",
            }
        );
    }
    return std::unexpected(MakeVkError(RenderErrorCode::Unknown, "vkWaitForFences", result));
}

/// Pairs the two handles VMA needs to free a buffer. Buffer.hpp only
/// stores a backend-agnostic void*, so this is what that void* actually
/// points at for the Vulkan backend; only CreateBuffer/ReleaseBuffer
/// (this file) ever interpret it.
struct VulkanBufferHandle {
    VkBuffer buffer = VK_NULL_HANDLE;
    VmaAllocation allocation = VK_NULL_HANDLE;
    /// Created with host access (CpuToGpu / GpuToCpu). A GpuOnly buffer may still be mappable on
    /// an integrated GPU, so Buffer::Write() goes by what was asked for, not by what the driver
    /// happened to hand out - the same code behaves the same on every device.
    bool hostAccess{};
    /// The buffer's memory, mapped for as long as the buffer lives (VMA_ALLOCATION_CREATE_MAPPED_BIT),
    /// so a Write() is a memcpy instead of a map/unmap pair. Null if the driver gave no mapping; Write()
    /// then maps on demand.
    void* mapped = nullptr;
    /// What the buffer was created for; UploadBuffer()/CopyBuffer() check TransferSrc/TransferDst here
    /// instead of leaving the mistake to the validation layer.
    /// Value-initialized instead of spelled BufferUsage::None: X11's X.h #defines `None`, and this file
    /// includes it on Linux.
    BufferUsage usage{};
};

/// What Image's void* points at for the Vulkan backend.
struct VulkanImageHandle {
    VkImage image = VK_NULL_HANDLE;
    /// 2D view of every mip level, what descriptors will use; null for an image without
    /// ImageUsage::Sampled (Vulkan does not allow a view on a transfer-only image).
    VkImageView view = VK_NULL_HANDLE;
    VmaAllocation allocation = VK_NULL_HANDLE;
    VkFormat format = VK_FORMAT_UNDEFINED;
    /// The layout the image is in between device calls (see Image's class comment).
    VkImageLayout restingLayout = VK_IMAGE_LAYOUT_UNDEFINED;
};

/// What Sampler's void* points at for the Vulkan backend.
struct VulkanSamplerHandle {
    VkSampler sampler = VK_NULL_HANDLE;
};

/// Everything Phase 5.4's swapchain owns beyond the VkSwapchainKHR handle
/// itself. Buffer.hpp/Surface.hpp/Swapchain.hpp only store a backend-
/// agnostic void*, so this is what that void* actually points at for
/// the Vulkan backend; only CreateSwapchain/ReleaseSwapchain/
/// AcquireSwapchainImage/PresentSwapchainImage (this file) ever
/// interpret it.
struct VulkanSwapchainHandle {
    VkSurfaceKHR surface =
        VK_NULL_HANDLE; ///< The surface this swapchain presents to; Recreate() must be given the same one.
    VkSwapchainKHR swapchain = VK_NULL_HANDLE; ///< VK_NULL_HANDLE while empty (after a failed rebuild).
    VkFormat format = VK_FORMAT_UNDEFINED;
    VkExtent2D extent{};
    bool readback = false; ///< The images have TRANSFER_SRC usage (CopySwapchainImageToBuffer()).
    std::vector<VkImage> images;
    std::vector<VkImageView> imageViews;

    // Optional depth buffer (SwapchainDesc::depthBuffer), one image shared by all frames in
    // flight: BeginRendering()'s barrier chains consecutive frames' depth use in queue order.
    VkFormat depthFormat = VK_FORMAT_UNDEFINED; ///< VK_FORMAT_UNDEFINED = no depth buffer.
    VkImage depthImage = VK_NULL_HANDLE;
    VmaAllocation depthAllocation = VK_NULL_HANDLE;
    VkImageView depthView = VK_NULL_HANDLE;
};

/// One OpEntryPoint of a SPIR-V module.
struct SpirvEntryPoint {
    std::string name;
    std::uint32_t executionModel = 0; // SPIR-V ExecutionModel: 0 = Vertex, 4 = Fragment, 5 = GLCompute
};

/// What ShaderModule's void* points at for the Vulkan backend.
struct VulkanShaderModuleHandle {
    VkShaderModule module = VK_NULL_HANDLE;
    std::vector<SpirvEntryPoint> entryPoints; // read once when the module is created
};

struct VulkanPipelineHandle {
    VkPipeline pipeline = VK_NULL_HANDLE;
    VkPipelineLayout layout = VK_NULL_HANDLE;
    uint32_t pushConstantSize = 0;
    /// The descriptor set layouts the pipeline layout was built from, by set index - copied, so
    /// BindParameterBlock() can check a block against them even after the ParameterLayouts are gone.
    std::vector<ParameterLayoutDesc> sets;
};

/// Owns a VkDescriptorSetLayout and destroys it with the last reference. Descriptor sets are only
/// valid while the layout they were allocated from exists (the validation layer enforces this), so
/// every ParameterBlock keeps a reference: the ParameterLayout object may be destroyed first.
struct DescriptorSetLayoutOwner {
    VkDevice device = VK_NULL_HANDLE;
    VkDescriptorSetLayout layout = VK_NULL_HANDLE;

    DescriptorSetLayoutOwner(VkDevice owningDevice, VkDescriptorSetLayout ownedLayout) noexcept
        : device(owningDevice), layout(ownedLayout)
    {}
    DescriptorSetLayoutOwner(const DescriptorSetLayoutOwner&) = delete;
    DescriptorSetLayoutOwner& operator=(const DescriptorSetLayoutOwner&) = delete;
    DescriptorSetLayoutOwner(DescriptorSetLayoutOwner&&) = delete;
    DescriptorSetLayoutOwner& operator=(DescriptorSetLayoutOwner&&) = delete;
    ~DescriptorSetLayoutOwner()
    {
        vkDestroyDescriptorSetLayout(device, layout, nullptr);
    }
};

/// What ParameterLayout's void* points at for the Vulkan backend.
struct VulkanParameterLayoutHandle {
    VkDescriptorSetLayout layout = VK_NULL_HANDLE; ///< Same as owner->layout, for convenience.
    std::shared_ptr<DescriptorSetLayoutOwner> owner;
};

/// What ParameterBlock's void* points at for the Vulkan backend.
struct VulkanParameterBlockHandle {
    VkDescriptorSet set = VK_NULL_HANDLE;
    /// The pool of a long-lived block (given back with vkFreeDescriptorSets); VK_NULL_HANDLE for a
    /// per-frame block, whose pool is reset as a whole.
    VkDescriptorPool pool = VK_NULL_HANDLE;
    ParameterLayoutDesc desc;
    /// written[i][e]: has Set*() filled element e of desc.bindings[i] yet? Empty for update-after-bind
    /// sets, whose bindings are partially bound by design and are never checked.
    std::vector<std::vector<bool>> written;
    std::shared_ptr<DescriptorSetLayoutOwner> layout; ///< Keeps the set's layout alive.
    /// True when `pool` holds only this set (update-after-bind blocks): it is destroyed with the block
    /// instead of the set being freed from a shared pool.
    bool ownsPool = false;
};

// ---- Descriptor pools ----

/// A pool holds this many sets, and up to four descriptors of each supported type per set on average;
/// a layout needing more than that of one type in a single set is refused by the allocation.
constexpr std::uint32_t kSetsPerDescriptorPool = 64;
constexpr std::uint32_t kDescriptorsPerTypePerPool = 4 * kSetsPerDescriptorPool;

std::expected<VkDescriptorPool, RenderError> CreateDescriptorPool(VkDevice device, bool freeable) noexcept
{
    const VkDescriptorPoolSize sizes[] = {
        {.type = VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER, .descriptorCount = kDescriptorsPerTypePerPool},
        {.type = VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, .descriptorCount = kDescriptorsPerTypePerPool},
        {.type = VK_DESCRIPTOR_TYPE_SAMPLER, .descriptorCount = kDescriptorsPerTypePerPool},
    };
    VkDescriptorPoolCreateInfo info{};
    info.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO;
    if (freeable) {
        info.flags = VK_DESCRIPTOR_POOL_CREATE_FREE_DESCRIPTOR_SET_BIT;
    }
    info.maxSets = kSetsPerDescriptorPool;
    info.poolSizeCount = static_cast<std::uint32_t>(std::size(sizes));
    info.pPoolSizes = sizes;
    VkDescriptorPool pool = VK_NULL_HANDLE;
    if (const VkResult result = vkCreateDescriptorPool(device, &info, nullptr, &pool); result != VK_SUCCESS) {
        return std::unexpected(MakeVkError(
            result == VK_ERROR_OUT_OF_DEVICE_MEMORY || result == VK_ERROR_OUT_OF_HOST_MEMORY
                ? RenderErrorCode::OutOfMemory
                : RenderErrorCode::InitializationFailed,
            "vkCreateDescriptorPool",
            result
        ));
    }
    return pool;
}

/// Allocates one set of `layout` from `pools`, trying the existing pools first and adding a new one
/// when they are all full. `usedPool` receives the pool the set came from.
std::expected<VkDescriptorSet, RenderError> AllocateDescriptorSet(
    VkDevice device, DescriptorPoolSet& pools, VkDescriptorSetLayout layout, VkDescriptorPool& usedPool
) noexcept
{
    VkDescriptorSetAllocateInfo info{};
    info.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO;
    info.descriptorSetCount = 1;
    info.pSetLayouts = &layout;

    VkDescriptorSet set = VK_NULL_HANDLE;
    const std::size_t existing = pools.pools.size();
    for (std::size_t attempt = 0; attempt < existing; ++attempt) {
        const std::size_t index = (pools.next + attempt) % existing;
        info.descriptorPool = pools.pools[index];
        const VkResult result = vkAllocateDescriptorSets(device, &info, &set);
        if (result == VK_SUCCESS) {
            pools.next = index;
            usedPool = pools.pools[index];
            return set;
        }
        if (result != VK_ERROR_OUT_OF_POOL_MEMORY && result != VK_ERROR_FRAGMENTED_POOL) {
            return std::unexpected(
                MakeVkError(RenderErrorCode::InitializationFailed, "vkAllocateDescriptorSets", result)
            );
        }
    }

    auto pool = CreateDescriptorPool(device, pools.freeable);
    if (!pool) {
        return std::unexpected(std::move(pool.error()));
    }
    pools.pools.push_back(*pool);
    pools.next = pools.pools.size() - 1;
    info.descriptorPool = *pool;
    if (const VkResult result = vkAllocateDescriptorSets(device, &info, &set); result != VK_SUCCESS) {
        // A brand-new pool refused it: the layout needs more descriptors of one type than a pool holds.
        return std::unexpected(MakeVkError(RenderErrorCode::InitializationFailed, "vkAllocateDescriptorSets", result));
    }
    usedPool = *pool;
    return set;
}

/// Recycles every set of every pool at once (the per-frame pools, once the GPU is done with the frame).
void ResetDescriptorPools(VkDevice device, DescriptorPoolSet& pools) noexcept
{
    for (VkDescriptorPool pool : pools.pools) {
        vkResetDescriptorPool(device, pool, 0);
    }
    pools.next = 0;
}

void DestroyDescriptorPools(VkDevice device, DescriptorPoolSet& pools) noexcept
{
    for (VkDescriptorPool pool : pools.pools) {
        vkDestroyDescriptorPool(device, pool, nullptr);
    }
    pools.pools.clear();
    pools.next = 0;
}

/// A pool for exactly one set of `desc` (an update-after-bind set, e.g. a bindless table): big tables
/// would not fit the shared pools' sizes, and the pool needs the update-after-bind flag.
std::expected<VkDescriptorPool, RenderError>
CreateExclusiveDescriptorPool(VkDevice device, const ParameterLayoutDesc& desc) noexcept
{
    std::uint32_t images = 0;
    std::uint32_t samplers = 0;
    for (const DescriptorBindingDesc& binding : desc.bindings) {
        (binding.type == DescriptorType::Sampler ? samplers : images) += binding.count;
    }
    std::vector<VkDescriptorPoolSize> sizes;
    if (images != 0) {
        sizes.push_back({.type = VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, .descriptorCount = images});
    }
    if (samplers != 0) {
        sizes.push_back({.type = VK_DESCRIPTOR_TYPE_SAMPLER, .descriptorCount = samplers});
    }
    VkDescriptorPoolCreateInfo info{};
    info.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO;
    info.flags = VK_DESCRIPTOR_POOL_CREATE_UPDATE_AFTER_BIND_BIT;
    info.maxSets = 1;
    info.poolSizeCount = static_cast<std::uint32_t>(sizes.size());
    info.pPoolSizes = sizes.data();
    VkDescriptorPool pool = VK_NULL_HANDLE;
    if (const VkResult result = vkCreateDescriptorPool(device, &info, nullptr, &pool); result != VK_SUCCESS) {
        return std::unexpected(MakeVkError(
            result == VK_ERROR_OUT_OF_DEVICE_MEMORY || result == VK_ERROR_OUT_OF_HOST_MEMORY
                ? RenderErrorCode::OutOfMemory
                : RenderErrorCode::InitializationFailed,
            "vkCreateDescriptorPool (update-after-bind)",
            result
        ));
    }
    return pool;
}

VkDescriptorType ToVkDescriptorType(DescriptorType type) noexcept
{
    switch (type) {
        case DescriptorType::UniformBuffer:
            return VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER;
        case DescriptorType::SampledImage:
            return VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE;
        case DescriptorType::Sampler:
            return VK_DESCRIPTOR_TYPE_SAMPLER;
    }
    return VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER;
}

VkShaderStageFlags ToVkShaderStages(ShaderStages stages) noexcept
{
    VkShaderStageFlags flags = 0;
    if (HasFlag(stages, ShaderStages::Vertex)) {
        flags |= VK_SHADER_STAGE_VERTEX_BIT;
    }
    if (HasFlag(stages, ShaderStages::Fragment)) {
        flags |= VK_SHADER_STAGE_FRAGMENT_BIT;
    }
    return flags;
}

bool HasStencil(VkFormat format) noexcept
{
    return format == VK_FORMAT_D32_SFLOAT_S8_UINT || format == VK_FORMAT_D24_UNORM_S8_UINT;
}

VkImageAspectFlags DepthAspectOf(VkFormat format) noexcept
{
    VkImageAspectFlags aspect = VK_IMAGE_ASPECT_DEPTH_BIT;
    if (HasStencil(format)) {
        aspect |= VK_IMAGE_ASPECT_STENCIL_BIT;
    }
    return aspect;
}

/// First depth format the device can use as an attachment (the spec guarantees one of the three).
VkFormat ChooseDepthFormat(VkPhysicalDevice physicalDevice) noexcept
{
    constexpr VkFormat candidates[] = {VK_FORMAT_D32_SFLOAT, VK_FORMAT_D32_SFLOAT_S8_UINT, VK_FORMAT_D24_UNORM_S8_UINT};
    for (const VkFormat format : candidates) {
        VkFormatProperties props{};
        vkGetPhysicalDeviceFormatProperties(physicalDevice, format, &props);
        if ((props.optimalTilingFeatures & VK_FORMAT_FEATURE_DEPTH_STENCIL_ATTACHMENT_BIT) != 0) {
            return format;
        }
    }
    return VK_FORMAT_UNDEFINED;
}

/// Everything CreateSwapchain()/RebuildSwapchain() decide about a
/// swapchain before a single Vulkan object is created. Kept separate from
/// the creation step on purpose: a failure while *querying* is known to
/// have left an existing swapchain untouched, whereas a failure while
/// creating a replacement has already retired it (see RebuildSwapchain()).
struct SwapchainConfig {
    VkSurfaceKHR surface = VK_NULL_HANDLE;
    VkSurfaceFormatKHR format{};
    VkPresentModeKHR presentMode = VK_PRESENT_MODE_FIFO_KHR;
    VkSurfaceTransformFlagBitsKHR preTransform = VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR;
    VkExtent2D extent{};
    uint32_t imageCount = 0;
    VkFormat depthFormat = VK_FORMAT_UNDEFINED; ///< Chosen when SwapchainDesc::depthBuffer is set.
    /// Always COLOR_ATTACHMENT | TRANSFER_DST, plus TRANSFER_SRC when the surface allows it (readback).
    VkImageUsageFlags imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
};

std::expected<SwapchainConfig, RenderError> QuerySwapchainConfig(
    VkPhysicalDevice physicalDevice, uint32_t graphicsQueueFamily, VkSurfaceKHR vkSurface, const SwapchainDesc& desc
) noexcept
{
    // Phase 5.1 picked the graphics queue family without checking present
    // support, since there was no surface yet to check it against. Now
    // that there is one, verify it — a queue family that can't present
    // to this surface makes the whole swapchain unusable, so this fails
    // loudly here rather than at some confusing point later.
    VkBool32 presentSupported = VK_FALSE;
    if (const VkResult result =
            vkGetPhysicalDeviceSurfaceSupportKHR(physicalDevice, graphicsQueueFamily, vkSurface, &presentSupported);
        result != VK_SUCCESS || presentSupported == VK_FALSE) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::NoSuitableDevice,
                .detail = "graphics queue family does not support presenting to this surface",
            }
        );
    }

    VkSurfaceCapabilitiesKHR capabilities{};
    if (const VkResult result = vkGetPhysicalDeviceSurfaceCapabilitiesKHR(physicalDevice, vkSurface, &capabilities);
        result != VK_SUCCESS) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "vkGetPhysicalDeviceSurfaceCapabilitiesKHR failed",
            }
        );
    }

    uint32_t formatCount = 0;
    vkGetPhysicalDeviceSurfaceFormatsKHR(physicalDevice, vkSurface, &formatCount, nullptr);
    if (formatCount == 0) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::NoSuitableDevice, .detail = "surface exposes no formats"}
        );
    }
    std::vector<VkSurfaceFormatKHR> formats(formatCount);
    vkGetPhysicalDeviceSurfaceFormatsKHR(physicalDevice, vkSurface, &formatCount, formats.data());

    VkSurfaceFormatKHR chosenFormat = formats[0];
    if (const auto it = std::ranges::find_if(
            formats,
            [](const VkSurfaceFormatKHR& candidate) {
                return candidate.format == VK_FORMAT_B8G8R8A8_SRGB &&
                       candidate.colorSpace == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR;
            }
        );
        it != formats.end()) {
        chosenFormat = *it;
    }

    uint32_t presentModeCount = 0;
    vkGetPhysicalDeviceSurfacePresentModesKHR(physicalDevice, vkSurface, &presentModeCount, nullptr);
    std::vector<VkPresentModeKHR> presentModes(presentModeCount);
    vkGetPhysicalDeviceSurfacePresentModesKHR(physicalDevice, vkSurface, &presentModeCount, presentModes.data());

    // FIFO is the only mode every Vulkan implementation is required to
    // support (VK_PRESENT_MODE_FIFO_KHR); prefer MAILBOX (low-latency,
    // no tearing) when it's actually available.
    VkPresentModeKHR chosenPresentMode = VK_PRESENT_MODE_FIFO_KHR;
    if (std::ranges::find(presentModes, VK_PRESENT_MODE_MAILBOX_KHR) != presentModes.end()) {
        chosenPresentMode = VK_PRESENT_MODE_MAILBOX_KHR;
    }

    VkExtent2D extent{};
    if (capabilities.currentExtent.width != UINT32_MAX) {
        // The surface dictates its own extent (the common case for a
        // real window) — desc.width/height are ignored in favor of it.
        extent = capabilities.currentExtent;
    } else {
        extent.width = std::clamp(desc.width, capabilities.minImageExtent.width, capabilities.maxImageExtent.width);
        extent.height = std::clamp(desc.height, capabilities.minImageExtent.height, capabilities.maxImageExtent.height);
    }

    // A 0x0 extent (a minimized Win32 window reports exactly this) is not
    // a valid swapchain size — vkCreateSwapchainKHR would just fail. It's
    // also not an error worth retiring an existing swapchain over, so
    // report it before anything is created.
    if (extent.width == 0 || extent.height == 0) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::ZeroExtent,
                .detail = "the surface currently has a zero-sized extent (minimized window?)",
            }
        );
    }

    uint32_t imageCount = std::max(desc.preferredImageCount, capabilities.minImageCount);
    if (capabilities.maxImageCount > 0) {
        imageCount = std::min(imageCount, capabilities.maxImageCount);
    }

    SwapchainConfig config;
    config.surface = vkSurface;
    config.format = chosenFormat;
    config.presentMode = chosenPresentMode;
    config.preTransform = capabilities.currentTransform;
    config.extent = extent;
    config.imageCount = imageCount;
    // TRANSFER_SRC lets CommandBuffer::CopySwapchainImageToBuffer() read frames back (screenshots,
    // pixel tests); it is optional, so a surface without it just reports Unsupported there.
    config.imageUsage |= capabilities.supportedUsageFlags & VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
    if (desc.depthBuffer) {
        config.depthFormat = ChooseDepthFormat(physicalDevice);
        if (config.depthFormat == VK_FORMAT_UNDEFINED) {
            return std::unexpected(
                RenderError{
                    .code = RenderErrorCode::NoSuitableDevice,
                    .detail = "the device supports no depth attachment format",
                }
            );
        }
    }
    return config;
}

void DestroyDepthBuffer(VkDevice device, VmaAllocator allocator, VulkanSwapchainHandle& handle) noexcept
{
    if (handle.depthView != VK_NULL_HANDLE) {
        vkDestroyImageView(device, handle.depthView, nullptr);
    }
    if (handle.depthImage != VK_NULL_HANDLE) {
        vmaDestroyImage(allocator, handle.depthImage, handle.depthAllocation);
    }
    handle.depthView = VK_NULL_HANDLE;
    handle.depthImage = VK_NULL_HANDLE;
    handle.depthAllocation = VK_NULL_HANDLE;
    handle.depthFormat = VK_FORMAT_UNDEFINED;
}

std::expected<void, RenderError> CreateDepthBuffer(
    VkDevice device, VmaAllocator allocator, VkFormat format, VkExtent2D extent, VulkanSwapchainHandle& handle
) noexcept
{
    VkImageCreateInfo imageInfo{};
    imageInfo.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
    imageInfo.imageType = VK_IMAGE_TYPE_2D;
    imageInfo.format = format;
    imageInfo.extent = {.width = extent.width, .height = extent.height, .depth = 1};
    imageInfo.mipLevels = 1;
    imageInfo.arrayLayers = 1;
    imageInfo.samples = VK_SAMPLE_COUNT_1_BIT;
    imageInfo.tiling = VK_IMAGE_TILING_OPTIMAL;
    imageInfo.usage = VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT;
    imageInfo.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    imageInfo.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;

    VmaAllocationCreateInfo allocInfo{};
    allocInfo.usage = VMA_MEMORY_USAGE_AUTO;
    allocInfo.flags = VMA_ALLOCATION_CREATE_DEDICATED_MEMORY_BIT;

    if (const VkResult result =
            vmaCreateImage(allocator, &imageInfo, &allocInfo, &handle.depthImage, &handle.depthAllocation, nullptr);
        result != VK_SUCCESS) {
        handle.depthImage = VK_NULL_HANDLE;
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "vmaCreateImage failed for the depth buffer (VkResult=" + std::to_string(result) + ")",
            }
        );
    }

    VkImageViewCreateInfo viewInfo{};
    viewInfo.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
    viewInfo.image = handle.depthImage;
    viewInfo.viewType = VK_IMAGE_VIEW_TYPE_2D;
    viewInfo.format = format;
    viewInfo.subresourceRange.aspectMask = DepthAspectOf(format);
    viewInfo.subresourceRange.levelCount = 1;
    viewInfo.subresourceRange.layerCount = 1;
    if (const VkResult result = vkCreateImageView(device, &viewInfo, nullptr, &handle.depthView);
        result != VK_SUCCESS) {
        vmaDestroyImage(allocator, handle.depthImage, handle.depthAllocation);
        handle.depthImage = VK_NULL_HANDLE;
        handle.depthAllocation = VK_NULL_HANDLE;
        handle.depthView = VK_NULL_HANDLE;
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "vkCreateImageView failed for the depth buffer",
            }
        );
    }
    handle.depthFormat = format;
    return {};
}

void DestroySwapchainResources(VkDevice device, VmaAllocator allocator, VulkanSwapchainHandle& handle) noexcept
{
    DestroyDepthBuffer(device, allocator, handle);
    for (VkImageView view : handle.imageViews) {
        vkDestroyImageView(device, view, nullptr);
    }
    // vkDestroySwapchainKHR(VK_NULL_HANDLE) is a valid no-op, which is
    // what makes destroying an already-emptied handle safe.
    vkDestroySwapchainKHR(device, handle.swapchain, nullptr);

    handle.imageViews.clear();
    handle.images.clear();
    handle.swapchain = VK_NULL_HANDLE;
    handle.format = VK_FORMAT_UNDEFINED;
    handle.extent = {};
}

/// Creates the VkSwapchainKHR and its image views. `oldSwapchain` is
/// handed to Vulkan as-is: if it is not VK_NULL_HANDLE it is RETIRED by
/// this call — even when creation fails — so the caller must treat it as
/// gone (destroy it) whether this succeeds or not.
std::expected<VulkanSwapchainHandle, RenderError> CreateSwapchainResources(
    VkDevice device, VmaAllocator allocator, const SwapchainConfig& config, VkSwapchainKHR oldSwapchain
) noexcept
{
    VkSwapchainCreateInfoKHR createInfo{};
    createInfo.sType = VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR;
    createInfo.surface = config.surface;
    createInfo.minImageCount = config.imageCount;
    createInfo.imageFormat = config.format.format;
    createInfo.imageColorSpace = config.format.colorSpace;
    createInfo.imageExtent = config.extent;
    createInfo.imageArrayLayers = 1;
    // COLOR_ATTACHMENT for a normal render-pass-based draw, TRANSFER_DST
    // so Phase 5.5's "clear to a solid color" proof can use either a
    // render pass clear or a plain vkCmdClearColorImage — left open on
    // purpose rather than betting on which one 5.5 picks.
    createInfo.imageUsage = config.imageUsage;
    createInfo.imageSharingMode = VK_SHARING_MODE_EXCLUSIVE;
    createInfo.preTransform = config.preTransform;
    createInfo.compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR;
    createInfo.presentMode = config.presentMode;
    createInfo.clipped = VK_TRUE;
    createInfo.oldSwapchain = oldSwapchain;

    VkSwapchainKHR swapchain = VK_NULL_HANDLE;
    if (const VkResult result = vkCreateSwapchainKHR(device, &createInfo, nullptr, &swapchain); result != VK_SUCCESS) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "vkCreateSwapchainKHR failed (VkResult=" + std::to_string(result) + ")",
            }
        );
    }

    uint32_t actualImageCount = 0;
    vkGetSwapchainImagesKHR(device, swapchain, &actualImageCount, nullptr);
    std::vector<VkImage> images(actualImageCount);
    vkGetSwapchainImagesKHR(device, swapchain, &actualImageCount, images.data());

    std::vector<VkImageView> imageViews(actualImageCount, VK_NULL_HANDLE);
    for (uint32_t i = 0; i < actualImageCount; ++i) {
        VkImageViewCreateInfo viewInfo{};
        viewInfo.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
        viewInfo.image = images[i];
        viewInfo.viewType = VK_IMAGE_VIEW_TYPE_2D;
        viewInfo.format = config.format.format;
        viewInfo.components = {
            .r = VK_COMPONENT_SWIZZLE_IDENTITY,
            .g = VK_COMPONENT_SWIZZLE_IDENTITY,
            .b = VK_COMPONENT_SWIZZLE_IDENTITY,
            .a = VK_COMPONENT_SWIZZLE_IDENTITY,
        };
        viewInfo.subresourceRange.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
        viewInfo.subresourceRange.baseMipLevel = 0;
        viewInfo.subresourceRange.levelCount = 1;
        viewInfo.subresourceRange.baseArrayLayer = 0;
        viewInfo.subresourceRange.layerCount = 1;

        if (const VkResult result = vkCreateImageView(device, &viewInfo, nullptr, &imageViews[i]);
            result != VK_SUCCESS) {
            // Roll back everything already created before bailing —
            // nothing has been handed to the caller yet to release.
            for (uint32_t created = 0; created < i; ++created) {
                vkDestroyImageView(device, imageViews[created], nullptr);
            }
            vkDestroySwapchainKHR(device, swapchain, nullptr);
            return std::unexpected(
                RenderError{
                    .code = RenderErrorCode::InitializationFailed,
                    .detail = "vkCreateImageView failed for a swapchain image",
                }
            );
        }
    }

    VulkanSwapchainHandle handle;
    handle.surface = config.surface;
    handle.swapchain = swapchain;
    handle.format = config.format.format;
    handle.extent = config.extent;
    handle.readback = (config.imageUsage & VK_IMAGE_USAGE_TRANSFER_SRC_BIT) != 0;
    handle.images = std::move(images);
    handle.imageViews = std::move(imageViews);

    if (config.depthFormat != VK_FORMAT_UNDEFINED) {
        if (auto depth = CreateDepthBuffer(device, allocator, config.depthFormat, config.extent, handle); !depth) {
            DestroySwapchainResources(device, allocator, handle); // also retires the swapchain just made
            return std::unexpected(depth.error());
        }
    }
    return handle;
}

/// Resources of one in-flight slot: what a frame needs to itself, as
/// opposed to what it needs per swapchain image.
struct FrameSlot {
    /// Signaled by vkAcquireNextImageKHR when the acquired image can be
    /// written; waited on by this slot's submit.
    VkSemaphore imageAvailable = VK_NULL_HANDLE;
    /// Signaled when this slot's submit has finished on the GPU. Created
    /// signaled, so the very first wait on it passes.
    VkFence inFlight = VK_NULL_HANDLE;
    /// Reused every time this slot comes around (the pool allows resetting
    /// individual command buffers); freed with the FrameSync.
    VkCommandBuffer commandBuffer = VK_NULL_HANDLE;
    /// Descriptor sets of this slot's per-frame ParameterBlocks; reset when the slot's fence has
    /// passed (BeginFrameSync), i.e. when the frame that used them is known to be finished.
    DescriptorPoolSet descriptorPools{.pools = {}, .next = 0, .freeable = false};
};

/// What FrameSync's void* actually points at for the Vulkan backend; only
/// CreateFrameSync/ReleaseFrameSync/BeginFrameSync/EndFrameSync (this
/// file) ever interpret it.
///
/// Semaphore ownership follows the one rule that holds up under both
/// FIFO and MAILBOX presentation: the semaphore acquire signals belongs to
/// the in-flight *slot* (a slot's previous submit is known to be finished
/// once its fence passed), while the semaphore the submit signals for
/// present to wait on belongs to the swapchain *image* (only the image
/// coming back from the presentation engine proves that the previous
/// present of it consumed the semaphore).
struct VulkanFrameSyncHandle {
    std::vector<FrameSlot> slots;
    std::vector<VkSemaphore> renderFinished; ///< One per swapchain image.
    /// One per swapchain image: the fence of the slot whose frame last
    /// rendered into that image (not owned). Needed when there are more
    /// slots than images, where a slot's own fence does not cover the
    /// image it is handed.
    std::vector<VkFence> imageInFlight;
    /// The VkSwapchainKHR the per-image state above was sized for; a
    /// different one (or a different image count) means the swapchain was
    /// rebuilt since.
    VkSwapchainKHR trackedSwapchain = VK_NULL_HANDLE;
    std::uint32_t currentSlot = 0;
    bool frameOpen = false;         ///< BeginFrame() returned Ready and EndFrame() has not run yet.
    bool acquireSuboptimal = false; ///< The open frame's acquire reported VK_SUBOPTIMAL_KHR.
    bool failed = false;            ///< A failed EndFrame() (or half-done BeginFrame()) left the state unusable.
};

/// Destroys everything a VulkanFrameSyncHandle owns. Safe on a partially
/// built or already emptied handle (vkDestroy*(VK_NULL_HANDLE) are valid
/// no-ops). The caller guarantees the device is idle.
void DestroyFrameSyncResources(VkDevice device, VkCommandPool commandPool, VulkanFrameSyncHandle& handle) noexcept
{
    std::vector<VkCommandBuffer> commandBuffers;
    for (FrameSlot& slot : handle.slots) {
        DestroyDescriptorPools(device, slot.descriptorPools);
        vkDestroySemaphore(device, slot.imageAvailable, nullptr);
        vkDestroyFence(device, slot.inFlight, nullptr);
        if (slot.commandBuffer != VK_NULL_HANDLE) {
            commandBuffers.push_back(slot.commandBuffer);
        }
    }
    if (!commandBuffers.empty()) {
        vkFreeCommandBuffers(
            device, commandPool, static_cast<std::uint32_t>(commandBuffers.size()), commandBuffers.data()
        );
    }
    for (VkSemaphore semaphore : handle.renderFinished) {
        vkDestroySemaphore(device, semaphore, nullptr);
    }

    handle.slots.clear();
    handle.renderFinished.clear();
    handle.imageInFlight.clear();
    handle.trackedSwapchain = VK_NULL_HANDLE;
}

/// (Re)sizes the per-swapchain-image state to `swapchain` and remembers
/// which swapchain that was. The caller guarantees the device is idle:
/// nothing may still be using the semaphores this may replace.
std::expected<void, RenderError>
SyncPerImageState(VkDevice device, VulkanFrameSyncHandle& handle, const VulkanSwapchainHandle& swapchain) noexcept
{
    const std::size_t imageCount = swapchain.images.size();

    if (handle.renderFinished.size() != imageCount) {
        for (VkSemaphore semaphore : handle.renderFinished) {
            vkDestroySemaphore(device, semaphore, nullptr);
        }
        handle.renderFinished.clear();

        VkSemaphoreCreateInfo semaphoreInfo{};
        semaphoreInfo.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO;
        for (std::size_t i = 0; i < imageCount; ++i) {
            VkSemaphore semaphore = VK_NULL_HANDLE;
            if (const VkResult result = vkCreateSemaphore(device, &semaphoreInfo, nullptr, &semaphore);
                result != VK_SUCCESS) {
                for (VkSemaphore created : handle.renderFinished) {
                    vkDestroySemaphore(device, created, nullptr);
                }
                handle.renderFinished.clear();
                return std::unexpected(MakeVkError(RenderErrorCode::InitializationFailed, "vkCreateSemaphore", result));
            }
            handle.renderFinished.push_back(semaphore);
        }
    }

    // Whatever fences the old images were tied to no longer say anything
    // about the new ones.
    handle.imageInFlight.assign(imageCount, VK_NULL_HANDLE);
    handle.trackedSwapchain = swapchain.swapchain;
    return {};
}

/// Maps a Vulkan message severity bit to RenderDevice::LogSeverity for
/// SetLogCallback() — see that method's doc comment for why this is the
/// renderer's own small enum rather than passing the VkDebugUtils* bits
/// straight through.
RenderDevice::LogSeverity ToLogSeverity(VkDebugUtilsMessageSeverityFlagBitsEXT severity)
{
    if (severity >= VK_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT) {
        return RenderDevice::LogSeverity::Error;
    }
    if (severity >= VK_DEBUG_UTILS_MESSAGE_SEVERITY_WARNING_BIT_EXT) {
        return RenderDevice::LogSeverity::Warning;
    }
    if (severity >= VK_DEBUG_UTILS_MESSAGE_SEVERITY_INFO_BIT_EXT) {
        return RenderDevice::LogSeverity::Info;
    }
    return RenderDevice::LogSeverity::Verbose;
}

VKAPI_ATTR VkBool32 VKAPI_CALL DebugMessengerCallback(
    VkDebugUtilsMessageSeverityFlagBitsEXT severity,
    VkDebugUtilsMessageTypeFlagsEXT /*messageType*/,
    const VkDebugUtilsMessengerCallbackDataEXT* callbackData,
    void* userData
)
{
    // Validation output lands on stderr so leak/misuse checks aren't
    // silent, regardless of whether a LogCallback is also set (stderr is
    // always there even before/without a logger; a LogCallback is
    // additional, not a replacement). Errors are additionally counted
    // (renderer/Diagnostics.hpp) so a test can fail on them.
    if (severity >= VK_DEBUG_UTILS_MESSAGE_SEVERITY_WARNING_BIT_EXT) {
        std::fprintf(stderr, "[vulkan] %s\n", callbackData->pMessage);
    }
    if (severity >= VK_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT) {
        detail::NoteValidationError();
    }

    // pUserData is set to the owning VulkanRenderDevice in
    // SetupDebugMessenger() below; forward to whatever LogCallback (if
    // any) SetLogCallback() last installed on it.
    if (userData != nullptr) {
        auto* device = static_cast<VulkanRenderDevice*>(userData);
        device->NotifyLogCallback(ToLogSeverity(severity), callbackData->pMessage);
    }

    return VK_FALSE;
}

} // namespace

VulkanRenderDevice::~VulkanRenderDevice()
{
    Shutdown();
}

bool VulkanRenderDevice::ValidationLayersRequestedAndSupported()
{
#ifndef RENDERER_ENABLE_VALIDATION
    return false;
#else
    uint32_t layerCount = 0;
    vkEnumerateInstanceLayerProperties(&layerCount, nullptr);
    std::vector<VkLayerProperties> layers(layerCount);
    vkEnumerateInstanceLayerProperties(&layerCount, layers.data());

    for (const auto& layer : layers) {
        if (std::strcmp(layer.layerName, kValidationLayerName) == 0) {
            return true;
        }
    }
    // vulkan-validation is an *optional* vcpkg feature (vcpkg.json) —
    // not being installed is not an error, it just means we silently
    // run without validation rather than failing bring-up over it.
    return false;
#endif
}

std::expected<void, RenderError> VulkanRenderDevice::Initialize()
{
    if (const VkResult volkResult = volkInitialize(); volkResult != VK_SUCCESS) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "volkInitialize failed (VkResult=" + std::to_string(volkResult) + ")",
            }
        );
    }

    if (auto result = CreateInstance(); !result) {
        return result;
    }

    if (m_validationEnabled) {
        if (auto result = SetupDebugMessenger(); !result) {
            return result;
        }
    }

    if (auto result = SelectPhysicalDevice(); !result) {
        return result;
    }

    if (auto result = CreateLogicalDeviceAndQueues(); !result) {
        return result;
    }

    if (auto result = CreateAllocator(); !result) {
        return result;
    }

    if (auto result = CreateCommandPool(); !result) {
        return result;
    }

    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::CreateInstance()
{
    m_validationEnabled = ValidationLayersRequestedAndSupported();

    VkApplicationInfo appInfo{};
    appInfo.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO;
    appInfo.pApplicationName = "Coreverse";
    appInfo.applicationVersion = VK_MAKE_VERSION(0, 1, 0);
    appInfo.pEngineName = "Coreverse Engine";
    appInfo.engineVersion = VK_MAKE_VERSION(0, 1, 0);
    appInfo.apiVersion = VK_API_VERSION_1_3;

    std::vector<const char*> extensions;
    // VK_KHR_surface plus whichever platform-specific WSI extension(s)
    // this build was compiled for are required unconditionally —
    // surface creation (Phase 5.3) needs them regardless of whether
    // validation is enabled. Win32/Metal/Android are mutually exclusive with
    // everything else, matching NativeWindowHandle's #if ladder in
    // Surface.hpp. Linux is the one platform where more than one WSI
    // extension can be requested in the same build: Xlib and Wayland
    // are independent CMake options (RENDERER_ENABLE_XLIB /
    // RENDERER_ENABLE_WAYLAND, see renderer/CMakeLists.txt) and either,
    // both, or (checked at configure time) neither-is-rejected can be
    // compiled in — CreateSurface() below picks whichever one the
    // caller's NativeWindowHandle actually filled in at runtime.
    extensions.push_back(VK_KHR_SURFACE_EXTENSION_NAME);
#ifdef _WIN32
    extensions.push_back(VK_KHR_WIN32_SURFACE_EXTENSION_NAME);
#elifdef __APPLE__
    extensions.push_back(VK_EXT_METAL_SURFACE_EXTENSION_NAME);
#elif defined(__ANDROID__)
    extensions.push_back(VK_KHR_ANDROID_SURFACE_EXTENSION_NAME);
#elif defined(__linux__)
    #if defined(VK_USE_PLATFORM_XLIB_KHR)
    extensions.push_back(VK_KHR_XLIB_SURFACE_EXTENSION_NAME);
    #endif
    #if defined(VK_USE_PLATFORM_WAYLAND_KHR)
    extensions.push_back(VK_KHR_WAYLAND_SURFACE_EXTENSION_NAME);
    #endif
#endif
    if (m_validationEnabled) {
        extensions.push_back(VK_EXT_DEBUG_UTILS_EXTENSION_NAME);
    }

    std::vector<const char*> layers;
    if (m_validationEnabled) {
        layers.push_back(kValidationLayerName);
    }

    VkInstanceCreateInfo createInfo{};
    createInfo.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO;
    createInfo.pApplicationInfo = &appInfo;
    createInfo.enabledExtensionCount = static_cast<uint32_t>(extensions.size());
    createInfo.ppEnabledExtensionNames = extensions.data();
    createInfo.enabledLayerCount = static_cast<uint32_t>(layers.size());
    createInfo.ppEnabledLayerNames = layers.data();

    if (const VkResult result = vkCreateInstance(&createInfo, nullptr, &m_instance); result != VK_SUCCESS) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "vkCreateInstance failed (VkResult=" + std::to_string(result) + ")",
            }
        );
    }

    volkLoadInstance(m_instance);
    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::SetupDebugMessenger()
{
    VkDebugUtilsMessengerCreateInfoEXT createInfo{};
    createInfo.sType = VK_STRUCTURE_TYPE_DEBUG_UTILS_MESSENGER_CREATE_INFO_EXT;
    createInfo.messageSeverity =
        VK_DEBUG_UTILS_MESSAGE_SEVERITY_WARNING_BIT_EXT | VK_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT;
    createInfo.messageType = VK_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT |
                             VK_DEBUG_UTILS_MESSAGE_TYPE_VALIDATION_BIT_EXT |
                             VK_DEBUG_UTILS_MESSAGE_TYPE_PERFORMANCE_BIT_EXT;
    createInfo.pfnUserCallback = DebugMessengerCallback;
    createInfo.pUserData = this; // see DebugMessengerCallback's use of userData above

    // volk loads extension entry points (incl. vkCreateDebugUtilsMessengerEXT)
    // automatically once volkLoadInstance() ran with the extension enabled —
    // no manual vkGetInstanceProcAddr lookup needed.
    if (const VkResult result = vkCreateDebugUtilsMessengerEXT(m_instance, &createInfo, nullptr, &m_debugMessenger);
        result != VK_SUCCESS) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "vkCreateDebugUtilsMessengerEXT failed",
            }
        );
    }
    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::SelectPhysicalDevice()
{
    uint32_t deviceCount = 0;
    vkEnumeratePhysicalDevices(m_instance, &deviceCount, nullptr);
    if (deviceCount == 0) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::NoSuitableDevice, .detail = "No Vulkan-capable physical devices found"}
        );
    }

    std::vector<VkPhysicalDevice> devices(deviceCount);
    vkEnumeratePhysicalDevices(m_instance, &deviceCount, devices.data());

    // Prefer a discrete GPU; fall back to whatever enumerates first
    // (integrated GPU, software rasterizer, ...) rather than failing —
    // Phase 5 just needs *a* working device, not the best one.
    VkPhysicalDevice fallback = VK_NULL_HANDLE;
    for (VkPhysicalDevice candidate : devices) {
        VkPhysicalDeviceProperties props{};
        vkGetPhysicalDeviceProperties(candidate, &props);

        if (fallback == VK_NULL_HANDLE) {
            fallback = candidate;
        }

        if (props.deviceType == VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU) {
            m_physicalDevice = candidate;
            m_deviceName = props.deviceName;
            break;
        }
    }

    if (m_physicalDevice == VK_NULL_HANDLE) {
        m_physicalDevice = fallback;
        VkPhysicalDeviceProperties props{};
        vkGetPhysicalDeviceProperties(m_physicalDevice, &props);
        m_deviceName = props.deviceName;
    }

    uint32_t familyCount = 0;
    vkGetPhysicalDeviceQueueFamilyProperties(m_physicalDevice, &familyCount, nullptr);
    std::vector<VkQueueFamilyProperties> families(familyCount);
    vkGetPhysicalDeviceQueueFamilyProperties(m_physicalDevice, &familyCount, families.data());

    for (uint32_t i = 0; i < familyCount; ++i) {
        if ((families[i].queueFlags & VK_QUEUE_GRAPHICS_BIT) != 0U) {
            m_graphicsQueueFamily = i;
            break;
        }
    }

    if (m_graphicsQueueFamily == UINT32_MAX) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::NoSuitableDevice,
                .detail = "Selected device has no graphics-capable queue family",
            }
        );
    }

    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::CreateLogicalDeviceAndQueues()
{
    constexpr float queuePriority = 1.0F;

    VkDeviceQueueCreateInfo queueCreateInfo{};
    queueCreateInfo.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO;
    queueCreateInfo.queueFamilyIndex = m_graphicsQueueFamily;
    queueCreateInfo.queueCount = 1;
    queueCreateInfo.pQueuePriorities = &queuePriority;

    VkDeviceCreateInfo deviceCreateInfo{};
    deviceCreateInfo.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO;
    deviceCreateInfo.queueCreateInfoCount = 1;
    deviceCreateInfo.pQueueCreateInfos = &queueCreateInfo;

    // VK_KHR_swapchain is a device extension, not an instance one — it
    // has to be requested here, or vkCreateSwapchainKHR and the rest of
    // Phase 5.4's swapchain calls are never loaded (volk leaves them null,
    // which crashes on the first call rather than failing cleanly).
    static constexpr const char* kDeviceExtensions[] = {VK_KHR_SWAPCHAIN_EXTENSION_NAME};
    deviceCreateInfo.enabledExtensionCount = 1;
    deviceCreateInfo.ppEnabledExtensionNames = kDeviceExtensions;

    // Vulkan 1.3 dynamic rendering.md (vkCmdBeginRendering) backs the graphics pass. Enable it when
    // the device offers it; without it the device still works for ClearColor() and the graphics
    // pass calls report RenderErrorCode::Unsupported (e.g. older MoltenVK).
    VkPhysicalDeviceProperties deviceProps{};
    vkGetPhysicalDeviceProperties(m_physicalDevice, &deviceProps);
    VkPhysicalDeviceVulkan13Features supported13{};
    supported13.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES;
    VkPhysicalDeviceVulkan12Features supported12{};
    supported12.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES;
    if (deviceProps.apiVersion >= VK_API_VERSION_1_2) {
        VkPhysicalDeviceFeatures2 supported{};
        supported.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2;
        supported.pNext = &supported12;
        if (deviceProps.apiVersion >= VK_API_VERSION_1_3) {
            supported12.pNext = &supported13;
        }
        vkGetPhysicalDeviceFeatures2(m_physicalDevice, &supported);
    }
    m_dynamicRendering = deviceProps.apiVersion >= VK_API_VERSION_1_3 && supported13.dynamicRendering == VK_TRUE;
    const bool hasSynchronization2 =
        deviceProps.apiVersion >= VK_API_VERSION_1_3 && supported13.synchronization2 == VK_TRUE;
    m_synchronization2 = hasSynchronization2 && !EnvFlagSet("CV_RENDERER_LEGACY_BARRIERS");
    VkPhysicalDeviceVulkan13Features enabled13{};
    enabled13.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES;
    enabled13.dynamicRendering = m_dynamicRendering ? VK_TRUE : VK_FALSE;
    enabled13.synchronization2 = hasSynchronization2 ? VK_TRUE : VK_FALSE;
    if (m_dynamicRendering || hasSynchronization2) {
        deviceCreateInfo.pNext = &enabled13;
    }

    // Bindless (descriptor indexing, core in Vulkan 1.2): enabled only when the device offers every
    // feature a BindlessTable needs and limits that allow a useful table; see BindlessCapabilities.
    // CV_RENDERER_NO_BINDLESS forces the fallback path for tests on hardware that has it.
    VkPhysicalDeviceVulkan12Features enabled12{};
    enabled12.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES;
    if (deviceProps.apiVersion >= VK_API_VERSION_1_2 && !EnvFlagSet("CV_RENDERER_NO_BINDLESS") &&
        supported12.runtimeDescriptorArray == VK_TRUE &&
        supported12.shaderSampledImageArrayNonUniformIndexing == VK_TRUE &&
        supported12.descriptorBindingSampledImageUpdateAfterBind == VK_TRUE &&
        supported12.descriptorBindingPartiallyBound == VK_TRUE &&
        supported12.descriptorBindingUpdateUnusedWhilePending == VK_TRUE) {
        VkPhysicalDeviceVulkan12Properties properties12{};
        properties12.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_PROPERTIES;
        VkPhysicalDeviceProperties2 properties2{};
        properties2.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2;
        properties2.pNext = &properties12;
        vkGetPhysicalDeviceProperties2(m_physicalDevice, &properties2);
        // Sized for what a table is for (thousands of textures), not for what the limits allow in theory.
        constexpr std::uint32_t kTextureCap = 1U << 20;
        constexpr std::uint32_t kSamplerCap = 1U << 12;
        const std::uint32_t textures = std::min({
            properties12.maxPerStageDescriptorUpdateAfterBindSampledImages,
            properties12.maxDescriptorSetUpdateAfterBindSampledImages,
            properties12.maxPerStageUpdateAfterBindResources,
            kTextureCap,
        });
        const std::uint32_t samplers = std::min({
            properties12.maxPerStageDescriptorUpdateAfterBindSamplers,
            properties12.maxDescriptorSetUpdateAfterBindSamplers,
            properties12.maxPerStageUpdateAfterBindResources,
            kSamplerCap,
        });
        if (textures >= kMinBindlessTextures && samplers >= kMinBindlessSamplers) {
            m_bindless = BindlessCapabilities{.supported = true, .maxTextures = textures, .maxSamplers = samplers};
            enabled12.descriptorIndexing = VK_TRUE;
            enabled12.runtimeDescriptorArray = VK_TRUE;
            enabled12.shaderSampledImageArrayNonUniformIndexing = VK_TRUE;
            enabled12.descriptorBindingSampledImageUpdateAfterBind = VK_TRUE;
            enabled12.descriptorBindingPartiallyBound = VK_TRUE;
            enabled12.descriptorBindingUpdateUnusedWhilePending = VK_TRUE;
            // Vulkan declares pNext const here, non-const there
            // NOLINTNEXTLINE(cppcoreguidelines-pro-type-const-cast)
            enabled12.pNext = const_cast<void*>(deviceCreateInfo.pNext); // keeps the 1.3 features in the chain
            deviceCreateInfo.pNext = &enabled12;
        }
    }

    // Core features: only anisotropic filtering, and only when the device has it.
    VkPhysicalDeviceFeatures supportedCore{};
    vkGetPhysicalDeviceFeatures(m_physicalDevice, &supportedCore);
    m_samplerAnisotropy = supportedCore.samplerAnisotropy == VK_TRUE;
    m_maxSamplerAnisotropy = deviceProps.limits.maxSamplerAnisotropy;
    m_uniformBufferAlignment =
        std::max<std::size_t>(1, static_cast<std::size_t>(deviceProps.limits.minUniformBufferOffsetAlignment));
    m_maxUniformBufferRange = deviceProps.limits.maxUniformBufferRange;
    m_maxBoundDescriptorSets = deviceProps.limits.maxBoundDescriptorSets;
    VkPhysicalDeviceFeatures enabledCore{};
    enabledCore.samplerAnisotropy = m_samplerAnisotropy ? VK_TRUE : VK_FALSE;
    deviceCreateInfo.pEnabledFeatures = &enabledCore;

    // No device layers: they were deprecated in Vulkan 1.0.13 and the validation layer is
    // enabled on the instance only (see CreateInstance). The spec requires
    // VkDeviceCreateInfo::enabledLayerCount to be 0 (VUID-VkDeviceCreateInfo-enabledLayerCount-12384),
    // and the validation layer reports a violation of it as an error, which made every GPU
    // test fail under CV_REQUIRE_VALIDATION.
    deviceCreateInfo.enabledLayerCount = 0;
    deviceCreateInfo.ppEnabledLayerNames = nullptr;

    if (const VkResult result = vkCreateDevice(m_physicalDevice, &deviceCreateInfo, nullptr, &m_device);
        result != VK_SUCCESS) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "vkCreateDevice failed (VkResult=" + std::to_string(result) + ")",
            }
        );
    }

    volkLoadDevice(m_device);
    vkGetDeviceQueue(m_device, m_graphicsQueueFamily, 0, &m_graphicsQueue);

    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::CreateAllocator()
{
    // VMA's dynamic function loading no longer auto-detects volk; it
    // requires vkGetInstanceProcAddr/vkGetDeviceProcAddr explicitly via
    // pVulkanFunctions (everything else it needs, it resolves itself
    // from those two). Both are volk globals, already loaded by the
    // volkInitialize()/volkLoadInstance() calls earlier in Initialize().
    VmaVulkanFunctions vulkanFunctions{};
    vulkanFunctions.vkGetInstanceProcAddr = vkGetInstanceProcAddr;
    vulkanFunctions.vkGetDeviceProcAddr = vkGetDeviceProcAddr;

    VmaAllocatorCreateInfo allocatorInfo{};
    allocatorInfo.vulkanApiVersion = VK_API_VERSION_1_3;
    allocatorInfo.physicalDevice = m_physicalDevice;
    allocatorInfo.device = m_device;
    allocatorInfo.instance = m_instance;
    allocatorInfo.pVulkanFunctions = &vulkanFunctions;

    if (const VkResult result = vmaCreateAllocator(&allocatorInfo, &m_allocator); result != VK_SUCCESS) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "vmaCreateAllocator failed (VkResult=" + std::to_string(result) + ")",
            }
        );
    }
    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::CreateCommandPool()
{
    VkCommandPoolCreateInfo poolInfo{};
    poolInfo.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO;
    // RESET_COMMAND_BUFFER: FrameSync re-records the same command buffers
    // across frames (vkResetCommandBuffer, then Begin) instead of
    // allocating fresh ones every time.
    poolInfo.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
    poolInfo.queueFamilyIndex = m_graphicsQueueFamily;

    if (const VkResult result = vkCreateCommandPool(m_device, &poolInfo, nullptr, &m_commandPool);
        result != VK_SUCCESS) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "vkCreateCommandPool failed (VkResult=" + std::to_string(result) + ")",
            }
        );
    }
    return {};
}

std::expected<Buffer, RenderError> VulkanRenderDevice::CreateBuffer(const BufferDesc& desc) noexcept
{
    if (desc.size == 0) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::InitializationFailed, .detail = "Buffer size must be non-zero"}
        );
    }

    VkBufferUsageFlags usageFlags = 0;
    if (HasFlag(desc.usage, BufferUsage::VertexBuffer)) {
        usageFlags |= VK_BUFFER_USAGE_VERTEX_BUFFER_BIT;
    }
    if (HasFlag(desc.usage, BufferUsage::IndexBuffer)) {
        usageFlags |= VK_BUFFER_USAGE_INDEX_BUFFER_BIT;
    }
    if (HasFlag(desc.usage, BufferUsage::UniformBuffer)) {
        usageFlags |= VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT;
    }
    if (HasFlag(desc.usage, BufferUsage::TransferSrc)) {
        usageFlags |= VK_BUFFER_USAGE_TRANSFER_SRC_BIT;
    }
    if (HasFlag(desc.usage, BufferUsage::TransferDst)) {
        usageFlags |= VK_BUFFER_USAGE_TRANSFER_DST_BIT;
    }

    VkBufferCreateInfo bufferInfo{};
    bufferInfo.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
    bufferInfo.size = static_cast<VkDeviceSize>(desc.size);
    bufferInfo.usage = usageFlags;
    bufferInfo.sharingMode = VK_SHARING_MODE_EXCLUSIVE;

    VmaAllocationCreateInfo allocInfo{};
    switch (desc.memoryUsage) {
        case BufferMemoryUsage::GpuOnly:
            allocInfo.usage = VMA_MEMORY_USAGE_AUTO_PREFER_DEVICE;
            break;
        case BufferMemoryUsage::CpuToGpu:
            allocInfo.usage = VMA_MEMORY_USAGE_AUTO_PREFER_DEVICE;
            allocInfo.flags = VMA_ALLOCATION_CREATE_HOST_ACCESS_SEQUENTIAL_WRITE_BIT | VMA_ALLOCATION_CREATE_MAPPED_BIT;
            break;
        case BufferMemoryUsage::GpuToCpu:
            allocInfo.usage = VMA_MEMORY_USAGE_AUTO_PREFER_HOST;
            allocInfo.flags = VMA_ALLOCATION_CREATE_HOST_ACCESS_RANDOM_BIT | VMA_ALLOCATION_CREATE_MAPPED_BIT;
            break;
    }

    VkBuffer buffer = VK_NULL_HANDLE;
    VmaAllocation allocation = VK_NULL_HANDLE;
    VmaAllocationInfo allocationInfo{};
    if (const VkResult result =
            vmaCreateBuffer(m_allocator, &bufferInfo, &allocInfo, &buffer, &allocation, &allocationInfo);
        result != VK_SUCCESS) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::OutOfMemory,
                .detail = "vmaCreateBuffer failed (VkResult=" + std::to_string(result) + ")",
            }
        );
    }

    // Buffer only stores a backend-agnostic void*; this heap-allocated
    // pair is what the Vulkan backend puts behind it so ReleaseBuffer()
    // can hand both handles back to VMA later.
    // out of memory terminates
    // NOLINTNEXTLINE(bugprone-unhandled-exception-at-new)
    auto* handle = new VulkanBufferHandle{
        .buffer = buffer,
        .allocation = allocation,
        .hostAccess = desc.memoryUsage != BufferMemoryUsage::GpuOnly,
        .mapped = allocationInfo.pMappedData,
        .usage = desc.usage,
    };
    return RenderDevice::MakeBuffer(this, handle, desc.size);
}

void VulkanRenderDevice::ReleaseBuffer(void* nativeHandle) noexcept
{
    if (nativeHandle == nullptr) {
        return;
    }
    auto* handle = static_cast<VulkanBufferHandle*>(nativeHandle);
    vmaDestroyBuffer(m_allocator, handle->buffer, handle->allocation);
    delete handle;
}

std::expected<Surface, RenderError> VulkanRenderDevice::CreateSurface(const NativeWindowHandle& handle) noexcept
{
    VkSurfaceKHR surface = VK_NULL_HANDLE;
    VkResult result = VK_ERROR_EXTENSION_NOT_PRESENT;

#ifdef _WIN32
    if (handle.hwnd != nullptr) {
        VkWin32SurfaceCreateInfoKHR createInfo{};
        createInfo.sType = VK_STRUCTURE_TYPE_WIN32_SURFACE_CREATE_INFO_KHR;
        createInfo.hinstance = static_cast<HINSTANCE>(handle.hinstance);
        createInfo.hwnd = static_cast<HWND>(handle.hwnd);
        result = vkCreateWin32SurfaceKHR(m_instance, &createInfo, nullptr, &surface);
    }
#elifdef __APPLE__
    if (handle.metalLayer != nullptr) {
        VkMetalSurfaceCreateInfoEXT createInfo{};
        createInfo.sType = VK_STRUCTURE_TYPE_METAL_SURFACE_CREATE_INFO_EXT;
        createInfo.pLayer = static_cast<const CAMetalLayer*>(handle.metalLayer);
        result = vkCreateMetalSurfaceEXT(m_instance, &createInfo, nullptr, &surface);
    }
#elif defined(__ANDROID__)
    if (handle.nativeWindow != nullptr) {
        VkAndroidSurfaceCreateInfoKHR createInfo{};
        createInfo.sType = VK_STRUCTURE_TYPE_ANDROID_SURFACE_CREATE_INFO_KHR;
        createInfo.window = static_cast<ANativeWindow*>(handle.nativeWindow);
        result = vkCreateAndroidSurfaceKHR(m_instance, &createInfo, nullptr, &surface);
    }
#elif defined(__linux__)
    // Both backends may be compiled in at once (see renderer/CMakeLists.txt),
    // so pick whichever one the caller actually populated — Xlib first
    // for parity with the previous X11-only behavior, falling through
    // to Wayland only if Xlib didn't handle it (either because it isn't
    // compiled in, or because the caller left xlibDisplay null).
    bool handled = false;
    #if defined(VK_USE_PLATFORM_XLIB_KHR)
    if (!handled && handle.xlibDisplay != nullptr) {
        VkXlibSurfaceCreateInfoKHR createInfo{};
        createInfo.sType = VK_STRUCTURE_TYPE_XLIB_SURFACE_CREATE_INFO_KHR;
        createInfo.dpy = static_cast<Display*>(handle.xlibDisplay);
        createInfo.window = static_cast<Window>(handle.xlibWindow);
        result = vkCreateXlibSurfaceKHR(m_instance, &createInfo, nullptr, &surface);
        handled = true;
    }
    #endif
    #if defined(VK_USE_PLATFORM_WAYLAND_KHR)
    // struct wl_display/wl_surface are forward-declared by
    // vulkan_wayland.h itself (see the CMakeLists.txt comment above) —
    // we never dereference them, only hand the pointers Qt/the caller
    // gave us straight to the Vulkan WSI extension, so no
    // wayland-client header is needed here either.
    if (!handled && handle.waylandDisplay != nullptr) {
        VkWaylandSurfaceCreateInfoKHR createInfo{};
        createInfo.sType = VK_STRUCTURE_TYPE_WAYLAND_SURFACE_CREATE_INFO_KHR;
        createInfo.display = static_cast<struct wl_display*>(handle.waylandDisplay);
        createInfo.surface = static_cast<struct wl_surface*>(handle.waylandSurface);
        result = vkCreateWaylandSurfaceKHR(m_instance, &createInfo, nullptr, &surface);
        handled = true;
    }
    #endif
#endif

    if (result != VK_SUCCESS) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "surface creation failed (VkResult=" + std::to_string(result) + ")",
            }
        );
    }

    return RenderDevice::MakeSurface(this, surface);
}

void VulkanRenderDevice::ReleaseSurface(void* nativeHandle) noexcept
{
    if (nativeHandle == nullptr) {
        return;
    }
    vkDestroySurfaceKHR(m_instance, static_cast<VkSurfaceKHR>(nativeHandle), nullptr);
}

std::expected<Swapchain, RenderError>
VulkanRenderDevice::CreateSwapchain(const Surface& surface, const SwapchainDesc& desc) noexcept
{
    if (!surface.IsValid()) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "CreateSwapchain called with an invalid Surface",
            }
        );
    }
    auto* const vkSurface = static_cast<VkSurfaceKHR>(surface.GetNativeHandle());

    auto config = QuerySwapchainConfig(m_physicalDevice, m_graphicsQueueFamily, vkSurface, desc);
    if (!config) {
        return std::unexpected(std::move(config.error()));
    }

    auto resources = CreateSwapchainResources(m_device, m_allocator, *config, VK_NULL_HANDLE);
    if (!resources) {
        return std::unexpected(std::move(resources.error()));
    }

    const auto imageCount = static_cast<std::uint32_t>(resources->images.size());
    const Extent2D extent{.width = resources->extent.width, .height = resources->extent.height};
    // out of memory terminates
    // NOLINTNEXTLINE(bugprone-unhandled-exception-at-new)
    auto* handle = new VulkanSwapchainHandle(std::move(*resources));
    return RenderDevice::MakeSwapchain(this, handle, imageCount, extent);
}

std::expected<void, RenderError> VulkanRenderDevice::RebuildSwapchain(
    void* nativeHandle, const Surface& surface, const SwapchainDesc& desc, SwapchainInfo& info
) noexcept
{
    if (!surface.IsValid()) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "Swapchain::Recreate called with an invalid Surface",
            }
        );
    }
    auto* handle = static_cast<VulkanSwapchainHandle*>(nativeHandle);
    auto* const vkSurface = static_cast<VkSurfaceKHR>(surface.GetNativeHandle());

    if (vkSurface != handle->surface) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "Swapchain::Recreate called with a different Surface than the swapchain was created from",
            }
        );
    }

    // Everything that can be checked without creating anything happens
    // first, so ZeroExtent & co. leave the existing swapchain untouched.
    auto config = QuerySwapchainConfig(m_physicalDevice, m_graphicsQueueFamily, vkSurface, desc);
    if (!config) {
        return std::unexpected(std::move(config.error()));
    }

    // Nothing tracks frames in flight yet (Phase 6.4), so the only way to
    // know the old images are no longer in use is to wait for the device.
    WaitIdle();

    // Handing the old swapchain over lets the driver recycle its
    // resources for the new one. Either way it is retired by this call.
    auto resources = CreateSwapchainResources(m_device, m_allocator, *config, handle->swapchain);
    DestroySwapchainResources(m_device, m_allocator, *handle);

    if (!resources) {
        // The old swapchain is gone and there is no replacement: leave
        // an empty-but-valid object that a later Recreate() can revive
        // (Acquire()/Present() report OutOfDate meanwhile).
        info = SwapchainInfo{};
        return std::unexpected(std::move(resources.error()));
    }

    *handle = std::move(*resources);
    info.imageCount = static_cast<std::uint32_t>(handle->images.size());
    info.extent = Extent2D{.width = handle->extent.width, .height = handle->extent.height};
    return {};
}

void VulkanRenderDevice::ReleaseSwapchain(void* nativeHandle) noexcept
{
    if (nativeHandle == nullptr) {
        return;
    }
    auto* handle = static_cast<VulkanSwapchainHandle*>(nativeHandle);
    DestroySwapchainResources(m_device, m_allocator, *handle);
    delete handle;
}

std::expected<AcquireResult, RenderError>
VulkanRenderDevice::AcquireSwapchainImage(void* nativeHandle, void* signalSemaphore, std::uint64_t timeoutNs) noexcept
{
    if (m_deviceLostSimulated.load(std::memory_order_relaxed)) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::DeviceLost, .detail = "simulated device loss (testing)"}
        );
    }
    auto* handle = static_cast<VulkanSwapchainHandle*>(nativeHandle);
    auto* const semaphore = static_cast<VkSemaphore>(signalSemaphore);

    // Emptied by a failed Swapchain::Recreate(): there is nothing to
    // acquire from until a later Recreate() succeeds.
    if (handle->swapchain == VK_NULL_HANDLE) {
        return AcquireResult{.imageIndex = 0, .status = SwapchainStatus::OutOfDate};
    }

    VkFence fence = VK_NULL_HANDLE;
    if (semaphore == VK_NULL_HANDLE) {
        // No semaphore for the GPU to signal into — fall back to a
        // fence and wait on it ourselves, so this call stays usable
        // stand-alone (the single-shot tests still call it exactly this
        // way; a render loop goes through FrameSync instead). Vulkan
        // requires at least one of {semaphore, fence} to be valid.
        VkFenceCreateInfo fenceInfo{};
        fenceInfo.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO;
        if (const VkResult result = vkCreateFence(m_device, &fenceInfo, nullptr, &fence); result != VK_SUCCESS) {
            return std::unexpected(MakeVkError(RenderErrorCode::InitializationFailed, "vkCreateFence", result));
        }
    }

    uint32_t imageIndex = 0;
    const VkResult acquireResult =
        vkAcquireNextImageKHR(m_device, handle->swapchain, timeoutNs, semaphore, fence, &imageIndex);

    if (fence != VK_NULL_HANDLE) {
        if (acquireResult == VK_SUCCESS || acquireResult == VK_SUBOPTIMAL_KHR) {
            vkWaitForFences(m_device, 1, &fence, VK_TRUE, kFenceWaitTimeoutNs);
        }
        vkDestroyFence(m_device, fence, nullptr);
    }

    switch (acquireResult) {
        case VK_SUCCESS:
            return AcquireResult{.imageIndex = imageIndex, .status = SwapchainStatus::Ok};
        case VK_SUBOPTIMAL_KHR:
            return AcquireResult{.imageIndex = imageIndex, .status = SwapchainStatus::Suboptimal};
        case VK_ERROR_OUT_OF_DATE_KHR:
            return AcquireResult{.imageIndex = 0, .status = SwapchainStatus::OutOfDate};
        case VK_TIMEOUT:
        case VK_NOT_READY:
            return AcquireResult{.imageIndex = 0, .status = SwapchainStatus::NotReady};
        default:
            return std::unexpected(MakeVkError(RenderErrorCode::Unknown, "vkAcquireNextImageKHR", acquireResult));
    }
}

std::expected<SwapchainStatus, RenderError>
VulkanRenderDevice::PresentSwapchainImage(void* nativeHandle, std::uint32_t imageIndex, void* waitSemaphore) noexcept
{
    if (m_deviceLostSimulated.load(std::memory_order_relaxed)) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::DeviceLost, .detail = "simulated device loss (testing)"}
        );
    }
    auto* handle = static_cast<VulkanSwapchainHandle*>(nativeHandle);
    auto* const semaphore = static_cast<VkSemaphore>(waitSemaphore);

    if (handle->swapchain == VK_NULL_HANDLE) {
        return SwapchainStatus::OutOfDate; // emptied by a failed Recreate(), see Acquire
    }

    VkPresentInfoKHR presentInfo{};
    presentInfo.sType = VK_STRUCTURE_TYPE_PRESENT_INFO_KHR;
    if (semaphore != VK_NULL_HANDLE) {
        presentInfo.waitSemaphoreCount = 1;
        presentInfo.pWaitSemaphores = &semaphore;
    }
    presentInfo.swapchainCount = 1;
    presentInfo.pSwapchains = &handle->swapchain;
    presentInfo.pImageIndices = &imageIndex;

    const VkResult result = vkQueuePresentKHR(m_graphicsQueue, &presentInfo);
    switch (result) {
        case VK_SUCCESS:
            return SwapchainStatus::Ok;
        case VK_SUBOPTIMAL_KHR:
            return SwapchainStatus::Suboptimal;
        case VK_ERROR_OUT_OF_DATE_KHR:
            return SwapchainStatus::OutOfDate;
        default:
            return std::unexpected(MakeVkError(RenderErrorCode::Unknown, "vkQueuePresentKHR", result));
    }
}

void* VulkanRenderDevice::GetSwapchainImageHandle(void* swapchainNativeHandle, std::uint32_t index) noexcept
{
    auto* handle = static_cast<VulkanSwapchainHandle*>(swapchainNativeHandle);
    if (index >= handle->images.size()) {
        return nullptr;
    }
    // VkImage is itself a non-dispatchable handle (a pointer on 64-bit
    // builds), so it converts to void* directly — the caller gets it
    // back the same way Buffer/Surface/Swapchain's own native handles
    // work.
    return handle->images[index];
}

std::expected<CommandBuffer, RenderError> VulkanRenderDevice::AcquireCommandBuffer() noexcept
{
    VkCommandBufferAllocateInfo allocInfo{};
    allocInfo.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO;
    allocInfo.commandPool = m_commandPool;
    allocInfo.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
    allocInfo.commandBufferCount = 1;

    VkCommandBuffer commandBuffer = VK_NULL_HANDLE;
    if (const VkResult result = vkAllocateCommandBuffers(m_device, &allocInfo, &commandBuffer); result != VK_SUCCESS) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "vkAllocateCommandBuffers failed (VkResult=" + std::to_string(result) + ")",
            }
        );
    }

    // Borrowed, not owned (CommandBuffer.hpp) — the pool it came from
    // frees it implicitly at Shutdown(); there is deliberately no
    // ReleaseCommandBuffer path to call.
    return RenderDevice::MakeCommandBuffer(this, commandBuffer);
}

std::expected<void, RenderError> VulkanRenderDevice::BeginCommandBuffer(void* commandBufferHandle) noexcept
{
    auto* const commandBuffer = static_cast<VkCommandBuffer>(commandBufferHandle);

    VkCommandBufferBeginInfo beginInfo{};
    beginInfo.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
    beginInfo.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;

    if (const VkResult result = vkBeginCommandBuffer(commandBuffer, &beginInfo); result != VK_SUCCESS) {
        return std::unexpected(MakeVkError(RenderErrorCode::Unknown, "vkBeginCommandBuffer", result));
    }
    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::EndCommandBuffer(void* commandBufferHandle) noexcept
{
    auto* const commandBuffer = static_cast<VkCommandBuffer>(commandBufferHandle);

    if (const VkResult result = vkEndCommandBuffer(commandBuffer); result != VK_SUCCESS) {
        return std::unexpected(MakeVkError(RenderErrorCode::Unknown, "vkEndCommandBuffer", result));
    }
    return {};
}

std::expected<void, RenderError>
VulkanRenderDevice::RecordClearColor(void* commandBufferHandle, void* imageHandle, const ClearColor& color) noexcept
{
    auto* const commandBuffer = static_cast<VkCommandBuffer>(commandBufferHandle);
    auto* const image = static_cast<VkImage>(imageHandle);

    // A freshly acquired swapchain image starts life in
    // VK_IMAGE_LAYOUT_UNDEFINED; vkCmdClearColorImage needs it in
    // TRANSFER_DST_OPTIMAL, and presenting afterward needs
    // PRESENT_SRC_KHR — this pair of barriers is the entire "render
    // pass" this milestone needs, deliberately skipping a real
    // VkRenderPass/VkFramebuffer for a single clear.
    VkImageSubresourceRange range{};
    range.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    range.baseMipLevel = 0;
    range.levelCount = 1;
    range.baseArrayLayer = 0;
    range.layerCount = 1;

    // The source stage is TRANSFER, not TOP_OF_PIPE: Submit() waits for the acquire semaphore at
    // the transfer stage (among others), and the layout transition has to be ordered after that
    // wait - a TOP_OF_PIPE source scope does not include it, which synchronization validation
    // reports as a WRITE_AFTER_READ hazard against the presentation engine's read of the image.
    CmdImageBarrier(
        commandBuffer,
        m_synchronization2,
        {
            .image = image,
            .range = range,
            .oldLayout = VK_IMAGE_LAYOUT_UNDEFINED,
            .newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
            .srcStage = VK_PIPELINE_STAGE_2_TRANSFER_BIT,
            .srcAccess = 0,
            .dstStage = VK_PIPELINE_STAGE_2_TRANSFER_BIT,
            .dstAccess = VK_ACCESS_2_TRANSFER_WRITE_BIT,
        }
    );

    VkClearColorValue clearValue{};
    clearValue.float32[0] = color.r;
    clearValue.float32[1] = color.g;
    clearValue.float32[2] = color.b;
    clearValue.float32[3] = color.a;

    vkCmdClearColorImage(commandBuffer, image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, &clearValue, 1, &range);

    CmdImageBarrier(
        commandBuffer,
        m_synchronization2,
        {
            .image = image,
            .range = range,
            .oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
            .newLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
            .srcStage = VK_PIPELINE_STAGE_2_TRANSFER_BIT,
            .srcAccess = VK_ACCESS_2_TRANSFER_WRITE_BIT,
            .dstStage = VK_PIPELINE_STAGE_2_BOTTOM_OF_PIPE_BIT,
            .dstAccess = 0,
        }
    );

    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::Submit(
    const CommandBuffer& commandBuffer, void* waitSemaphore, void* signalSemaphore, void* fence
) noexcept
{
    if (m_deviceLostSimulated.load(std::memory_order_relaxed)) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::DeviceLost, .detail = "simulated device loss (testing)"}
        );
    }
    auto* const vkCommandBuffer = static_cast<VkCommandBuffer>(commandBuffer.GetNativeHandle());
    auto* const wait = static_cast<VkSemaphore>(waitSemaphore);
    auto* const signal = static_cast<VkSemaphore>(signalSemaphore);
    auto* const vkFence = static_cast<VkFence>(fence);

    // Matches RecordClearColor()'s first barrier: whatever waits on
    // `wait` only needs to block the transfer stage, not the whole
    // pipeline, since a clear is the only work submitted so far. The first
    // real graphics pass must change this to
    // VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT (the stage where the
    // swapchain image is first written).
    // The image is first touched at the transfer stage by ClearColor() and at the color
    // attachment output stage by the graphics pass (BeginRendering()); wait for both.
    constexpr VkPipelineStageFlags waitStage =
        VK_PIPELINE_STAGE_TRANSFER_BIT | VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;

    VkSubmitInfo submitInfo{};
    submitInfo.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
    submitInfo.commandBufferCount = 1;
    submitInfo.pCommandBuffers = &vkCommandBuffer;
    if (wait != VK_NULL_HANDLE) {
        submitInfo.waitSemaphoreCount = 1;
        submitInfo.pWaitSemaphores = &wait;
        submitInfo.pWaitDstStageMask = &waitStage;
    }
    if (signal != VK_NULL_HANDLE) {
        submitInfo.signalSemaphoreCount = 1;
        submitInfo.pSignalSemaphores = &signal;
    }

    if (const VkResult result = vkQueueSubmit(m_graphicsQueue, 1, &submitInfo, vkFence); result != VK_SUCCESS) {
        return std::unexpected(MakeVkError(RenderErrorCode::Unknown, "vkQueueSubmit", result));
    }
    return {};
}

std::expected<FrameSync, RenderError>
VulkanRenderDevice::CreateFrameSync(const Swapchain& swapchain, const FrameSyncDesc& desc) noexcept
{
    if (!swapchain.IsValid()) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "CreateFrameSync called with an invalid Swapchain",
            }
        );
    }
    const auto* swapchainHandle = static_cast<const VulkanSwapchainHandle*>(swapchain.GetNativeHandle());
    const std::uint32_t slotCount = std::clamp(desc.framesInFlight, std::uint32_t{1}, kMaxFramesInFlight);

    auto handle = std::make_unique<VulkanFrameSyncHandle>();
    handle->slots.resize(slotCount);

    // Nothing has been handed out yet, so a failure rolls back everything
    // created so far right here.
    const auto fail = [&](RenderError error) {
        DestroyFrameSyncResources(m_device, m_commandPool, *handle);
        return std::unexpected(std::move(error));
    };

    for (FrameSlot& slot : handle->slots) {
        VkSemaphoreCreateInfo semaphoreInfo{};
        semaphoreInfo.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO;
        if (const VkResult result = vkCreateSemaphore(m_device, &semaphoreInfo, nullptr, &slot.imageAvailable);
            result != VK_SUCCESS) {
            return fail(MakeVkError(RenderErrorCode::InitializationFailed, "vkCreateSemaphore", result));
        }

        VkFenceCreateInfo fenceInfo{};
        fenceInfo.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO;
        fenceInfo.flags =
            VK_FENCE_CREATE_SIGNALED_BIT; // the first frame of every slot must not wait for a frame that never ran
        if (const VkResult result = vkCreateFence(m_device, &fenceInfo, nullptr, &slot.inFlight);
            result != VK_SUCCESS) {
            return fail(MakeVkError(RenderErrorCode::InitializationFailed, "vkCreateFence", result));
        }

        VkCommandBufferAllocateInfo allocInfo{};
        allocInfo.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO;
        allocInfo.commandPool = m_commandPool;
        allocInfo.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
        allocInfo.commandBufferCount = 1;
        if (const VkResult result = vkAllocateCommandBuffers(m_device, &allocInfo, &slot.commandBuffer);
            result != VK_SUCCESS) {
            return fail(MakeVkError(RenderErrorCode::InitializationFailed, "vkAllocateCommandBuffers", result));
        }
    }

    if (auto result = SyncPerImageState(m_device, *handle, *swapchainHandle); !result) {
        return fail(std::move(result.error()));
    }

    return RenderDevice::MakeFrameSync(this, handle.release(), slotCount);
}

void VulkanRenderDevice::ReleaseFrameSync(void* nativeHandle) noexcept
{
    if (nativeHandle == nullptr) {
        return;
    }
    auto* handle = static_cast<VulkanFrameSyncHandle*>(nativeHandle);

    // If the device is already gone (the FrameSync outlived Shutdown(),
    // against the documented order) there is nothing left to destroy the
    // Vulkan objects with; freeing the bookkeeping is all that can be done.
    if (m_device != VK_NULL_HANDLE) {
        WaitIdle();
        DestroyFrameSyncResources(m_device, m_commandPool, *handle);
    }
    delete handle;
}

std::expected<BeginFrameResult, RenderError>
VulkanRenderDevice::BeginFrameSync(void* frameSyncHandle, Swapchain& swapchain) noexcept
{
    if (m_deviceLostSimulated.load(std::memory_order_relaxed)) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::DeviceLost, .detail = "simulated device loss (testing)"}
        );
    }
    auto* fs = static_cast<VulkanFrameSyncHandle*>(frameSyncHandle);
    auto* sc = static_cast<VulkanSwapchainHandle*>(swapchain.GetNativeHandle());

    if (fs->failed) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::Unknown,
                .detail = "FrameSync is unusable after an earlier failure; recreate it",
            }
        );
    }
    if (fs->frameOpen) {
        // Waiting on the slot's fence below would never return: it was
        // reset when that frame began and is only signaled by its submit.
        return std::unexpected(
            RenderError{.code = RenderErrorCode::Unknown, .detail = "BeginFrame() called again before EndFrame()"}
        );
    }

    // Emptied by a failed Swapchain::Recreate(): nothing to acquire from
    // until a later Recreate() succeeds.
    if (sc->swapchain == VK_NULL_HANDLE) {
        return BeginFrameResult{.status = FrameStatus::OutOfDate, .frame = {}};
    }

    // Swapchain::Recreate() waited for the device to go idle, so nothing
    // still uses the old per-image state; a swapchain this FrameSync was
    // never used with gets the same treatment. The image-count check
    // catches a rebuild that happened twice between frames and handed back
    // an equal VkSwapchainKHR value.
    if (sc->swapchain != fs->trackedSwapchain || sc->images.size() != fs->renderFinished.size()) {
        WaitIdle();
        if (auto result = SyncPerImageState(m_device, *fs, *sc); !result) {
            return std::unexpected(std::move(result.error()));
        }
    }

    FrameSlot& slot = fs->slots[fs->currentSlot];

    // The GPU is done with this slot's previous frame — and so with its
    // acquire semaphore and its command buffer — once its fence passed.
    if (auto waited = WaitForFence(m_device, slot.inFlight); !waited) {
        return std::unexpected(std::move(waited.error()));
    }

    // Nothing is modified until the acquire succeeded: OutOfDate/NotReady
    // leave the fence signaled (a reset fence with no submit coming would
    // deadlock the next wait) and the acquire semaphore untouched.
    std::uint32_t imageIndex = 0;
    const VkResult acquireResult = vkAcquireNextImageKHR(
        m_device, sc->swapchain, kFrameAcquireTimeoutNs, slot.imageAvailable, VK_NULL_HANDLE, &imageIndex
    );
    switch (acquireResult) {
        case VK_SUCCESS:
            fs->acquireSuboptimal = false;
            break;
        case VK_SUBOPTIMAL_KHR:
            fs->acquireSuboptimal =
                true; // still a usable image and a signaled semaphore: render it, rebuild afterwards
            break;
        case VK_ERROR_OUT_OF_DATE_KHR:
            return BeginFrameResult{.status = FrameStatus::OutOfDate, .frame = {}};
        case VK_TIMEOUT:
        case VK_NOT_READY:
            return BeginFrameResult{.status = FrameStatus::NotReady, .frame = {}};
        default:
            return std::unexpected(MakeVkError(RenderErrorCode::Unknown, "vkAcquireNextImageKHR", acquireResult));
    }

    // From here on the acquire semaphore is signaled and only this frame's
    // submit can consume it: a failure below cannot be skipped past.
    const auto failFrame = [&](RenderError error) {
        fs->failed = true;
        return std::unexpected(std::move(error));
    };

    // More slots than swapchain images: this image may still be in use by
    // a frame of another slot.
    if (const VkFence previous = fs->imageInFlight[imageIndex];
        previous != VK_NULL_HANDLE && previous != slot.inFlight) {
        if (auto waited = WaitForFence(m_device, previous); !waited) {
            return failFrame(std::move(waited.error()));
        }
    }
    fs->imageInFlight[imageIndex] = slot.inFlight;

    if (const VkResult result = vkResetFences(m_device, 1, &slot.inFlight); result != VK_SUCCESS) {
        return failFrame(MakeVkError(RenderErrorCode::Unknown, "vkResetFences", result));
    }
    // The slot's fence has passed (waited above), so the GPU no longer reads this slot's per-frame
    // descriptor sets: hand all of them back at once.
    ResetDescriptorPools(m_device, slot.descriptorPools);
    if (const VkResult result = vkResetCommandBuffer(slot.commandBuffer, 0); result != VK_SUCCESS) {
        // The fence is already reset with no submit coming, which is why
        // this is fatal rather than skippable.
        return failFrame(MakeVkError(RenderErrorCode::Unknown, "vkResetCommandBuffer", result));
    }

    fs->frameOpen = true;

    BeginFrameResult begin;
    begin.status = FrameStatus::Ready;
    begin.frame.frameIndex = fs->currentSlot;
    begin.frame.imageIndex = imageIndex;
    begin.frame.imageHandle = sc->images[imageIndex];
    begin.frame.extent = Extent2D{.width = sc->extent.width, .height = sc->extent.height};
    begin.frame.commandBuffer = RenderDevice::MakeCommandBuffer(this, slot.commandBuffer);
    return begin;
}

std::expected<SwapchainStatus, RenderError>
VulkanRenderDevice::EndFrameSync(void* frameSyncHandle, Swapchain& swapchain, const Frame& frame) noexcept
{
    if (m_deviceLostSimulated.load(std::memory_order_relaxed)) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::DeviceLost, .detail = "simulated device loss (testing)"}
        );
    }
    auto* fs = static_cast<VulkanFrameSyncHandle*>(frameSyncHandle);

    if (fs->failed) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::Unknown,
                .detail = "FrameSync is unusable after an earlier failure; recreate it",
            }
        );
    }
    if (!fs->frameOpen) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::Unknown, .detail = "EndFrame() called without a matching BeginFrame()"}
        );
    }

    FrameSlot& slot = fs->slots[fs->currentSlot];
    if (frame.frameIndex != fs->currentSlot || frame.imageIndex >= fs->renderFinished.size() ||
        frame.commandBuffer.GetNativeHandle() != slot.commandBuffer) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::Unknown,
                .detail = "EndFrame() called with a Frame that BeginFrame() did not hand out",
            }
        );
    }

    const bool acquireSuboptimal = fs->acquireSuboptimal;
    VkSemaphore renderFinished = fs->renderFinished[frame.imageIndex];

    // Advance first: whatever happens below, the slot's fence state is
    // what it is and the next BeginFrame() must look at the next slot.
    fs->frameOpen = false;
    fs->acquireSuboptimal = false;
    fs->currentSlot = (fs->currentSlot + 1) % static_cast<std::uint32_t>(fs->slots.size());

    // Waits for the acquire semaphore, signals the image's render-finished
    // semaphore and this slot's fence.
    if (auto result = Submit(frame.commandBuffer, slot.imageAvailable, renderFinished, slot.inFlight); !result) {
        fs->failed = true; // the fence was reset for a submit that did not happen
        return std::unexpected(std::move(result.error()));
    }

    auto present = PresentSwapchainImage(swapchain.GetNativeHandle(), frame.imageIndex, renderFinished);
    if (!present) {
        fs->failed = true;
        return std::unexpected(std::move(present.error()));
    }

    if (*present == SwapchainStatus::Ok && acquireSuboptimal) {
        return SwapchainStatus::Suboptimal;
    }
    return *present;
}

void VulkanRenderDevice::SetLogCallback(LogCallback callback) noexcept
{
    const std::scoped_lock lock(m_logCallbackMutex);
    m_logCallback = std::move(callback);
}

/// Called by DebugMessengerCallback (via the `pUserData` set in
/// SetupDebugMessenger) for every message the debug messenger surfaces.
/// Not part of the RenderDevice interface — only DebugMessengerCallback
/// calls this, through the `VulkanRenderDevice*` it gets back from
/// pUserData, which is why this is a plain (non-override) method rather
/// than something declared on RenderDevice itself.
void VulkanRenderDevice::NotifyLogCallback(LogSeverity severity, std::string_view message) noexcept
{
    const std::scoped_lock lock(m_logCallbackMutex);
    if (m_logCallback) {
        m_logCallback(severity, message);
    }
}

void VulkanRenderDevice::WaitIdle() noexcept
{
    if (m_device != VK_NULL_HANDLE) {
        vkDeviceWaitIdle(m_device);
    }
}

void VulkanRenderDevice::Shutdown() noexcept
{
    // Everything below needs a live VkDevice, so make sure no
    // outstanding GPU work is still touching it before tearing
    // anything down — matches WaitIdle()'s own contract.
    WaitIdle();

    DestroyUploadResources();
    DestroyDescriptorPools(m_device, m_descriptorPools);

    if (m_commandPool != VK_NULL_HANDLE) {
        vkDestroyCommandPool(m_device, m_commandPool, nullptr);
        m_commandPool = VK_NULL_HANDLE;
    }

    // Allocator must be torn down before the VkDevice it wraps — it
    // still needs a valid device to free any memory it holds.
    if (m_allocator != VK_NULL_HANDLE) {
        vmaDestroyAllocator(m_allocator);
        m_allocator = VK_NULL_HANDLE;
    }

    if (m_device != VK_NULL_HANDLE) {
        vkDestroyDevice(m_device, nullptr);
        m_device = VK_NULL_HANDLE;
        m_graphicsQueue = VK_NULL_HANDLE;
    }

    if (m_debugMessenger != VK_NULL_HANDLE) {
        vkDestroyDebugUtilsMessengerEXT(m_instance, m_debugMessenger, nullptr);
        m_debugMessenger = VK_NULL_HANDLE;
    }

    if (m_instance != VK_NULL_HANDLE) {
        vkDestroyInstance(m_instance, nullptr);
        m_instance = VK_NULL_HANDLE;
    }
}

// ---------------------------------------------------------------------------
// Graphics pass: buffers writes, pipelines and rendering.md commands (Phase 10)
// ---------------------------------------------------------------------------

namespace {

RenderError UnsupportedDynamicRendering()
{
    return RenderError{
        .code = RenderErrorCode::Unsupported,
        .detail = "the device lacks Vulkan 1.3 dynamic rendering.md, which the graphics pass needs",
    };
}

VkFormat ToVkFormat(VertexFormat format) noexcept
{
    switch (format) {
        case VertexFormat::Float2:
            return VK_FORMAT_R32G32_SFLOAT;
        case VertexFormat::Float3:
            return VK_FORMAT_R32G32B32_SFLOAT;
        case VertexFormat::Float4:
            return VK_FORMAT_R32G32B32A32_SFLOAT;
    }
    return VK_FORMAT_UNDEFINED;
}

VkCullModeFlags ToVkCullMode(CullMode mode) noexcept
{
    switch (mode) {
        case CullMode::Off:
            return VK_CULL_MODE_NONE;
        case CullMode::Back:
            return VK_CULL_MODE_BACK_BIT;
        case CullMode::Front:
            return VK_CULL_MODE_FRONT_BIT;
    }
    return VK_CULL_MODE_NONE;
}

constexpr uint32_t kMaxPushConstantSize = 128; // the minimum maxPushConstantsSize every device must support
constexpr VkShaderStageFlags kPushConstantStages = VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT;

constexpr std::uint32_t kSpirvMagic = 0x07230203;
constexpr std::size_t kSpirvHeaderWords = 5; // magic, version, generator, id bound, schema
constexpr std::uint32_t kSpirvOpEntryPoint = 15;
constexpr std::uint32_t kSpirvExecutionModelVertex = 0;
constexpr std::uint32_t kSpirvExecutionModelFragment = 4;

/// Walks the instruction stream after the header and collects every OpEntryPoint (ExecutionModel,
/// result id, Name, interface ids...). nullopt when the stream is malformed (a zero word count, an
/// instruction running past the end, a name without terminator). Pipeline creation uses it to
/// reject an entry point name the module does not have instead of handing the driver a name it
/// cannot find, which validation layers report but a release build would not survive.
std::optional<std::vector<SpirvEntryPoint>> ReadSpirvEntryPoints(std::span<const std::uint32_t> words)
{
    std::vector<SpirvEntryPoint> entryPoints;
    std::size_t at = kSpirvHeaderWords;
    while (at < words.size()) {
        const std::size_t wordCount = words[at] >> 16;
        const std::uint32_t opcode = words[at] & 0xFFFFU;
        if (wordCount == 0 || wordCount > words.size() - at) {
            return std::nullopt;
        }
        if (opcode == kSpirvOpEntryPoint) {
            if (wordCount < 4) { // opcode word, model, id, at least one word of name
                return std::nullopt;
            }
            std::string name;
            bool terminated = false;
            for (std::size_t w = at + 3; w < at + wordCount && !terminated; ++w) {
                for (unsigned byte = 0; byte < 4; ++byte) { // little-endian packing, NUL-terminated
                    const char c = static_cast<char>((words[w] >> (8 * byte)) & 0xFFU);
                    if (c == '\0') {
                        terminated = true;
                        break;
                    }
                    name.push_back(c);
                }
            }
            if (!terminated) {
                return std::nullopt;
            }
            entryPoints.push_back(SpirvEntryPoint{.name = std::move(name), .executionModel = words[at + 1]});
        }
        at += wordCount;
    }
    return entryPoints;
}

/// Empty when `stage` names an entry point of its module that has the execution model `model`;
/// otherwise a sentence saying what is wrong and which entry points the module does have.
std::string DescribeStageProblem(const ShaderStageDesc& stage, std::uint32_t model, std::string_view stageName)
{
    const auto& entryPoints =
        static_cast<const VulkanShaderModuleHandle*>(stage.module->GetNativeHandle())->entryPoints;
    std::string available;
    for (const SpirvEntryPoint& entry : entryPoints) {
        if (entry.name == stage.entryPoint) {
            if (entry.executionModel == model) {
                return {};
            }
            return "GraphicsPipelineDesc: entry point '" + entry.name + "' is not a " + std::string(stageName) +
                   " entry point";
        }
        available += (available.empty() ? "'" : ", '") + entry.name + "'";
    }
    return "GraphicsPipelineDesc: the " + std::string(stageName) + " shader module has no entry point '" +
           std::string(stage.entryPoint) + "' (it has: " + (available.empty() ? "none" : available) + ")";
}

} // namespace

void VulkanRenderDevice::SimulateDeviceLossForTesting() noexcept
{
    m_deviceLostSimulated.store(true, std::memory_order_relaxed);
}

std::expected<void, RenderError>
VulkanRenderDevice::WriteBufferData(void* bufferHandle, const void* data, std::size_t size, std::size_t offset) noexcept
{
    const auto* handle = static_cast<const VulkanBufferHandle*>(bufferHandle);
    if (!handle->hostAccess) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::Unsupported,
                .detail = "Buffer::Write needs a host-visible buffer (not GpuOnly)",
            }
        );
    }
    // Persistently mapped at creation; only a driver that gave no mapping needs the map/unmap pair.
    void* mapped = handle->mapped;
    const bool mappedHere = mapped == nullptr;
    if (mappedHere) {
        if (const VkResult result = vmaMapMemory(m_allocator, handle->allocation, &mapped); result != VK_SUCCESS) {
            // Out of memory and device loss keep their codes; the call itself names what failed.
            return std::unexpected(MakeVkError(RenderErrorCode::Unknown, "vmaMapMemory", result));
        }
    }
    std::memcpy(static_cast<char*>(mapped) + offset, data, size);
    vmaFlushAllocation(m_allocator, handle->allocation, offset, size); // no-op on coherent memory
    if (mappedHere) {
        vmaUnmapMemory(m_allocator, handle->allocation);
    }
    return {};
}

std::expected<void, RenderError>
VulkanRenderDevice::ReadBufferData(void* bufferHandle, void* data, std::size_t size, std::size_t offset) noexcept
{
    const auto* handle = static_cast<const VulkanBufferHandle*>(bufferHandle);
    if (!handle->hostAccess) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::Unsupported,
                .detail = "Buffer::Read needs a host-visible buffer (not GpuOnly)",
            }
        );
    }
    void* mapped = handle->mapped;
    const bool mappedHere = mapped == nullptr;
    if (mappedHere) {
        if (const VkResult result = vmaMapMemory(m_allocator, handle->allocation, &mapped); result != VK_SUCCESS) {
            return std::unexpected(MakeVkError(RenderErrorCode::Unknown, "vmaMapMemory", result));
        }
    }
    vmaInvalidateAllocation(m_allocator, handle->allocation, offset, size); // no-op on coherent memory
    std::memcpy(data, static_cast<const char*>(mapped) + offset, size);
    if (mappedHere) {
        vmaUnmapMemory(m_allocator, handle->allocation);
    }
    return {};
}

// ---------------------------------------------------------------------------
// Uploads: UploadBuffer() / CopyBuffer() (milestone M3)
//
// One command buffer, one fence and one staging buffer, all created on first use and shared by
// every call; each call is a complete submit-and-wait, so there is never more than one in
// flight and no per-upload lifetime to track. Everything runs on the graphics queue (a dedicated
// transfer queue and asynchronous uploads are for when streaming needs them).
// ---------------------------------------------------------------------------

std::expected<void, RenderError> VulkanRenderDevice::BeginUploadCommands() noexcept
{
    if (m_uploadFence == VK_NULL_HANDLE) {
        VkFenceCreateInfo fenceInfo{};
        fenceInfo.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO; // unsignaled: it is reset before every submit anyway
        if (const VkResult result = vkCreateFence(m_device, &fenceInfo, nullptr, &m_uploadFence);
            result != VK_SUCCESS) {
            return std::unexpected(MakeVkError(RenderErrorCode::InitializationFailed, "vkCreateFence", result));
        }
    }
    if (m_uploadCommandBuffer == VK_NULL_HANDLE) {
        VkCommandBufferAllocateInfo allocInfo{};
        allocInfo.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO;
        allocInfo.commandPool = m_commandPool;
        allocInfo.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
        allocInfo.commandBufferCount = 1;
        if (const VkResult result = vkAllocateCommandBuffers(m_device, &allocInfo, &m_uploadCommandBuffer);
            result != VK_SUCCESS) {
            m_uploadCommandBuffer = VK_NULL_HANDLE;
            return std::unexpected(
                MakeVkError(RenderErrorCode::InitializationFailed, "vkAllocateCommandBuffers", result)
            );
        }
    }
    // Valid in every state, so a call that failed half-way (left recording) does not poison the next one.
    if (const VkResult result = vkResetCommandBuffer(m_uploadCommandBuffer, 0); result != VK_SUCCESS) {
        return std::unexpected(MakeVkError(RenderErrorCode::Unknown, "vkResetCommandBuffer", result));
    }
    VkCommandBufferBeginInfo beginInfo{};
    beginInfo.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
    beginInfo.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    if (const VkResult result = vkBeginCommandBuffer(m_uploadCommandBuffer, &beginInfo); result != VK_SUCCESS) {
        return std::unexpected(MakeVkError(RenderErrorCode::Unknown, "vkBeginCommandBuffer", result));
    }
    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::EndUploadCommandsAndWait() noexcept
{
    if (const VkResult result = vkEndCommandBuffer(m_uploadCommandBuffer); result != VK_SUCCESS) {
        return std::unexpected(MakeVkError(RenderErrorCode::Unknown, "vkEndCommandBuffer", result));
    }
    if (const VkResult result = vkResetFences(m_device, 1, &m_uploadFence); result != VK_SUCCESS) {
        return std::unexpected(MakeVkError(RenderErrorCode::Unknown, "vkResetFences", result));
    }
    VkSubmitInfo submitInfo{};
    submitInfo.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
    submitInfo.commandBufferCount = 1;
    submitInfo.pCommandBuffers = &m_uploadCommandBuffer;
    if (const VkResult result = vkQueueSubmit(m_graphicsQueue, 1, &submitInfo, m_uploadFence); result != VK_SUCCESS) {
        return std::unexpected(MakeVkError(RenderErrorCode::Unknown, "vkQueueSubmit", result));
    }
    return WaitForFence(m_device, m_uploadFence);
}

std::expected<void, RenderError> VulkanRenderDevice::EnsureStagingBuffer(std::size_t wanted) noexcept
{
    if (m_stagingCapacity >= wanted) {
        return {};
    }
    const std::size_t capacity = std::clamp(std::bit_ceil(wanted), kMinStagingBytes, kMaxStagingBytes);

    VkBufferCreateInfo bufferInfo{};
    bufferInfo.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
    bufferInfo.size = capacity;
    bufferInfo.usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT;
    bufferInfo.sharingMode = VK_SHARING_MODE_EXCLUSIVE;

    VmaAllocationCreateInfo allocInfo{};
    allocInfo.usage = VMA_MEMORY_USAGE_AUTO;
    allocInfo.flags = VMA_ALLOCATION_CREATE_HOST_ACCESS_SEQUENTIAL_WRITE_BIT | VMA_ALLOCATION_CREATE_MAPPED_BIT;

    VkBuffer buffer = VK_NULL_HANDLE;
    VmaAllocation allocation = VK_NULL_HANDLE;
    VmaAllocationInfo allocationInfo{};
    if (const VkResult result =
            vmaCreateBuffer(m_allocator, &bufferInfo, &allocInfo, &buffer, &allocation, &allocationInfo);
        result != VK_SUCCESS) {
        return std::unexpected(MakeVkError(RenderErrorCode::OutOfMemory, "vmaCreateBuffer (staging)", result));
    }
    if (allocationInfo.pMappedData == nullptr) {
        vmaDestroyBuffer(m_allocator, buffer, allocation);
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::OutOfMemory,
                .detail = "the staging buffer's memory could not be mapped",
            }
        );
    }

    // Every call waits for its submit, so the GPU is not reading the old staging buffer any more.
    if (m_stagingBuffer != VK_NULL_HANDLE) {
        vmaDestroyBuffer(m_allocator, m_stagingBuffer, m_stagingAllocation);
    }
    m_stagingBuffer = buffer;
    m_stagingAllocation = allocation;
    m_stagingMapped = allocationInfo.pMappedData;
    m_stagingCapacity = capacity;
    return {};
}

void VulkanRenderDevice::DestroyUploadResources() noexcept
{
    if (m_uploadFence != VK_NULL_HANDLE) {
        vkDestroyFence(m_device, m_uploadFence, nullptr);
        m_uploadFence = VK_NULL_HANDLE;
    }
    if (m_stagingBuffer != VK_NULL_HANDLE) {
        vmaDestroyBuffer(m_allocator, m_stagingBuffer, m_stagingAllocation);
        m_stagingBuffer = VK_NULL_HANDLE;
        m_stagingAllocation = VK_NULL_HANDLE;
    }
    m_stagingMapped = nullptr;
    m_stagingCapacity = 0;
    m_uploadCommandBuffer = VK_NULL_HANDLE; // allocated from m_commandPool, which frees it
}

std::expected<void, RenderError>
VulkanRenderDevice::UploadBuffer(const Buffer& dst, const void* data, std::size_t size, std::size_t dstOffset) noexcept
{
    const auto invalid = [](std::string message) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::InitializationFailed, .detail = std::move(message)}
        );
    };
    if (!dst.IsValid() || DeviceOf(dst) != this) {
        return invalid("UploadBuffer: the destination is not a valid Buffer of this device");
    }
    const auto* dstHandle = static_cast<const VulkanBufferHandle*>(dst.GetNativeHandle());
    if (!HasFlag(dstHandle->usage, BufferUsage::TransferDst)) {
        return invalid("UploadBuffer: the destination buffer was not created with BufferUsage::TransferDst");
    }
    if (data == nullptr || dstOffset > dst.GetSize() || size > dst.GetSize() - dstOffset) {
        return invalid("UploadBuffer: data is null or the range is out of bounds");
    }
    if (size == 0) {
        return {};
    }
    if (m_deviceLostSimulated.load(std::memory_order_relaxed)) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::DeviceLost, .detail = "simulated device loss (testing)"}
        );
    }

    const auto* bytes = static_cast<const std::byte*>(data);
    std::size_t done = 0;
    while (done < size) {
        // Grow the staging buffer for what is left, up to its maximum; if growing fails but a
        // smaller staging buffer exists, carry on with that in more chunks.
        const std::size_t wanted = std::min(size - done, kMaxStagingBytes);
        if (auto ensured = EnsureStagingBuffer(wanted); !ensured && m_stagingCapacity == 0) {
            return std::unexpected(ensured.error());
        }
        const std::size_t chunk = std::min(wanted, m_stagingCapacity);

        std::memcpy(m_stagingMapped, bytes + done, chunk);
        vmaFlushAllocation(m_allocator, m_stagingAllocation, 0, chunk); // no-op on coherent memory

        if (auto begun = BeginUploadCommands(); !begun) {
            return begun;
        }
        const VkBufferCopy region{
            .srcOffset = 0,
            .dstOffset = static_cast<VkDeviceSize>(dstOffset + done),
            .size = static_cast<VkDeviceSize>(chunk),
        };
        vkCmdCopyBuffer(m_uploadCommandBuffer, m_stagingBuffer, dstHandle->buffer, 1, &region);
        CmdMakeTransferWritesVisible(
            m_uploadCommandBuffer, m_synchronization2, dstHandle->buffer, region.dstOffset, region.size
        );
        if (auto finished = EndUploadCommandsAndWait(); !finished) {
            return finished;
        }
        done += chunk;
    }
    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::CopyBuffer(
    const Buffer& src, const Buffer& dst, std::size_t size, std::size_t srcOffset, std::size_t dstOffset
) noexcept
{
    const auto invalid = [](std::string message) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::InitializationFailed, .detail = std::move(message)}
        );
    };
    if (!src.IsValid() || !dst.IsValid() || DeviceOf(src) != this || DeviceOf(dst) != this) {
        return invalid("CopyBuffer: source and destination must be valid Buffers of this device");
    }
    const auto* srcHandle = static_cast<const VulkanBufferHandle*>(src.GetNativeHandle());
    const auto* dstHandle = static_cast<const VulkanBufferHandle*>(dst.GetNativeHandle());
    if (!HasFlag(srcHandle->usage, BufferUsage::TransferSrc)) {
        return invalid("CopyBuffer: the source buffer was not created with BufferUsage::TransferSrc");
    }
    if (!HasFlag(dstHandle->usage, BufferUsage::TransferDst)) {
        return invalid("CopyBuffer: the destination buffer was not created with BufferUsage::TransferDst");
    }
    if (srcOffset > src.GetSize() || size > src.GetSize() - srcOffset || dstOffset > dst.GetSize() ||
        size > dst.GetSize() - dstOffset) {
        return invalid("CopyBuffer: a range is out of bounds");
    }
    if (srcHandle->buffer == dstHandle->buffer && srcOffset < dstOffset + size && dstOffset < srcOffset + size) {
        return invalid("CopyBuffer: source and destination ranges overlap inside the same buffer");
    }
    if (size == 0) {
        return {};
    }
    if (m_deviceLostSimulated.load(std::memory_order_relaxed)) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::DeviceLost, .detail = "simulated device loss (testing)"}
        );
    }

    if (auto begun = BeginUploadCommands(); !begun) {
        return begun;
    }
    const VkBufferCopy region{
        .srcOffset = static_cast<VkDeviceSize>(srcOffset),
        .dstOffset = static_cast<VkDeviceSize>(dstOffset),
        .size = static_cast<VkDeviceSize>(size),
    };
    vkCmdCopyBuffer(m_uploadCommandBuffer, srcHandle->buffer, dstHandle->buffer, 1, &region);
    CmdMakeTransferWritesVisible(
        m_uploadCommandBuffer, m_synchronization2, dstHandle->buffer, region.dstOffset, region.size
    );
    return EndUploadCommandsAndWait();
}

// ---------------------------------------------------------------------------
// Images and samplers (milestone M4)
//
// Every image rests in one layout between device calls (Image's class comment): the calls below
// move the levels they touch into a transfer layout and back, inside one submit-and-wait on the
// upload command buffer, so nothing outside this file ever tracks a layout.
// ---------------------------------------------------------------------------

std::expected<Image, RenderError> VulkanRenderDevice::CreateImage(const ImageDesc& desc) noexcept
{
    const auto invalid = [](std::string message) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::InitializationFailed, .detail = std::move(message)}
        );
    };
    if (desc.width == 0 || desc.height == 0) {
        return invalid("CreateImage: width and height must be at least 1");
    }
    if (desc.usage == ImageUsage{}) {
        return invalid("CreateImage: usage must not be empty");
    }
    const std::uint32_t fullChain = FullMipChainLength(desc.width, desc.height);
    const std::uint32_t mipLevels = desc.mipLevels == 0 ? fullChain : desc.mipLevels;
    if (mipLevels > fullChain) {
        return invalid(
            "CreateImage: " + std::to_string(mipLevels) + " mip levels requested, but a " + std::to_string(desc.width) +
            "x" + std::to_string(desc.height) + " image has at most " + std::to_string(fullChain)
        );
    }
    if (m_deviceLostSimulated.load(std::memory_order_relaxed)) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::DeviceLost, .detail = "simulated device loss (testing)"}
        );
    }

    const VkFormat format = ToVkFormat(desc.format);
    const VkImageUsageFlags usage = ToVkImageUsage(desc.usage);

    VkImageFormatProperties formatProperties{};
    if (const VkResult result = vkGetPhysicalDeviceImageFormatProperties(
            m_physicalDevice, format, VK_IMAGE_TYPE_2D, VK_IMAGE_TILING_OPTIMAL, usage, 0, &formatProperties
        );
        result == VK_ERROR_FORMAT_NOT_SUPPORTED) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::Unsupported,
                .detail = "CreateImage: the device does not support this format/usage combination",
            }
        );
        // "result" is scoped to this if/else chain
        // NOLINTNEXTLINE(readability-else-after-return)
    } else if (result != VK_SUCCESS) {
        return std::unexpected(
            MakeVkError(RenderErrorCode::InitializationFailed, "vkGetPhysicalDeviceImageFormatProperties", result)
        );
    }
    if (desc.width > formatProperties.maxExtent.width || desc.height > formatProperties.maxExtent.height ||
        mipLevels > formatProperties.maxMipLevels) {
        return invalid(
            "CreateImage: the device supports at most " + std::to_string(formatProperties.maxExtent.width) + "x" +
            std::to_string(formatProperties.maxExtent.height) + " with " +
            std::to_string(formatProperties.maxMipLevels) + " mip levels for this format"
        );
    }

    VkImageCreateInfo imageInfo{};
    imageInfo.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
    imageInfo.imageType = VK_IMAGE_TYPE_2D;
    imageInfo.format = format;
    imageInfo.extent = {.width = desc.width, .height = desc.height, .depth = 1};
    imageInfo.mipLevels = mipLevels;
    imageInfo.arrayLayers = 1;
    imageInfo.samples = VK_SAMPLE_COUNT_1_BIT;
    imageInfo.tiling = VK_IMAGE_TILING_OPTIMAL;
    imageInfo.usage = usage;
    imageInfo.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    imageInfo.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;

    VmaAllocationCreateInfo allocInfo{};
    allocInfo.usage = VMA_MEMORY_USAGE_AUTO_PREFER_DEVICE;

    VkImage image = VK_NULL_HANDLE;
    VmaAllocation allocation = VK_NULL_HANDLE;
    if (const VkResult result = vmaCreateImage(m_allocator, &imageInfo, &allocInfo, &image, &allocation, nullptr);
        result != VK_SUCCESS) {
        return std::unexpected(MakeVkError(
            result == VK_ERROR_OUT_OF_DEVICE_MEMORY ? RenderErrorCode::OutOfMemory
                                                    : RenderErrorCode::InitializationFailed,
            "vmaCreateImage",
            result
        ));
    }

    // Only a Sampled image gets a view: Vulkan forbids a view on an image whose usage is transfer
    // only (VUID-VkImageViewCreateInfo-image-04441), and nothing else in the renderer needs one yet.
    VkImageView view = VK_NULL_HANDLE;
    if (HasFlag(desc.usage, ImageUsage::Sampled)) {
        VkImageViewCreateInfo viewInfo{};
        viewInfo.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
        viewInfo.image = image;
        viewInfo.viewType = VK_IMAGE_VIEW_TYPE_2D;
        viewInfo.format = format;
        viewInfo.subresourceRange = ColorRange(0, mipLevels);
        if (const VkResult result = vkCreateImageView(m_device, &viewInfo, nullptr, &view); result != VK_SUCCESS) {
            vmaDestroyImage(m_allocator, image, allocation);
            return std::unexpected(MakeVkError(RenderErrorCode::InitializationFailed, "vkCreateImageView", result));
        }
    }

    // Born UNDEFINED; one transition puts every level into the resting layout, so no later call
    // has to know whether the image was ever touched.
    const VkImageLayout resting = RestingLayoutFor(desc.usage);
    auto begun = BeginUploadCommands();
    if (begun) {
        CmdImageBarrier(
            m_uploadCommandBuffer,
            m_synchronization2,
            BeginTransfer(
                image, ColorRange(0, mipLevels), VK_IMAGE_LAYOUT_UNDEFINED, resting, kAllCommandsStage, kMemoryReadWrite
            )
        );
        begun = EndUploadCommandsAndWait();
    }
    if (!begun) {
        vkDestroyImageView(m_device, view, nullptr);
        vmaDestroyImage(m_allocator, image, allocation);
        return std::unexpected(begun.error());
    }

    // cppcheck-suppress unreadVariable
    auto* handle = new (std::nothrow) VulkanImageHandle{
        .image = image,
        .view = view,
        .allocation = allocation,
        .format = format,
        .restingLayout = resting,
    };
    if (handle == nullptr) {
        vkDestroyImageView(m_device, view, nullptr);
        vmaDestroyImage(m_allocator, image, allocation);
        return std::unexpected(
            RenderError{.code = RenderErrorCode::OutOfMemory, .detail = "out of memory for image handle"}
        );
    }
    ImageDesc resolved = desc;
    resolved.mipLevels = mipLevels;
    return MakeImage(this, handle, resolved);
}

void VulkanRenderDevice::ReleaseImage(void* nativeHandle) noexcept
{
    if (nativeHandle == nullptr) {
        return;
    }
    auto* handle = static_cast<VulkanImageHandle*>(nativeHandle);
    vkDestroyImageView(m_device, handle->view, nullptr);
    vmaDestroyImage(m_allocator, handle->image, handle->allocation);
    delete handle;
}

std::expected<Sampler, RenderError> VulkanRenderDevice::CreateSampler(const SamplerDesc& desc) noexcept
{
    const auto invalid = [](std::string message) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::InitializationFailed, .detail = std::move(message)}
        );
    };
    if (std::isnan(desc.maxAnisotropy) || std::isnan(desc.minLod) || std::isnan(desc.maxLod)) {
        return invalid("CreateSampler: maxAnisotropy, minLod and maxLod must not be NaN");
    }
    if (desc.minLod < 0.0F || desc.maxLod < desc.minLod) {
        return invalid("CreateSampler: needs 0 <= minLod <= maxLod");
    }

    const bool anisotropy = desc.maxAnisotropy > 1.0F && m_samplerAnisotropy;
    VkSamplerCreateInfo info{};
    info.sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO;
    info.magFilter = ToVkFilter(desc.magFilter);
    info.minFilter = ToVkFilter(desc.minFilter);
    info.mipmapMode =
        desc.mipmapMode == MipmapMode::Nearest ? VK_SAMPLER_MIPMAP_MODE_NEAREST : VK_SAMPLER_MIPMAP_MODE_LINEAR;
    info.addressModeU = ToVkAddressMode(desc.addressModeU);
    info.addressModeV = ToVkAddressMode(desc.addressModeV);
    info.addressModeW = info.addressModeU; // 2D images only; the value must still be valid
    info.anisotropyEnable = anisotropy ? VK_TRUE : VK_FALSE;
    info.maxAnisotropy = anisotropy ? std::min(desc.maxAnisotropy, m_maxSamplerAnisotropy) : 1.0F;
    info.minLod = desc.minLod;
    info.maxLod = desc.maxLod;
    info.borderColor = VK_BORDER_COLOR_FLOAT_OPAQUE_BLACK;

    VkSampler sampler = VK_NULL_HANDLE;
    if (const VkResult result = vkCreateSampler(m_device, &info, nullptr, &sampler); result != VK_SUCCESS) {
        return std::unexpected(MakeVkError(RenderErrorCode::InitializationFailed, "vkCreateSampler", result));
    }
    // cppcheck-suppress unreadVariable
    auto* handle = new (std::nothrow) VulkanSamplerHandle{sampler};
    if (handle == nullptr) {
        vkDestroySampler(m_device, sampler, nullptr);
        return std::unexpected(
            RenderError{.code = RenderErrorCode::OutOfMemory, .detail = "out of memory for sampler handle"}
        );
    }
    return MakeSampler(this, handle);
}

void VulkanRenderDevice::ReleaseSampler(void* nativeHandle) noexcept
{
    if (nativeHandle == nullptr) {
        return;
    }
    auto* handle = static_cast<VulkanSamplerHandle*>(nativeHandle);
    vkDestroySampler(m_device, handle->sampler, nullptr);
    delete handle;
}

std::expected<void, RenderError>
VulkanRenderDevice::UploadImage(const Image& dst, const void* data, std::size_t size, std::uint32_t mipLevel) noexcept
{
    const auto invalid = [](std::string message) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::InitializationFailed, .detail = std::move(message)}
        );
    };
    if (!dst.IsValid() || DeviceOf(dst) != this) {
        return invalid("UploadImage: the destination is not a valid Image of this device");
    }
    if (!HasFlag(dst.GetUsage(), ImageUsage::TransferDst)) {
        return invalid("UploadImage: the image was not created with ImageUsage::TransferDst");
    }
    if (mipLevel >= dst.GetMipLevels()) {
        return invalid(
            "UploadImage: mip level " + std::to_string(mipLevel) + " is out of range (the image has " +
            std::to_string(dst.GetMipLevels()) + ")"
        );
    }
    const std::size_t expected = dst.GetMipSizeBytes(mipLevel);
    if (data == nullptr || size != expected) {
        return invalid(
            "UploadImage: data is null or its size (" + std::to_string(size) + " bytes) is not the mip level's size (" +
            std::to_string(expected) + " bytes)"
        );
    }
    if (m_deviceLostSimulated.load(std::memory_order_relaxed)) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::DeviceLost, .detail = "simulated device loss (testing)"}
        );
    }

    const auto* handle = static_cast<const VulkanImageHandle*>(dst.GetNativeHandle());
    const std::uint32_t width = dst.GetMipWidth(mipLevel);
    const std::uint32_t height = dst.GetMipHeight(mipLevel);
    const std::size_t rowBytes = static_cast<std::size_t>(width) * BytesPerPixel(dst.GetFormat());
    if (rowBytes > kMaxStagingBytes) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::Unsupported,
                .detail = "UploadImage: one row of pixels is larger than the staging buffer",
            }
        );
    }
    const VkImageSubresourceRange range = ColorRange(mipLevel, 1);

    // The level is copied in bands of whole rows that fit the staging buffer; the first band's
    // submit moves it into TRANSFER_DST (its old contents are overwritten completely, hence
    // UNDEFINED), the last one's moves it back to the resting layout.
    const auto* bytes = static_cast<const std::byte*>(data);
    std::uint32_t row = 0;
    while (row < height) {
        const std::size_t wantedRows = std::min<std::size_t>(height - row, kMaxStagingBytes / rowBytes);
        if (auto ensured = EnsureStagingBuffer(wantedRows * rowBytes); !ensured && m_stagingCapacity == 0) {
            return std::unexpected(ensured.error());
        }
        const std::size_t bandRows = std::min(wantedRows, m_stagingCapacity / rowBytes);
        if (bandRows == 0) {
            return std::unexpected(
                RenderError{
                    .code = RenderErrorCode::OutOfMemory,
                    .detail = "UploadImage: the staging buffer cannot hold one row",
                }
            );
        }
        const std::size_t bandBytes = bandRows * rowBytes;
        std::memcpy(m_stagingMapped, bytes + (static_cast<std::size_t>(row) * rowBytes), bandBytes);
        vmaFlushAllocation(m_allocator, m_stagingAllocation, 0, bandBytes); // no-op on coherent memory

        const bool first = row == 0;
        const bool last = row + bandRows == height;
        if (auto begun = BeginUploadCommands(); !begun) {
            return begun;
        }
        if (first) {
            CmdImageBarrier(
                m_uploadCommandBuffer,
                m_synchronization2,
                BeginTransfer(
                    handle->image,
                    range,
                    VK_IMAGE_LAYOUT_UNDEFINED,
                    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_TRANSFER_WRITE_BIT
                )
            );
        }
        VkBufferImageCopy region{};
        region.bufferOffset = 0;
        region.bufferRowLength = 0; // tightly packed
        region.bufferImageHeight = 0;
        region.imageSubresource = {
            .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT,
            .mipLevel = mipLevel,
            .baseArrayLayer = 0,
            .layerCount = 1,
        };
        region.imageOffset = {.x = 0, .y = static_cast<std::int32_t>(row), .z = 0};
        region.imageExtent = {.width = width, .height = static_cast<std::uint32_t>(bandRows), .depth = 1};
        vkCmdCopyBufferToImage(
            m_uploadCommandBuffer, m_stagingBuffer, handle->image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &region
        );
        if (last) {
            CmdImageBarrier(
                m_uploadCommandBuffer,
                m_synchronization2,
                EndTransfer(
                    handle->image,
                    range,
                    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    handle->restingLayout,
                    VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                    VK_ACCESS_2_TRANSFER_WRITE_BIT
                )
            );
        }
        if (auto finished = EndUploadCommandsAndWait(); !finished) {
            return finished;
        }
        row += static_cast<std::uint32_t>(bandRows);
    }
    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::GenerateMips(const Image& image) noexcept
{
    const auto invalid = [](std::string message) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::InitializationFailed, .detail = std::move(message)}
        );
    };
    if (!image.IsValid() || DeviceOf(image) != this) {
        return invalid("GenerateMips: not a valid Image of this device");
    }
    if (!HasFlag(image.GetUsage(), ImageUsage::TransferSrc) || !HasFlag(image.GetUsage(), ImageUsage::TransferDst)) {
        return invalid("GenerateMips: the image needs both ImageUsage::TransferSrc and ImageUsage::TransferDst");
    }
    const std::uint32_t levels = image.GetMipLevels();
    if (levels <= 1) {
        return {}; // nothing to generate
    }
    const auto* handle = static_cast<const VulkanImageHandle*>(image.GetNativeHandle());
    VkFormatProperties formatProperties{};
    vkGetPhysicalDeviceFormatProperties(m_physicalDevice, handle->format, &formatProperties);
    constexpr VkFormatFeatureFlags kNeeded = VK_FORMAT_FEATURE_BLIT_SRC_BIT | VK_FORMAT_FEATURE_BLIT_DST_BIT |
                                             VK_FORMAT_FEATURE_SAMPLED_IMAGE_FILTER_LINEAR_BIT;
    if ((formatProperties.optimalTilingFeatures & kNeeded) != kNeeded) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::Unsupported,
                .detail = "GenerateMips: the device cannot blit this format with linear filtering",
            }
        );
    }
    if (m_deviceLostSimulated.load(std::memory_order_relaxed)) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::DeviceLost, .detail = "simulated device loss (testing)"}
        );
    }

    if (auto begun = BeginUploadCommands(); !begun) {
        return begun;
    }
    const VkCommandBuffer commandBuffer = m_uploadCommandBuffer;
    const VkImage vkImage = handle->image;
    // Level 0 (uploaded) becomes the first blit source; the levels to fill start as scratch.
    CmdImageBarrier(
        commandBuffer,
        m_synchronization2,
        BeginTransfer(
            vkImage,
            ColorRange(0, 1),
            handle->restingLayout,
            VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
            VK_PIPELINE_STAGE_2_TRANSFER_BIT,
            VK_ACCESS_2_TRANSFER_READ_BIT
        )
    );
    CmdImageBarrier(
        commandBuffer,
        m_synchronization2,
        BeginTransfer(
            vkImage,
            ColorRange(1, levels - 1),
            VK_IMAGE_LAYOUT_UNDEFINED,
            VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
            VK_PIPELINE_STAGE_2_TRANSFER_BIT,
            VK_ACCESS_2_TRANSFER_WRITE_BIT
        )
    );
    for (std::uint32_t level = 1; level < levels; ++level) {
        VkImageBlit blit{};
        blit.srcSubresource = {
            .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT,
            .mipLevel = level - 1,
            .baseArrayLayer = 0,
            .layerCount = 1,
        };
        blit.srcOffsets[1] = {
            .x = static_cast<std::int32_t>(image.GetMipWidth(level - 1)),
            .y = static_cast<std::int32_t>(image.GetMipHeight(level - 1)),
            .z = 1,
        };
        blit.dstSubresource = {
            .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT,
            .mipLevel = level,
            .baseArrayLayer = 0,
            .layerCount = 1,
        };
        blit.dstOffsets[1] = {
            .x = static_cast<std::int32_t>(image.GetMipWidth(level)),
            .y = static_cast<std::int32_t>(image.GetMipHeight(level)),
            .z = 1,
        };
        vkCmdBlitImage(
            commandBuffer,
            vkImage,
            VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
            vkImage,
            VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
            1,
            &blit,
            VK_FILTER_LINEAR
        );
        // This level is done writing and is the source of the next blit.
        CmdImageBarrier(
            commandBuffer,
            m_synchronization2,
            {
                .image = vkImage,
                .range = ColorRange(level, 1),
                .oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                .newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                .srcStage = VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                .srcAccess = VK_ACCESS_2_TRANSFER_WRITE_BIT,
                .dstStage = VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                .dstAccess = VK_ACCESS_2_TRANSFER_READ_BIT,
            }
        );
    }
    CmdImageBarrier(
        commandBuffer,
        m_synchronization2,
        EndTransfer(
            vkImage,
            ColorRange(0, levels),
            VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
            handle->restingLayout,
            VK_PIPELINE_STAGE_2_TRANSFER_BIT,
            VK_ACCESS_2_TRANSFER_READ_BIT
        )
    );
    return EndUploadCommandsAndWait();
}

std::expected<void, RenderError> VulkanRenderDevice::CopyImageToBuffer(
    const Image& src, const Buffer& dst, std::uint32_t mipLevel, std::size_t dstOffset
) noexcept
{
    const auto invalid = [](std::string message) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::InitializationFailed, .detail = std::move(message)}
        );
    };
    if (!src.IsValid() || DeviceOf(src) != this) {
        return invalid("CopyImageToBuffer: the source is not a valid Image of this device");
    }
    if (!dst.IsValid() || DeviceOf(dst) != this) {
        return invalid("CopyImageToBuffer: the destination is not a valid Buffer of this device");
    }
    const auto* dstHandle = static_cast<const VulkanBufferHandle*>(dst.GetNativeHandle());
    if (!HasFlag(src.GetUsage(), ImageUsage::TransferSrc)) {
        return invalid("CopyImageToBuffer: the image was not created with ImageUsage::TransferSrc");
    }
    if (!HasFlag(dstHandle->usage, BufferUsage::TransferDst)) {
        return invalid("CopyImageToBuffer: the buffer was not created with BufferUsage::TransferDst");
    }
    if (mipLevel >= src.GetMipLevels()) {
        return invalid(
            "CopyImageToBuffer: mip level " + std::to_string(mipLevel) + " is out of range (the image has " +
            std::to_string(src.GetMipLevels()) + ")"
        );
    }
    const std::size_t bytes = src.GetMipSizeBytes(mipLevel);
    if (dstOffset % 4 != 0 || dstOffset % BytesPerPixel(src.GetFormat()) != 0) {
        return invalid("CopyImageToBuffer: dstOffset must be a multiple of 4 and of the format's bytes per pixel");
    }
    if (dstOffset > dst.GetSize() || bytes > dst.GetSize() - dstOffset) {
        return invalid(
            "CopyImageToBuffer: the mip level (" + std::to_string(bytes) +
            " bytes) does not fit into the buffer at that offset"
        );
    }
    if (m_deviceLostSimulated.load(std::memory_order_relaxed)) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::DeviceLost, .detail = "simulated device loss (testing)"}
        );
    }

    const auto* srcHandle = static_cast<const VulkanImageHandle*>(src.GetNativeHandle());
    const VkImageSubresourceRange range = ColorRange(mipLevel, 1);
    if (auto begun = BeginUploadCommands(); !begun) {
        return begun;
    }
    CmdImageBarrier(
        m_uploadCommandBuffer,
        m_synchronization2,
        BeginTransfer(
            srcHandle->image,
            range,
            srcHandle->restingLayout,
            VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
            VK_PIPELINE_STAGE_2_TRANSFER_BIT,
            VK_ACCESS_2_TRANSFER_READ_BIT
        )
    );
    VkBufferImageCopy region{};
    region.bufferOffset = dstOffset;
    region.bufferRowLength = 0; // tightly packed
    region.bufferImageHeight = 0;
    region.imageSubresource = {
        .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT,
        .mipLevel = mipLevel,
        .baseArrayLayer = 0,
        .layerCount = 1,
    };
    region.imageExtent = {.width = src.GetMipWidth(mipLevel), .height = src.GetMipHeight(mipLevel), .depth = 1};
    vkCmdCopyImageToBuffer(
        m_uploadCommandBuffer, srcHandle->image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, dstHandle->buffer, 1, &region
    );
    CmdImageBarrier(
        m_uploadCommandBuffer,
        m_synchronization2,
        EndTransfer(
            srcHandle->image,
            range,
            VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
            srcHandle->restingLayout,
            VK_PIPELINE_STAGE_2_TRANSFER_BIT,
            VK_ACCESS_2_TRANSFER_READ_BIT
        )
    );
    CmdMakeTransferWritesVisible(m_uploadCommandBuffer, m_synchronization2, dstHandle->buffer, dstOffset, bytes);
    return EndUploadCommandsAndWait();
}

std::expected<ShaderModule, RenderError>
VulkanRenderDevice::CreateShaderModule(std::span<const std::uint32_t> spirv) noexcept
{
    if (spirv.size() < kSpirvHeaderWords || spirv[0] != kSpirvMagic) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "CreateShaderModule: the data is not a SPIR-V binary (no valid header)",
            }
        );
    }
    auto entryPoints = ReadSpirvEntryPoints(spirv);
    if (!entryPoints) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "CreateShaderModule: malformed SPIR-V instruction stream",
            }
        );
    }
    VkShaderModuleCreateInfo info{};
    info.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
    info.codeSize = spirv.size_bytes();
    info.pCode = spirv.data();
    VkShaderModule module = VK_NULL_HANDLE;
    if (const VkResult result = vkCreateShaderModule(m_device, &info, nullptr, &module); result != VK_SUCCESS) {
        return std::unexpected(MakeVkError(RenderErrorCode::InitializationFailed, "vkCreateShaderModule", result));
    }
    // cppcheck-suppress unreadVariable
    auto* handle =
        new (std::nothrow) VulkanShaderModuleHandle{.module = module, .entryPoints = std::move(*entryPoints)};
    if (handle == nullptr) {
        vkDestroyShaderModule(m_device, module, nullptr);
        return std::unexpected(
            RenderError{.code = RenderErrorCode::OutOfMemory, .detail = "out of memory for shader module handle"}
        );
    }
    return MakeShaderModule(this, handle);
}

void VulkanRenderDevice::ReleaseShaderModule(void* nativeHandle) noexcept
{
    if (nativeHandle == nullptr) {
        return;
    }
    auto* handle = static_cast<VulkanShaderModuleHandle*>(nativeHandle);
    vkDestroyShaderModule(m_device, handle->module, nullptr);
    delete handle;
}

std::expected<GraphicsPipeline, RenderError>
// TODO: split this function
// NOLINTNEXTLINE(readability-function-cognitive-complexity)
VulkanRenderDevice::CreateGraphicsPipeline(const Swapchain& swapchain, const GraphicsPipelineDesc& desc) noexcept
{
    if (!m_dynamicRendering) {
        return std::unexpected(UnsupportedDynamicRendering());
    }
    const auto invalid = [](std::string message) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::InitializationFailed, .detail = std::move(message)}
        );
    };
    const auto validStage = [this](const ShaderStageDesc& stage) {
        return stage.module != nullptr && stage.module->IsValid() && DeviceOf(*stage.module) == this &&
               !stage.entryPoint.empty();
    };
    if (!validStage(desc.vertex) || !validStage(desc.fragment)) {
        return invalid(
            "GraphicsPipelineDesc needs a vertex and a fragment stage: a valid ShaderModule created by this device "
            "and a non-empty entry point name each"
        );
    }
    if (desc.pushConstantSize > kMaxPushConstantSize || desc.pushConstantSize % 4 != 0) {
        return invalid("GraphicsPipelineDesc::pushConstantSize must be a multiple of 4 and at most 128");
    }
    if (!desc.vertexAttributes.empty() && desc.vertexStride == 0) {
        return invalid("GraphicsPipelineDesc has vertex attributes but a zero vertexStride");
    }
    const auto* target = static_cast<const VulkanSwapchainHandle*>(swapchain.GetNativeHandle());
    if (target == nullptr || target->swapchain == VK_NULL_HANDLE) {
        return invalid("CreateGraphicsPipeline needs a valid (non-empty) swapchain");
    }
    if (desc.depthTest && target->depthFormat == VK_FORMAT_UNDEFINED) {
        return invalid("depthTest needs a swapchain created with SwapchainDesc::depthBuffer");
    }

    if (std::string problem = DescribeStageProblem(desc.vertex, kSpirvExecutionModelVertex, "vertex");
        !problem.empty()) {
        return invalid(std::move(problem));
    }
    if (std::string problem = DescribeStageProblem(desc.fragment, kSpirvExecutionModelFragment, "fragment");
        !problem.empty()) {
        return invalid(std::move(problem));
    }

    // The modules stay owned by the caller (vkCreateGraphicsPipelines copies what it needs), and
    // pName must be NUL-terminated, which a string_view is not.
    const VkShaderModule vertexModule =
        static_cast<const VulkanShaderModuleHandle*>(desc.vertex.module->GetNativeHandle())->module;
    const VkShaderModule fragmentModule =
        static_cast<const VulkanShaderModuleHandle*>(desc.fragment.module->GetNativeHandle())->module;
    const std::string vertexEntry(desc.vertex.entryPoint);
    const std::string fragmentEntry(desc.fragment.entryPoint);

    // every element gets its stage right below
    // NOLINTNEXTLINE(bugprone-invalid-enum-default-initialization)
    VkPipelineShaderStageCreateInfo stages[2]{};
    stages[0].sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
    stages[0].stage = VK_SHADER_STAGE_VERTEX_BIT;
    stages[0].module = vertexModule;
    stages[0].pName = vertexEntry.c_str();
    stages[1].sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
    stages[1].stage = VK_SHADER_STAGE_FRAGMENT_BIT;
    stages[1].module = fragmentModule;
    stages[1].pName = fragmentEntry.c_str();

    VkVertexInputBindingDescription binding{};
    binding.binding = 0;
    binding.stride = desc.vertexStride;
    binding.inputRate = VK_VERTEX_INPUT_RATE_VERTEX;
    std::vector<VkVertexInputAttributeDescription> attributes;
    attributes.reserve(desc.vertexAttributes.size());
    for (const VertexAttribute& attribute : desc.vertexAttributes) {
        VkVertexInputAttributeDescription out{};
        out.location = attribute.location;
        out.binding = 0;
        out.format = ToVkFormat(attribute.format);
        out.offset = attribute.offset;
        attributes.push_back(out);
    }
    VkPipelineVertexInputStateCreateInfo vertexInput{};
    vertexInput.sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO;
    vertexInput.vertexBindingDescriptionCount = desc.vertexStride != 0 ? 1U : 0U;
    vertexInput.pVertexBindingDescriptions = &binding;
    vertexInput.vertexAttributeDescriptionCount = static_cast<uint32_t>(attributes.size());
    vertexInput.pVertexAttributeDescriptions = attributes.data();

    VkPipelineInputAssemblyStateCreateInfo inputAssembly{};
    inputAssembly.sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO;
    inputAssembly.topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST;

    VkPipelineViewportStateCreateInfo viewport{};
    viewport.sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO;
    viewport.viewportCount = 1;
    viewport.scissorCount = 1;

    // Front faces are counter-clockwise in a Y-up clip space; BeginRendering() flips Y with a
    // negative-height viewport, which keeps that convention (the same one the math crate uses).
    VkPipelineRasterizationStateCreateInfo rasterization{};
    rasterization.sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO;
    rasterization.polygonMode = VK_POLYGON_MODE_FILL;
    rasterization.cullMode = ToVkCullMode(desc.cullMode);
    rasterization.frontFace = VK_FRONT_FACE_COUNTER_CLOCKWISE;
    rasterization.lineWidth = 1.0F;

    VkPipelineMultisampleStateCreateInfo multisample{};
    multisample.sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO;
    multisample.rasterizationSamples = VK_SAMPLE_COUNT_1_BIT;

    VkPipelineDepthStencilStateCreateInfo depthStencil{};
    depthStencil.sType = VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO;
    depthStencil.depthTestEnable = desc.depthTest ? VK_TRUE : VK_FALSE;
    depthStencil.depthWriteEnable = (desc.depthTest && desc.depthWrite) ? VK_TRUE : VK_FALSE;
    depthStencil.depthCompareOp = VK_COMPARE_OP_LESS;

    VkPipelineColorBlendAttachmentState blendAttachment{};
    blendAttachment.colorWriteMask =
        VK_COLOR_COMPONENT_R_BIT | VK_COLOR_COMPONENT_G_BIT | VK_COLOR_COMPONENT_B_BIT | VK_COLOR_COMPONENT_A_BIT;
    VkPipelineColorBlendStateCreateInfo colorBlend{};
    colorBlend.sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO;
    colorBlend.attachmentCount = 1;
    colorBlend.pAttachments = &blendAttachment;

    const VkDynamicState dynamicStates[] = {VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR};
    VkPipelineDynamicStateCreateInfo dynamic{};
    dynamic.sType = VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO;
    dynamic.dynamicStateCount = 2;
    dynamic.pDynamicStates = dynamicStates;

    // Descriptor sets: element N of parameterLayouts is set N. The pipeline copies the descriptions
    // so BindParameterBlock() can check blocks against them later.
    if (desc.parameterLayouts.size() > m_maxBoundDescriptorSets) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::Unsupported,
                .detail = "CreateGraphicsPipeline: " + std::to_string(desc.parameterLayouts.size()) +
                          " descriptor sets requested, the device binds at most " +
                          std::to_string(m_maxBoundDescriptorSets),
            }
        );
    }
    std::vector<VkDescriptorSetLayout> setLayouts;
    std::vector<ParameterLayoutDesc> setDescs;
    setLayouts.reserve(desc.parameterLayouts.size());
    setDescs.reserve(desc.parameterLayouts.size());
    for (const ParameterLayout* parameterLayout : desc.parameterLayouts) {
        if (parameterLayout == nullptr || !parameterLayout->IsValid() || DeviceOf(*parameterLayout) != this) {
            return std::unexpected(
                RenderError{
                    .code = RenderErrorCode::InitializationFailed,
                    .detail = "CreateGraphicsPipeline: parameterLayouts must be valid ParameterLayouts of this device",
                }
            );
        }
        setLayouts.push_back(
            static_cast<const VulkanParameterLayoutHandle*>(parameterLayout->GetNativeHandle())->layout
        );
        setDescs.push_back(parameterLayout->GetDesc());
    }

    VkPushConstantRange pushRange{};
    pushRange.stageFlags = kPushConstantStages;
    pushRange.offset = 0;
    pushRange.size = desc.pushConstantSize;
    VkPipelineLayoutCreateInfo layoutInfo{};
    layoutInfo.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO;
    layoutInfo.setLayoutCount = static_cast<std::uint32_t>(setLayouts.size());
    layoutInfo.pSetLayouts = setLayouts.data();
    layoutInfo.pushConstantRangeCount = desc.pushConstantSize != 0 ? 1U : 0U;
    layoutInfo.pPushConstantRanges = &pushRange;
    VkPipelineLayout layout = VK_NULL_HANDLE;
    if (const VkResult result = vkCreatePipelineLayout(m_device, &layoutInfo, nullptr, &layout); result != VK_SUCCESS) {
        return std::unexpected(MakeVkError(RenderErrorCode::InitializationFailed, "vkCreatePipelineLayout", result));
    }

    // Dynamic rendering.md: the attachment formats are part of the pipeline instead of a render pass.
    // The depth format is declared whenever the swapchain has a depth buffer (BeginRendering()
    // always attaches it), even for a pipeline that does not test depth.
    VkPipelineRenderingCreateInfo rendering{};
    rendering.sType = VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO;
    rendering.colorAttachmentCount = 1;
    rendering.pColorAttachmentFormats = &target->format;
    rendering.depthAttachmentFormat = target->depthFormat;
    rendering.stencilAttachmentFormat = HasStencil(target->depthFormat) ? target->depthFormat : VK_FORMAT_UNDEFINED;

    VkGraphicsPipelineCreateInfo pipelineInfo{};
    pipelineInfo.sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO;
    pipelineInfo.pNext = &rendering;
    pipelineInfo.stageCount = 2;
    pipelineInfo.pStages = stages;
    pipelineInfo.pVertexInputState = &vertexInput;
    pipelineInfo.pInputAssemblyState = &inputAssembly;
    pipelineInfo.pViewportState = &viewport;
    pipelineInfo.pRasterizationState = &rasterization;
    pipelineInfo.pMultisampleState = &multisample;
    pipelineInfo.pDepthStencilState = &depthStencil;
    pipelineInfo.pColorBlendState = &colorBlend;
    pipelineInfo.pDynamicState = &dynamic;
    pipelineInfo.layout = layout;
    pipelineInfo.renderPass = VK_NULL_HANDLE;

    VkPipeline pipeline = VK_NULL_HANDLE;
    const VkResult pipelineResult =
        vkCreateGraphicsPipelines(m_device, VK_NULL_HANDLE, 1, &pipelineInfo, nullptr, &pipeline);
    if (pipelineResult != VK_SUCCESS) {
        vkDestroyPipelineLayout(m_device, layout, nullptr);
        return std::unexpected(
            MakeVkError(RenderErrorCode::InitializationFailed, "vkCreateGraphicsPipelines", pipelineResult)
        );
    }

    // cppcheck-suppress unreadVariable
    auto* handle = new (std::nothrow) VulkanPipelineHandle{
        .pipeline = pipeline,
        .layout = layout,
        .pushConstantSize = desc.pushConstantSize,
        .sets = std::move(setDescs),
    };
    if (handle == nullptr) {
        vkDestroyPipeline(m_device, pipeline, nullptr);
        vkDestroyPipelineLayout(m_device, layout, nullptr);
        return std::unexpected(
            RenderError{.code = RenderErrorCode::InitializationFailed, .detail = "out of memory for pipeline handle"}
        );
    }
    return MakeGraphicsPipeline(this, handle, desc.pushConstantSize);
}

void VulkanRenderDevice::ReleaseGraphicsPipeline(void* nativeHandle) noexcept
{
    if (nativeHandle == nullptr) {
        return;
    }
    auto* handle = static_cast<VulkanPipelineHandle*>(nativeHandle);
    vkDestroyPipeline(m_device, handle->pipeline, nullptr);
    vkDestroyPipelineLayout(m_device, handle->layout, nullptr);
    delete handle;
}

std::expected<void, RenderError> VulkanRenderDevice::RecordBeginRendering(
    void* commandBufferHandle, void* swapchainHandle, std::uint32_t imageIndex, const RenderingDesc& desc
) noexcept
{
    if (!m_dynamicRendering) {
        return std::unexpected(UnsupportedDynamicRendering());
    }
    const auto* target = static_cast<const VulkanSwapchainHandle*>(swapchainHandle);
    if (target == nullptr || target->swapchain == VK_NULL_HANDLE || imageIndex >= target->images.size()) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "BeginRendering: invalid swapchain or image index",
            }
        );
    }
    auto* const commandBuffer = static_cast<VkCommandBuffer>(commandBufferHandle);

    // Color: the image arrives from vkAcquireNextImageKHR (contents irrelevant, it is cleared);
    // Submit() waits for the acquire semaphore at the color attachment output stage, which is
    // the source stage here so the transition happens after the image is really available.
    CmdImageBarrier(
        commandBuffer,
        m_synchronization2,
        {
            .image = target->images[imageIndex],
            .range =
                {
                    .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT,
                    .baseMipLevel = 0,
                    .levelCount = 1,
                    .baseArrayLayer = 0,
                    .layerCount = 1,
                },
            .oldLayout = VK_IMAGE_LAYOUT_UNDEFINED,
            .newLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
            .srcStage = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
            .srcAccess = 0,
            .dstStage = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
            .dstAccess = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
        }
    );

    const bool hasDepth = target->depthFormat != VK_FORMAT_UNDEFINED;
    if (hasDepth) {
        // One depth image serves every frame in flight. This barrier's source scope covers all
        // earlier-submitted depth work in queue order, so frame N+1 never overlaps frame N's
        // depth accesses.
        constexpr VkPipelineStageFlags2 depthStages =
            VK_PIPELINE_STAGE_2_EARLY_FRAGMENT_TESTS_BIT | VK_PIPELINE_STAGE_2_LATE_FRAGMENT_TESTS_BIT;
        CmdImageBarrier(
            commandBuffer,
            m_synchronization2,
            {
                .image = target->depthImage,
                .range =
                    {
                        .aspectMask = DepthAspectOf(target->depthFormat),
                        .baseMipLevel = 0,
                        .levelCount = 1,
                        .baseArrayLayer = 0,
                        .layerCount = 1,
                    },
                .oldLayout = VK_IMAGE_LAYOUT_UNDEFINED, // contents are cleared below
                .newLayout = VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                .srcStage = depthStages,
                .srcAccess = VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT,
                .dstStage = depthStages,
                .dstAccess =
                    VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_READ_BIT | VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT,
            }
        );
    }

    VkRenderingAttachmentInfo colorAttachment{};
    colorAttachment.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO;
    colorAttachment.imageView = target->imageViews[imageIndex];
    colorAttachment.imageLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
    colorAttachment.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR;
    colorAttachment.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
    colorAttachment.clearValue.color = {{desc.color.r, desc.color.g, desc.color.b, desc.color.a}};

    VkRenderingAttachmentInfo depthAttachment{};
    depthAttachment.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO;
    depthAttachment.imageView = target->depthView;
    depthAttachment.imageLayout = VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL;
    depthAttachment.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR;
    depthAttachment.storeOp = VK_ATTACHMENT_STORE_OP_DONT_CARE;
    depthAttachment.clearValue.depthStencil = {.depth = desc.clearDepth, .stencil = 0};

    VkRenderingAttachmentInfo stencilAttachment = depthAttachment;
    stencilAttachment.loadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE;

    VkRenderingInfo renderingInfo{};
    renderingInfo.sType = VK_STRUCTURE_TYPE_RENDERING_INFO;
    renderingInfo.renderArea = {.offset = {.x = 0, .y = 0}, .extent = target->extent};
    renderingInfo.layerCount = 1;
    renderingInfo.colorAttachmentCount = 1;
    renderingInfo.pColorAttachments = &colorAttachment;
    renderingInfo.pDepthAttachment = hasDepth ? &depthAttachment : nullptr;
    renderingInfo.pStencilAttachment = (hasDepth && HasStencil(target->depthFormat)) ? &stencilAttachment : nullptr;
    vkCmdBeginRendering(commandBuffer, &renderingInfo);

    // Negative height flips Y (core since Vulkan 1.1): clip space stays Y-up like the math crate's.
    VkViewport viewport{};
    viewport.x = 0.0F;
    viewport.y = static_cast<float>(target->extent.height);
    viewport.width = static_cast<float>(target->extent.width);
    viewport.height = -static_cast<float>(target->extent.height);
    viewport.minDepth = 0.0F;
    viewport.maxDepth = 1.0F;
    vkCmdSetViewport(commandBuffer, 0, 1, &viewport);
    const VkRect2D scissor{.offset = {.x = 0, .y = 0}, .extent = target->extent};
    vkCmdSetScissor(commandBuffer, 0, 1, &scissor);
    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::RecordEndRendering(
    void* commandBufferHandle, void* swapchainHandle, std::uint32_t imageIndex
) noexcept
{
    if (!m_dynamicRendering) {
        return std::unexpected(UnsupportedDynamicRendering());
    }
    const auto* target = static_cast<const VulkanSwapchainHandle*>(swapchainHandle);
    if (target == nullptr || imageIndex >= target->images.size()) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "EndRendering: invalid swapchain or image index",
            }
        );
    }
    auto* const commandBuffer = static_cast<VkCommandBuffer>(commandBufferHandle);
    vkCmdEndRendering(commandBuffer);

    CmdImageBarrier(
        commandBuffer,
        m_synchronization2,
        {
            .image = target->images[imageIndex],
            .range =
                {
                    .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT,
                    .baseMipLevel = 0,
                    .levelCount = 1,
                    .baseArrayLayer = 0,
                    .layerCount = 1,
                },
            .oldLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
            .newLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
            .srcStage = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
            .srcAccess = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
            .dstStage = VK_PIPELINE_STAGE_2_BOTTOM_OF_PIPE_BIT,
            .dstAccess = 0,
        }
    );
    return {};
}

std::expected<void, RenderError>
VulkanRenderDevice::RecordBindPipeline(void* commandBufferHandle, void* pipelineHandle) noexcept
{
    const auto* pipeline = static_cast<const VulkanPipelineHandle*>(pipelineHandle);
    vkCmdBindPipeline(
        static_cast<VkCommandBuffer>(commandBufferHandle), VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline->pipeline
    );
    return {};
}

std::expected<void, RenderError>
VulkanRenderDevice::RecordBindVertexBuffer(void* commandBufferHandle, void* bufferHandle, std::size_t offset) noexcept
{
    const auto* buffer = static_cast<const VulkanBufferHandle*>(bufferHandle);
    const VkDeviceSize vkOffset = offset;
    vkCmdBindVertexBuffers(static_cast<VkCommandBuffer>(commandBufferHandle), 0, 1, &buffer->buffer, &vkOffset);
    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::RecordBindIndexBuffer(
    void* commandBufferHandle, void* bufferHandle, IndexType type, std::size_t offset
) noexcept
{
    const auto* buffer = static_cast<const VulkanBufferHandle*>(bufferHandle);
    vkCmdBindIndexBuffer(
        static_cast<VkCommandBuffer>(commandBufferHandle),
        buffer->buffer,
        offset,
        type == IndexType::U16 ? VK_INDEX_TYPE_UINT16 : VK_INDEX_TYPE_UINT32
    );
    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::RecordPushConstants(
    void* commandBufferHandle, void* pipelineHandle, const void* data, std::uint32_t size
) noexcept
{
    const auto* pipeline = static_cast<const VulkanPipelineHandle*>(pipelineHandle);
    vkCmdPushConstants(
        static_cast<VkCommandBuffer>(commandBufferHandle), pipeline->layout, kPushConstantStages, 0, size, data
    );
    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::RecordDraw(
    void* commandBufferHandle,
    std::uint32_t vertexCount,
    std::uint32_t instanceCount,
    std::uint32_t firstVertex,
    std::uint32_t firstInstance
) noexcept
{
    vkCmdDraw(
        static_cast<VkCommandBuffer>(commandBufferHandle), vertexCount, instanceCount, firstVertex, firstInstance
    );
    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::RecordDrawIndexed(
    void* commandBufferHandle,
    std::uint32_t indexCount,
    std::uint32_t instanceCount,
    std::uint32_t firstIndex,
    std::int32_t vertexOffset,
    std::uint32_t firstInstance
) noexcept
{
    vkCmdDrawIndexed(
        static_cast<VkCommandBuffer>(commandBufferHandle),
        indexCount,
        instanceCount,
        firstIndex,
        vertexOffset,
        firstInstance
    );
    return {};
}

// ---------------------------------------------------------------------------------------------
// Parameter layouts, parameter blocks (descriptor sets) and swapchain readback
// ---------------------------------------------------------------------------------------------

std::expected<ParameterLayout, RenderError>
VulkanRenderDevice::CreateParameterLayout(const ParameterLayoutDesc& desc) noexcept
{
    const auto invalid = [](std::string message) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::InitializationFailed, .detail = std::move(message)}
        );
    };
    if (desc.bindings.empty()) {
        return invalid("CreateParameterLayout: a layout needs at least one binding");
    }
    if (desc.updateAfterBind && !m_bindless.supported) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::Unsupported,
                .detail =
                    "CreateParameterLayout: update-after-bind sets need descriptor indexing, which this device does "
                    "not offer (see RenderDevice::GetBindlessCapabilities())",
            }
        );
    }
    std::vector<VkDescriptorSetLayoutBinding> bindings;
    bindings.reserve(desc.bindings.size());
    for (const DescriptorBindingDesc& entry : desc.bindings) {
        if (ToVkShaderStages(entry.stages) == 0) {
            return invalid(
                "CreateParameterLayout: binding " + std::to_string(entry.binding) + " is visible to no stage"
            );
        }
        if (std::ranges::any_of(bindings, [&](const VkDescriptorSetLayoutBinding& other) {
                return other.binding == entry.binding;
            })) {
            return invalid("CreateParameterLayout: binding " + std::to_string(entry.binding) + " appears twice");
        }
        if (entry.count == 0) {
            return invalid(
                "CreateParameterLayout: binding " + std::to_string(entry.binding) +
                " is an unsized array; give it a length first (BindlessTable does this for bindless tables)"
            );
        }
        if (desc.updateAfterBind) {
            // Only sampled images and samplers have their update-after-bind feature enabled.
            if (entry.type == DescriptorType::UniformBuffer) {
                return invalid(
                    "CreateParameterLayout: uniform buffers cannot be bound in an update-after-bind set (binding " +
                    std::to_string(entry.binding) + ")"
                );
            }
            const std::uint32_t limit =
                entry.type == DescriptorType::Sampler ? m_bindless.maxSamplers : m_bindless.maxTextures;
            if (entry.count > limit) {
                return std::unexpected(
                    RenderError{
                        .code = RenderErrorCode::Unsupported,
                        .detail = "CreateParameterLayout: binding " + std::to_string(entry.binding) + " asks for " +
                                  std::to_string(entry.count) + " descriptors, the device hosts at most " +
                                  std::to_string(limit) + " in an update-after-bind set",
                    }
                );
            }
        }
        VkDescriptorSetLayoutBinding binding{};
        binding.binding = entry.binding;
        binding.descriptorType = ToVkDescriptorType(entry.type);
        binding.descriptorCount = entry.count;
        binding.stageFlags = ToVkShaderStages(entry.stages);
        bindings.push_back(binding);
    }

    // An update-after-bind set: every binding may be rewritten while the set is in use, and may be
    // left partly (or wholly) unwritten as long as no shader reads the empty slots.
    const std::vector<VkDescriptorBindingFlags> bindingFlags(
        bindings.size(),
        VK_DESCRIPTOR_BINDING_UPDATE_AFTER_BIND_BIT | VK_DESCRIPTOR_BINDING_PARTIALLY_BOUND_BIT |
            VK_DESCRIPTOR_BINDING_UPDATE_UNUSED_WHILE_PENDING_BIT
    );
    VkDescriptorSetLayoutBindingFlagsCreateInfo flagsInfo{};
    flagsInfo.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_BINDING_FLAGS_CREATE_INFO;
    flagsInfo.bindingCount = static_cast<std::uint32_t>(bindingFlags.size());
    flagsInfo.pBindingFlags = bindingFlags.data();

    VkDescriptorSetLayoutCreateInfo info{};
    info.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO;
    if (desc.updateAfterBind) {
        info.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_UPDATE_AFTER_BIND_POOL_BIT;
        info.pNext = &flagsInfo;
    }
    info.bindingCount = static_cast<std::uint32_t>(bindings.size());
    info.pBindings = bindings.data();
    VkDescriptorSetLayout layout = VK_NULL_HANDLE;
    if (const VkResult result = vkCreateDescriptorSetLayout(m_device, &info, nullptr, &layout); result != VK_SUCCESS) {
        return std::unexpected(
            MakeVkError(RenderErrorCode::InitializationFailed, "vkCreateDescriptorSetLayout", result)
        );
    }
    auto owner =
        std::make_shared<DescriptorSetLayoutOwner>(m_device, layout); // destroys `layout` if anything below fails
    // cppcheck-suppress unreadVariable
    auto* handle = new (std::nothrow) VulkanParameterLayoutHandle{.layout = layout, .owner = std::move(owner)};
    if (handle == nullptr) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::OutOfMemory, .detail = "out of memory for parameter layout handle"}
        );
    }
    return MakeParameterLayout(this, handle, desc);
}

void VulkanRenderDevice::ReleaseParameterLayout(void* nativeHandle) noexcept
{
    if (nativeHandle == nullptr) {
        return;
    }
    // The VkDescriptorSetLayout itself goes with the last ParameterBlock that still uses it.
    delete static_cast<VulkanParameterLayoutHandle*>(nativeHandle);
}

std::expected<ParameterBlock, RenderError>
VulkanRenderDevice::CreateParameterBlock(const ParameterLayout& layout) noexcept
{
    if (!layout.IsValid() || DeviceOf(layout) != this) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "CreateParameterBlock needs a valid ParameterLayout of this device",
            }
        );
    }
    const auto* layoutHandle = static_cast<const VulkanParameterLayoutHandle*>(layout.GetNativeHandle());
    const bool exclusive = layout.GetDesc().updateAfterBind;
    VkDescriptorPool pool = VK_NULL_HANDLE;
    VkDescriptorSet set = VK_NULL_HANDLE;
    if (exclusive) {
        // A bindless table gets a pool of its own, sized for it; the pool goes away with the block.
        auto created = CreateExclusiveDescriptorPool(m_device, layout.GetDesc());
        if (!created) {
            return std::unexpected(std::move(created.error()));
        }
        pool = *created;
        VkDescriptorSetAllocateInfo allocateInfo{};
        allocateInfo.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO;
        allocateInfo.descriptorPool = pool;
        allocateInfo.descriptorSetCount = 1;
        allocateInfo.pSetLayouts = &layoutHandle->layout;
        if (const VkResult result = vkAllocateDescriptorSets(m_device, &allocateInfo, &set); result != VK_SUCCESS) {
            vkDestroyDescriptorPool(m_device, pool, nullptr);
            return std::unexpected(MakeVkError(RenderErrorCode::OutOfMemory, "vkAllocateDescriptorSets", result));
        }
    } else {
        auto allocated = AllocateDescriptorSet(m_device, m_descriptorPools, layoutHandle->layout, pool);
        if (!allocated) {
            return std::unexpected(std::move(allocated.error()));
        }
        set = *allocated;
    }
    // cppcheck-suppress unreadVariable
    auto* handle = new (std::nothrow) VulkanParameterBlockHandle{
        .set = set,
        .pool = pool,
        .desc = layout.GetDesc(),
        .written = {},
        .layout = layoutHandle->owner,
        .ownsPool = exclusive,
    };
    if (handle == nullptr) {
        if (exclusive) {
            vkDestroyDescriptorPool(m_device, pool, nullptr);
        } else {
            vkFreeDescriptorSets(m_device, pool, 1, &set);
        }
        return std::unexpected(
            RenderError{.code = RenderErrorCode::OutOfMemory, .detail = "out of memory for parameter block handle"}
        );
    }
    if (!exclusive) {
        handle->written.reserve(handle->desc.bindings.size());
        for (const DescriptorBindingDesc& binding : handle->desc.bindings) {
            handle->written.emplace_back(binding.count, false);
        }
    }
    return MakeParameterBlock(this, handle, layout.GetDesc());
}

std::expected<ParameterBlock, RenderError> VulkanRenderDevice::AllocateFrameParameterBlock(
    void* frameSyncHandle, std::uint32_t frameIndex, const ParameterLayout& layout
) noexcept
{
    if (layout.GetDesc().updateAfterBind) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "AllocateParameterBlock: update-after-bind layouts (bindless tables) are long-lived; use "
                          "RenderDevice::CreateParameterBlock()",
            }
        );
    }
    auto* frameSync = static_cast<VulkanFrameSyncHandle*>(frameSyncHandle);
    if (frameSync == nullptr || frameIndex >= frameSync->slots.size()) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "AllocateParameterBlock: invalid frame slot",
            }
        );
    }
    const auto* layoutHandle = static_cast<const VulkanParameterLayoutHandle*>(layout.GetNativeHandle());
    VkDescriptorPool pool = VK_NULL_HANDLE;
    auto set =
        AllocateDescriptorSet(m_device, frameSync->slots[frameIndex].descriptorPools, layoutHandle->layout, pool);
    if (!set) {
        return std::unexpected(std::move(set.error()));
    }
    // pool stays VK_NULL_HANDLE in the handle: the slot's pool is reset as a whole, never per set.
    // cppcheck-suppress unreadVariable
    auto* handle = new (std::nothrow) VulkanParameterBlockHandle{
        .set = *set,
        .pool = VK_NULL_HANDLE,
        .desc = layout.GetDesc(),
        .written = {},
        .layout = layoutHandle->owner,
    };
    if (handle == nullptr) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::OutOfMemory, .detail = "out of memory for parameter block handle"}
        );
    }
    handle->written.reserve(handle->desc.bindings.size());
    for (const DescriptorBindingDesc& binding : handle->desc.bindings) {
        handle->written.emplace_back(binding.count, false);
    }
    return MakeParameterBlock(this, handle, layout.GetDesc());
}

void VulkanRenderDevice::ReleaseParameterBlock(void* nativeHandle) noexcept
{
    if (nativeHandle == nullptr) {
        return;
    }
    auto* handle = static_cast<VulkanParameterBlockHandle*>(nativeHandle);
    if (handle->ownsPool) {
        vkDestroyDescriptorPool(m_device, handle->pool, nullptr); // frees the one set in it
    } else if (handle->pool != VK_NULL_HANDLE) {
        vkFreeDescriptorSets(m_device, handle->pool, 1, &handle->set);
    }
    delete handle;
}

namespace {

/// Writes one descriptor of `block` and marks the binding written. `binding` exists (the frontend
/// checked it against the layout description it holds, which is the same one the handle copied).
void WriteDescriptor(
    VkDevice device,
    VulkanParameterBlockHandle& block,
    std::uint32_t binding,
    std::uint32_t arrayElement,
    VkDescriptorType type,
    const VkDescriptorBufferInfo* bufferInfo,
    const VkDescriptorImageInfo* imageInfo
) noexcept
{
    VkWriteDescriptorSet write{};
    write.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
    write.dstSet = block.set;
    write.dstBinding = binding;
    write.dstArrayElement = arrayElement;
    write.descriptorCount = 1;
    write.descriptorType = type;
    write.pBufferInfo = bufferInfo;
    write.pImageInfo = imageInfo;
    vkUpdateDescriptorSets(device, 1, &write, 0, nullptr);
    for (std::size_t i = 0; i < block.desc.bindings.size(); ++i) {
        if (block.desc.bindings[i].binding == binding && !block.written.empty()) {
            block.written[i][arrayElement] = true;
        }
    }
}

} // namespace

std::expected<void, RenderError> VulkanRenderDevice::UpdateParameterBlockBuffer(
    void* blockHandle,
    std::uint32_t binding,
    std::uint32_t arrayElement,
    const Buffer& buffer,
    std::size_t offset,
    std::size_t size
) noexcept
{
    const auto invalid = [](std::string message) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::InitializationFailed, .detail = std::move(message)}
        );
    };
    auto* block = static_cast<VulkanParameterBlockHandle*>(blockHandle);
    const auto* bufferHandle = static_cast<const VulkanBufferHandle*>(buffer.GetNativeHandle());
    if (!HasFlag(bufferHandle->usage, BufferUsage::UniformBuffer)) {
        return invalid("SetBuffer: the buffer was not created with BufferUsage::UniformBuffer");
    }
    if (offset % m_uniformBufferAlignment != 0) {
        return invalid(
            "SetBuffer: offset " + std::to_string(offset) +
            " is not a multiple of the device's uniform buffer alignment (" + std::to_string(m_uniformBufferAlignment) +
            ")"
        );
    }
    if (size > m_maxUniformBufferRange) {
        return invalid(
            "SetBuffer: range of " + std::to_string(size) +
            " bytes exceeds the device's maximum uniform buffer range (" + std::to_string(m_maxUniformBufferRange) + ")"
        );
    }
    const VkDescriptorBufferInfo info{.buffer = bufferHandle->buffer, .offset = offset, .range = size};
    WriteDescriptor(m_device, *block, binding, arrayElement, VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER, &info, nullptr);
    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::UpdateParameterBlockImage(
    void* blockHandle, std::uint32_t binding, std::uint32_t arrayElement, const Image& image
) noexcept
{
    auto* block = static_cast<VulkanParameterBlockHandle*>(blockHandle);
    const auto* imageHandle = static_cast<const VulkanImageHandle*>(image.GetNativeHandle());
    if (imageHandle->view == VK_NULL_HANDLE || imageHandle->restingLayout != VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::InitializationFailed,
                .detail = "SetTexture: the image was not created with ImageUsage::Sampled",
            }
        );
    }
    const VkDescriptorImageInfo info{
        .sampler = VK_NULL_HANDLE,
        .imageView = imageHandle->view,
        .imageLayout = imageHandle->restingLayout,
    };
    WriteDescriptor(m_device, *block, binding, arrayElement, VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, nullptr, &info);
    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::UpdateParameterBlockSampler(
    void* blockHandle, std::uint32_t binding, std::uint32_t arrayElement, const Sampler& sampler
) noexcept
{
    auto* block = static_cast<VulkanParameterBlockHandle*>(blockHandle);
    const auto* samplerHandle = static_cast<const VulkanSamplerHandle*>(sampler.GetNativeHandle());
    const VkDescriptorImageInfo info{
        .sampler = samplerHandle->sampler,
        .imageView = VK_NULL_HANDLE,
        .imageLayout = VK_IMAGE_LAYOUT_UNDEFINED,
    };
    WriteDescriptor(m_device, *block, binding, arrayElement, VK_DESCRIPTOR_TYPE_SAMPLER, nullptr, &info);
    return {};
}

std::expected<void, RenderError> VulkanRenderDevice::RecordBindParameterBlock(
    void* commandBufferHandle, void* pipelineHandle, std::uint32_t set, void* blockHandle
) noexcept
{
    const auto invalid = [](std::string message) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::InitializationFailed, .detail = std::move(message)}
        );
    };
    const auto* pipeline = static_cast<const VulkanPipelineHandle*>(pipelineHandle);
    const auto* block = static_cast<const VulkanParameterBlockHandle*>(blockHandle);
    if (set >= pipeline->sets.size()) {
        return invalid(
            "BindParameterBlock: the pipeline has " + std::to_string(pipeline->sets.size()) + " descriptor sets, set " +
            std::to_string(set) + " does not exist"
        );
    }
    if (!pipeline->sets[set].IsCompatibleWith(block->desc)) {
        return invalid(
            "BindParameterBlock: the block was built for a layout that is not compatible with set " +
            std::to_string(set)
        );
    }
    // (Update-after-bind blocks track nothing: their bindings are partially bound.)
    for (std::size_t i = 0; i < block->written.size(); ++i) {
        for (std::size_t element = 0; element < block->written[i].size(); ++element) {
            if (!block->written[i][element]) {
                return invalid(
                    "BindParameterBlock: binding " + std::to_string(block->desc.bindings[i].binding) + " ('" +
                    block->desc.bindings[i].name + "')" +
                    (block->written[i].size() > 1 ? " element " + std::to_string(element) : std::string()) +
                    " was never written"
                );
            }
        }
    }
    vkCmdBindDescriptorSets(
        static_cast<VkCommandBuffer>(commandBufferHandle),
        VK_PIPELINE_BIND_POINT_GRAPHICS,
        pipeline->layout,
        set,
        1,
        &block->set,
        0,
        nullptr
    );
    return {};
}

SwapchainFormat VulkanRenderDevice::GetSwapchainFormat(void* swapchainHandle) const noexcept
{
    const auto* target = static_cast<const VulkanSwapchainHandle*>(swapchainHandle);
    switch (target->format) {
        case VK_FORMAT_B8G8R8A8_UNORM:
            return SwapchainFormat::Bgra8Unorm;
        case VK_FORMAT_B8G8R8A8_SRGB:
            return SwapchainFormat::Bgra8Srgb;
        case VK_FORMAT_R8G8B8A8_UNORM:
            return SwapchainFormat::Rgba8Unorm;
        case VK_FORMAT_R8G8B8A8_SRGB:
            return SwapchainFormat::Rgba8Srgb;
        default:
            return SwapchainFormat::Other;
    }
}

std::expected<void, RenderError> VulkanRenderDevice::RecordCopySwapchainImageToBuffer(
    void* commandBufferHandle, void* swapchainHandle, std::uint32_t imageIndex, const Buffer& dst
) noexcept
{
    const auto invalid = [](std::string message) {
        return std::unexpected(
            RenderError{.code = RenderErrorCode::InitializationFailed, .detail = std::move(message)}
        );
    };
    const auto* target = static_cast<const VulkanSwapchainHandle*>(swapchainHandle);
    if (target == nullptr || imageIndex >= target->images.size()) {
        return invalid("CopySwapchainImageToBuffer: invalid swapchain or image index");
    }
    if (!target->readback) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::Unsupported,
                .detail = "CopySwapchainImageToBuffer: the surface does not allow reading its images back",
            }
        );
    }
    if (GetSwapchainFormat(swapchainHandle) == SwapchainFormat::Other) {
        return std::unexpected(
            RenderError{
                .code = RenderErrorCode::Unsupported,
                .detail = "CopySwapchainImageToBuffer: only 4-byte-per-pixel swapchain formats",
            }
        );
    }
    if (DeviceOf(dst) != this) {
        return invalid("CopySwapchainImageToBuffer: the buffer belongs to another device");
    }
    const auto* dstHandle = static_cast<const VulkanBufferHandle*>(dst.GetNativeHandle());
    if (!HasFlag(dstHandle->usage, BufferUsage::TransferDst)) {
        return invalid("CopySwapchainImageToBuffer: the buffer was not created with BufferUsage::TransferDst");
    }
    const std::size_t bytes = static_cast<std::size_t>(target->extent.width) * target->extent.height * 4U;
    if (dst.GetSize() < bytes) {
        return invalid(
            "CopySwapchainImageToBuffer: the buffer holds " + std::to_string(dst.GetSize()) +
            " bytes, the image needs " + std::to_string(bytes)
        );
    }

    auto* const commandBuffer = static_cast<VkCommandBuffer>(commandBufferHandle);
    const VkImage image = target->images[imageIndex];
    const VkImageSubresourceRange range{
        .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT,
        .baseMipLevel = 0,
        .levelCount = 1,
        .baseArrayLayer = 0,
        .layerCount = 1,
    };
    // EndRendering() left the image in PRESENT_SRC with its color writes made available to the
    // bottom of the pipe; this transition waits for the same writes again (source = color output)
    // so it does not depend on that barrier's scope.
    CmdImageBarrier(
        commandBuffer,
        m_synchronization2,
        {
            .image = image,
            .range = range,
            .oldLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
            .newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
            .srcStage = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
            .srcAccess = VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
            .dstStage = VK_PIPELINE_STAGE_2_TRANSFER_BIT,
            .dstAccess = VK_ACCESS_2_TRANSFER_READ_BIT,
        }
    );
    VkBufferImageCopy region{};
    region.imageSubresource = {
        .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT,
        .mipLevel = 0,
        .baseArrayLayer = 0,
        .layerCount = 1,
    };
    region.imageExtent = {.width = target->extent.width, .height = target->extent.height, .depth = 1};
    vkCmdCopyImageToBuffer(commandBuffer, image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, dstHandle->buffer, 1, &region);
    CmdMakeTransferWritesVisible(commandBuffer, m_synchronization2, dstHandle->buffer, 0, bytes);
    CmdImageBarrier(
        commandBuffer,
        m_synchronization2,
        {
            .image = image,
            .range = range,
            .oldLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
            .newLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
            .srcStage = VK_PIPELINE_STAGE_2_TRANSFER_BIT,
            .srcAccess = VK_ACCESS_2_TRANSFER_READ_BIT,
            .dstStage = VK_PIPELINE_STAGE_2_BOTTOM_OF_PIPE_BIT,
            .dstAccess = 0,
        }
    );
    return {};
}

} // namespace renderer::backend::vulkan
