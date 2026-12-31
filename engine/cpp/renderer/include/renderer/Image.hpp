#ifndef COREVERSE_RENDERER_RENDERER_IMAGE_HPP
#define COREVERSE_RENDERER_RENDERER_IMAGE_HPP

#include <algorithm>
#include <bit>
#include <cstddef>
#include <cstdint>

namespace renderer {

class RenderDevice;

/// Pixel formats a 2D image can have. Deliberately small: the formats textures and readback
/// need today, each with a fixed number of bytes per pixel so upload/readback sizes can be
/// checked without asking the backend. Rgba8Srgb is Rgba8Unorm with the sRGB transfer function:
/// sampling decodes to linear, and mip generation averages in linear space.
enum class ImageFormat {
    R8Unorm,
    Rg8Unorm,
    Rgba8Unorm,
    Rgba8Srgb,
    Rgba16Float,
};

/// Bytes one pixel of `format` takes in CPU memory (rows are tightly packed, no padding).
[[nodiscard]] constexpr std::uint32_t BytesPerPixel(ImageFormat format) noexcept
{
    switch (format) {
        case ImageFormat::R8Unorm:
            return 1;
        case ImageFormat::Rg8Unorm:
            return 2;
        case ImageFormat::Rgba8Unorm:
        case ImageFormat::Rgba8Srgb:
            return 4;
        case ImageFormat::Rgba16Float:
            return 8;
    }
    return 0;
}

/// Bitmask describing what an image will be used for; the same idea as BufferUsage.
///
/// Sampled: read by shaders through a Sampler (the image's resting state). TransferDst is what
/// RenderDevice::UploadImage() and GenerateMips() need, TransferSrc what CopyImageToBuffer() and
/// GenerateMips() need.
enum class ImageUsage : std::uint32_t {
    None = 0,
    Sampled = 1U << 0,
    TransferSrc = 1U << 1,
    TransferDst = 1U << 2,
};

constexpr ImageUsage operator|(ImageUsage lhs, ImageUsage rhs) noexcept
{
    return static_cast<ImageUsage>(static_cast<std::uint32_t>(lhs) | static_cast<std::uint32_t>(rhs));
}

constexpr bool HasFlag(ImageUsage value, ImageUsage flag) noexcept
{
    return (static_cast<std::uint32_t>(value) & static_cast<std::uint32_t>(flag)) != 0;
}

/// Number of mip levels of a full chain down to 1x1 for a width x height base level.
[[nodiscard]] constexpr std::uint32_t FullMipChainLength(std::uint32_t width, std::uint32_t height) noexcept
{
    return static_cast<std::uint32_t>(std::bit_width(std::max({width, height, 1U})));
}

/// Size of mip `level` for a base dimension (halved per level, never below 1).
[[nodiscard]] constexpr std::uint32_t MipDimension(std::uint32_t baseDimension, std::uint32_t level) noexcept
{
    return std::max(baseDimension >> std::min(level, 31U), 1U);
}

/// A single-layer 2D image.
struct ImageDesc {
    std::uint32_t width = 0;
    std::uint32_t height = 0;
    /// Number of mip levels; 0 means the full chain (FullMipChainLength). Must not exceed it.
    std::uint32_t mipLevels = 1;
    ImageFormat format = ImageFormat::Rgba8Unorm;
    ImageUsage usage = ImageUsage::None;
};

/// Move-only RAII handle to a GPU image (device-local memory) together with the view shaders
/// sample it through. Created by RenderDevice::CreateImage(); same ownership rule as Buffer: it
/// must be destroyed before the device's Shutdown().
///
/// Layout contract (what makes "an image" safe to hand to later milestones' descriptors): every
/// image always RESTS in one layout - SHADER_READ_ONLY_OPTIMAL if it has ImageUsage::Sampled,
/// GENERAL otherwise - and every device call that touches it (CreateImage, UploadImage,
/// GenerateMips, CopyImageToBuffer) starts and ends there. Callers never see or track layouts.
/// The contents of a freshly created image are undefined until uploaded.
class Image
{
public:
    Image() noexcept = default;
    ~Image();

    Image(const Image&) = delete;
    Image& operator=(const Image&) = delete;

    Image(Image&& other) noexcept;
    Image& operator=(Image&& other) noexcept;

    [[nodiscard]] bool IsValid() const noexcept
    {
        return m_nativeHandle != nullptr;
    }

    [[nodiscard]] std::uint32_t GetWidth() const noexcept
    {
        return m_desc.width;
    }
    [[nodiscard]] std::uint32_t GetHeight() const noexcept
    {
        return m_desc.height;
    }
    /// The resolved count (a requested 0 became the full chain).
    [[nodiscard]] std::uint32_t GetMipLevels() const noexcept
    {
        return m_desc.mipLevels;
    }
    [[nodiscard]] ImageFormat GetFormat() const noexcept
    {
        return m_desc.format;
    }
    [[nodiscard]] ImageUsage GetUsage() const noexcept
    {
        return m_desc.usage;
    }

    [[nodiscard]] std::uint32_t GetMipWidth(std::uint32_t level) const noexcept
    {
        return MipDimension(m_desc.width, level);
    }
    [[nodiscard]] std::uint32_t GetMipHeight(std::uint32_t level) const noexcept
    {
        return MipDimension(m_desc.height, level);
    }
    /// Bytes of mip `level` as UploadImage()/CopyImageToBuffer() expect them: tightly packed rows.
    [[nodiscard]] std::size_t GetMipSizeBytes(std::uint32_t level) const noexcept
    {
        return static_cast<std::size_t>(GetMipWidth(level)) * GetMipHeight(level) * BytesPerPixel(m_desc.format);
    }

    /// Backend-owned opaque resource pointer; same contract as Buffer::GetNativeHandle().
    [[nodiscard]] void* GetNativeHandle() const noexcept
    {
        return m_nativeHandle;
    }

private:
    friend class RenderDevice;

    Image(RenderDevice* device, void* nativeHandle, const ImageDesc& resolvedDesc) noexcept
        : m_device(device), m_nativeHandle(nativeHandle), m_desc(resolvedDesc)
    {}

    void Release() noexcept;

    RenderDevice* m_device = nullptr;
    void* m_nativeHandle = nullptr;
    ImageDesc m_desc{};
};

} // namespace renderer

#endif // COREVERSE_RENDERER_RENDERER_IMAGE_HPP
