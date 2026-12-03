// Renderer M4 proof: Image, Sampler and the image side of the staging path --
// RenderDevice::CreateImage(), UploadImage(), GenerateMips(), CopyImageToBuffer(), CreateSampler():
//
//   * every ImageFormat round-trips: upload a level, copy it into a GpuToCpu buffer, Read() returns
//     the same bytes (odd, non-power-of-two sizes: rows are tightly packed, no padding);
//   * levels are independent: uploading level k touches only level k;
//   * GenerateMips() builds the chain from level 0 - checked against a CPU 2x2 box filter within
//     +-1 for RGBA8, and for a flat colour also for sRGB (averaging a flat colour in linear space
//     gives the same colour back) and half floats;
//   * a level larger than the staging buffer is uploaded in bands of rows;
//   * samplers can be created with every filter/address combination and clamp anisotropy;
//   * every misuse is an error and not a validation-layer message: empty/oversized/over-chained
//     descriptions, missing usage flags, wrong size, level out of range, offsets, an image of
//     another device; a (simulated) lost device is DeviceLost.
//
// Run with the validation layer (and, for a stricter check, with synchronization validation:
// VK_LAYER_ENABLES=VK_VALIDATION_FEATURE_ENABLE_SYNCHRONIZATION_VALIDATION_EXT): a missing or
// wrong layout transition or barrier shows up there. What this test cannot show is a shader
// sampling the image - that needs descriptors and arrives with them.

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <memory>
#include <string>
#include <utility>
#include <vector>

#include "renderer/Diagnostics.hpp"
#include "renderer/RenderDeviceFactory.hpp"

namespace {

using renderer::Buffer;
using renderer::BufferDesc;
using renderer::BufferMemoryUsage;
using renderer::BufferUsage;
using renderer::Image;
using renderer::ImageDesc;
using renderer::ImageFormat;
using renderer::ImageUsage;

/// True when the environment variable is set to something other than "" / "0". std::getenv is
/// flagged as unsafe by MSVC (C4996), hence the _dupenv_s.
bool EnvFlagSet(const char* name)
{
#if defined(_WIN32)
    char* value = nullptr;
    std::size_t length = 0;
    if (_dupenv_s(&value, &length, name) != 0 || value == nullptr) {
        return false;
    }
    const bool set = value[0] != '\0' && value[0] != '0';
    std::free(value);
    return set;
#else
    const char* value = std::getenv(name);
    return value != nullptr && value[0] != '\0' && value[0] != '0';
#endif
}

bool Fail(const std::string& what)
{
    std::fprintf(stderr, "FAIL: %s\n", what.c_str());
    return false;
}

bool Fail(const std::string& what, const renderer::RenderError& error)
{
    return Fail(what + ": " + error.detail);
}

/// Deterministic pseudo-random bytes (xorshift), different for every `seed`.
std::vector<std::byte> Pattern(std::size_t size, std::uint32_t seed)
{
    std::vector<std::byte> bytes(size);
    std::uint32_t state = seed * 2654435761u + 12345u;
    for (std::byte& b : bytes) {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        b = static_cast<std::byte>(state & 0xFFu);
    }
    return bytes;
}

constexpr ImageUsage kTransfer = ImageUsage::TransferSrc | ImageUsage::TransferDst;
constexpr ImageUsage kTexture = ImageUsage::Sampled | ImageUsage::TransferSrc | ImageUsage::TransferDst;

std::expected<Image, renderer::RenderError> MakeImage(
    renderer::RenderDevice& device,
    std::uint32_t w,
    std::uint32_t h,
    std::uint32_t mips,
    ImageFormat format,
    ImageUsage usage
)
{
    ImageDesc desc{};
    desc.width = w;
    desc.height = h;
    desc.mipLevels = mips;
    desc.format = format;
    desc.usage = usage;
    return device.CreateImage(desc);
}

std::expected<Buffer, renderer::RenderError> MakeReadbackBuffer(renderer::RenderDevice& device, std::size_t size)
{
    BufferDesc desc{};
    desc.size = size;
    desc.usage = BufferUsage::TransferDst;
    desc.memoryUsage = BufferMemoryUsage::GpuToCpu;
    return device.CreateBuffer(desc);
}

bool ReadBackLevel(renderer::RenderDevice& device, const Image& image, std::uint32_t level, std::vector<std::byte>& out)
{
    const std::size_t bytes = image.GetMipSizeBytes(level);
    auto buffer = MakeReadbackBuffer(device, bytes);
    if (!buffer) {
        return Fail("CreateBuffer (readback)", buffer.error());
    }
    if (auto copied = device.CopyImageToBuffer(image, *buffer, level); !copied) {
        return Fail("CopyImageToBuffer (level " + std::to_string(level) + ")", copied.error());
    }
    out.assign(bytes, std::byte{0});
    if (auto read = buffer->Read(out.data(), bytes); !read) {
        return Fail("Buffer::Read (readback)", read.error());
    }
    return true;
}

bool SameBytes(const std::vector<std::byte>& a, const std::vector<std::byte>& b)
{
    return a.size() == b.size() && std::memcmp(a.data(), b.data(), a.size()) == 0;
}

const char* Name(ImageFormat format)
{
    switch (format) {
        case ImageFormat::R8Unorm:
            return "R8Unorm";
        case ImageFormat::Rg8Unorm:
            return "Rg8Unorm";
        case ImageFormat::Rgba8Unorm:
            return "Rgba8Unorm";
        case ImageFormat::Rgba8Srgb:
            return "Rgba8Srgb";
        case ImageFormat::Rgba16Float:
            return "Rgba16Float";
    }
    return "?";
}

constexpr ImageFormat kAllFormats[] = {
    ImageFormat::R8Unorm,
    ImageFormat::Rg8Unorm,
    ImageFormat::Rgba8Unorm,
    ImageFormat::Rgba8Srgb,
    ImageFormat::Rgba16Float
};

bool TestFormatRoundTrips(renderer::RenderDevice& device)
{
    for (const ImageFormat format : kAllFormats) {
        // Odd sizes on purpose: rows of 37 and 23 pixels are not multiples of anything.
        for (const auto& [w, h] : {std::pair{37u, 23u}, std::pair{1u, 1u}, std::pair{64u, 1u}, std::pair{1u, 64u}}) {
            auto image = MakeImage(device, w, h, 1, format, kTexture);
            if (!image) {
                return Fail(std::string("CreateImage ") + Name(format), image.error());
            }
            if (image->GetWidth() != w || image->GetHeight() != h || image->GetMipLevels() != 1 ||
                image->GetFormat() != format) {
                return Fail("Image getters do not match the description");
            }
            const auto data = Pattern(image->GetMipSizeBytes(0), 1 + static_cast<std::uint32_t>(format) * 7 + w + h);
            if (data.size() != static_cast<std::size_t>(w) * h * renderer::BytesPerPixel(format)) {
                return Fail("GetMipSizeBytes is not width*height*bytes-per-pixel");
            }
            if (auto up = device.UploadImage(*image, data.data(), data.size()); !up) {
                return Fail(std::string("UploadImage ") + Name(format), up.error());
            }
            std::vector<std::byte> back;
            if (!ReadBackLevel(device, *image, 0, back) || !SameBytes(back, data)) {
                return Fail(
                    std::string("round trip of ") + Name(format) + " " + std::to_string(w) + "x" + std::to_string(h) +
                    " returned different bytes"
                );
            }
        }
    }
    // A transfer-only image (no Sampled usage) rests in another layout but behaves the same.
    auto plain = MakeImage(device, 16, 16, 1, ImageFormat::Rgba8Unorm, kTransfer);
    if (!plain) {
        return Fail("CreateImage (transfer only)", plain.error());
    }
    const auto data = Pattern(plain->GetMipSizeBytes(0), 99);
    std::vector<std::byte> back;
    if (!device.UploadImage(*plain, data.data(), data.size()) || !ReadBackLevel(device, *plain, 0, back) ||
        !SameBytes(back, data)) {
        return Fail("a transfer-only image did not round-trip");
    }
    // Uploading again replaces the contents; reading twice gives the same.
    const auto data2 = Pattern(plain->GetMipSizeBytes(0), 100);
    if (!device.UploadImage(*plain, data2.data(), data2.size()) || !ReadBackLevel(device, *plain, 0, back) ||
        !SameBytes(back, data2) || !ReadBackLevel(device, *plain, 0, back) || !SameBytes(back, data2)) {
        return Fail("a second upload did not replace the contents / a second readback differs");
    }
    return true;
}

bool TestLevelsAreIndependent(renderer::RenderDevice& device)
{
    auto image = MakeImage(device, 40, 24, 0, ImageFormat::Rgba8Unorm, kTexture); // 0 = full chain
    if (!image) {
        return Fail("CreateImage (full chain)", image.error());
    }
    const std::uint32_t expectedLevels = renderer::FullMipChainLength(40, 24);
    if (image->GetMipLevels() != expectedLevels || expectedLevels != 6) {
        return Fail("a mipLevels of 0 did not resolve to the full chain (40x24 has 6 levels)");
    }
    const std::uint32_t widths[] = {40, 20, 10, 5, 2, 1};
    const std::uint32_t heights[] = {24, 12, 6, 3, 1, 1};
    std::vector<std::vector<std::byte>> uploaded(expectedLevels);
    for (std::uint32_t level = 0; level < expectedLevels; ++level) {
        if (image->GetMipWidth(level) != widths[level] || image->GetMipHeight(level) != heights[level]) {
            return Fail("mip level " + std::to_string(level) + " has the wrong dimensions");
        }
        uploaded[level] = Pattern(image->GetMipSizeBytes(level), 50 + level);
        if (auto up = device.UploadImage(*image, uploaded[level].data(), uploaded[level].size(), level); !up) {
            return Fail("UploadImage (level " + std::to_string(level) + ")", up.error());
        }
    }
    // Uploading them one after the other must not have disturbed an earlier level.
    for (std::uint32_t level = 0; level < expectedLevels; ++level) {
        std::vector<std::byte> back;
        if (!ReadBackLevel(device, *image, level, back) || !SameBytes(back, uploaded[level])) {
            return Fail("mip level " + std::to_string(level) + " lost its contents or got another level's");
        }
    }
    return true;
}

/// CPU reference for one 2:1 step of GenerateMips on an RGBA8 image: the average of the 2x2 block
/// (a bilinear sample exactly between four texels). Odd sizes are not tested against this.
std::vector<std::byte>
BoxDownsample(const std::vector<std::byte>& src, std::uint32_t w, std::uint32_t h, std::uint32_t channels)
{
    const std::uint32_t dw = std::max(w / 2, 1u);
    const std::uint32_t dh = std::max(h / 2, 1u);
    std::vector<std::byte> dst(static_cast<std::size_t>(dw) * dh * channels);
    for (std::uint32_t y = 0; y < dh; ++y) {
        for (std::uint32_t x = 0; x < dw; ++x) {
            for (std::uint32_t c = 0; c < channels; ++c) {
                unsigned sum = 0;
                for (std::uint32_t dy = 0; dy < 2; ++dy) {
                    for (std::uint32_t dx = 0; dx < 2; ++dx) {
                        const std::uint32_t sx = std::min(x * 2 + dx, w - 1);
                        const std::uint32_t sy = std::min(y * 2 + dy, h - 1);
                        sum += static_cast<unsigned>(src[(static_cast<std::size_t>(sy) * w + sx) * channels + c]);
                    }
                }
                dst[(static_cast<std::size_t>(y) * dw + x) * channels + c] = static_cast<std::byte>((sum + 2) / 4);
            }
        }
    }
    return dst;
}

bool TestGenerateMips(renderer::RenderDevice& device)
{
    // --- RGBA8 / R8 / Rg8 against the CPU box filter, power-of-two sizes ---
    for (const ImageFormat format : {ImageFormat::Rgba8Unorm, ImageFormat::R8Unorm, ImageFormat::Rg8Unorm}) {
        const std::uint32_t channels = renderer::BytesPerPixel(format);
        auto image = MakeImage(device, 64, 32, 0, format, kTexture);
        if (!image) {
            return Fail(std::string("CreateImage (mips) ") + Name(format), image.error());
        }
        auto expected = Pattern(image->GetMipSizeBytes(0), 3 + channels);
        if (auto up = device.UploadImage(*image, expected.data(), expected.size()); !up) {
            return Fail("UploadImage (mips level 0)", up.error());
        }
        if (auto gen = device.GenerateMips(*image); !gen) {
            return Fail(std::string("GenerateMips ") + Name(format), gen.error());
        }
        // Every level is checked against the box filter of the level the GPU actually produced
        // before it (not of a CPU-rounded chain): each step is allowed one unit of rounding
        // difference, and chaining the CPU's roundings would let that error add up.
        std::uint32_t w = 64;
        std::uint32_t h = 32;
        std::vector<std::byte> previous = expected; // level 0 as uploaded
        for (std::uint32_t level = 1; level < image->GetMipLevels(); ++level) {
            expected = BoxDownsample(previous, w, h, channels);
            w = std::max(w / 2, 1u);
            h = std::max(h / 2, 1u);
            std::vector<std::byte> back;
            if (!ReadBackLevel(device, *image, level, back)) {
                return false;
            }
            previous = back;
            if (back.size() != expected.size()) {
                return Fail("generated level has the wrong size");
            }
            int worst = 0;
            for (std::size_t i = 0; i < back.size(); ++i) {
                worst = std::max(worst, std::abs(static_cast<int>(back[i]) - static_cast<int>(expected[i])));
            }
            if (worst > 1) {
                return Fail(
                    std::string(Name(format)) + " level " + std::to_string(level) + " differs from the box filter by " +
                    std::to_string(worst)
                );
            }
        }
        // Level 0 must have survived the blits.
        std::vector<std::byte> level0;
        const auto original = Pattern(image->GetMipSizeBytes(0), 3 + channels);
        if (!ReadBackLevel(device, *image, 0, level0) || !SameBytes(level0, original)) {
            return Fail("GenerateMips changed level 0");
        }
    }

    // --- a flat colour stays that colour on every level, in every format (also sRGB and float) ---
    for (const ImageFormat format : kAllFormats) {
        auto image = MakeImage(device, 17, 9, 0, format, kTexture); // odd on purpose
        if (!image) {
            return Fail(std::string("CreateImage (flat) ") + Name(format), image.error());
        }
        std::vector<std::byte> flat(image->GetMipSizeBytes(0));
        // One pixel pattern repeated: bytes 0x40 0x80 0xC0 0xFF... valid for every format (for the
        // half floats 0x80C0 / 0xFF40 style patterns would be odd values, so use a real half: 0.5).
        if (format == ImageFormat::Rgba16Float) {
            for (std::size_t i = 0; i < flat.size(); i += 2) {
                flat[i] = std::byte{0x00};
                flat[i + 1] = std::byte{0x38}; // IEEE half 0x3800 = 0.5
            }
        } else {
            for (std::size_t i = 0; i < flat.size(); ++i) {
                flat[i] = static_cast<std::byte>(0x30 + (i % renderer::BytesPerPixel(format)) * 0x30);
            }
        }
        if (!device.UploadImage(*image, flat.data(), flat.size()) || !device.GenerateMips(*image)) {
            return Fail(std::string("upload/GenerateMips of a flat ") + Name(format) + " image failed");
        }
        for (std::uint32_t level = 1; level < image->GetMipLevels(); ++level) {
            std::vector<std::byte> back;
            if (!ReadBackLevel(device, *image, level, back)) {
                return false;
            }
            const std::uint32_t bpp = renderer::BytesPerPixel(format);
            for (std::size_t i = 0; i < back.size(); ++i) {
                const int want = static_cast<int>(flat[i % bpp]);
                if (std::abs(static_cast<int>(back[i]) - want) > 1) {
                    return Fail(
                        std::string("a flat ") + Name(format) + " image changed colour on level " +
                        std::to_string(level)
                    );
                }
            }
        }
    }

    // --- a single level: nothing to do, still fine ---
    auto single = MakeImage(device, 8, 8, 1, ImageFormat::Rgba8Unorm, kTexture);
    if (!single || !device.GenerateMips(*single)) {
        return Fail("GenerateMips on a single-level image should be a successful no-op");
    }
    return true;
}

bool TestBandedUpload(renderer::RenderDevice& device)
{
    // 4096 x 2051 RGBA8 = 32+ MiB: more than the 16 MiB staging buffer, and the row count is not a
    // multiple of the band height, so there is a short last band.
    constexpr std::uint32_t kW = 4096;
    constexpr std::uint32_t kH = 2051;
    auto image = MakeImage(device, kW, kH, 1, ImageFormat::Rgba8Unorm, kTexture);
    if (!image) {
        return Fail("CreateImage (large)", image.error());
    }
    const auto data = Pattern(image->GetMipSizeBytes(0), 77);
    if (auto up = device.UploadImage(*image, data.data(), data.size()); !up) {
        return Fail("UploadImage (large)", up.error());
    }
    std::vector<std::byte> back;
    if (!ReadBackLevel(device, *image, 0, back) || !SameBytes(back, data)) {
        return Fail("a banded upload returned different bytes");
    }
    return true;
}

bool TestSamplers(renderer::RenderDevice& device)
{
    using renderer::AddressMode;
    using renderer::FilterMode;
    using renderer::MipmapMode;
    using renderer::SamplerDesc;

    std::vector<renderer::Sampler> keep;
    for (const FilterMode min : {FilterMode::Nearest, FilterMode::Linear}) {
        for (const FilterMode mag : {FilterMode::Nearest, FilterMode::Linear}) {
            for (const MipmapMode mip : {MipmapMode::Nearest, MipmapMode::Linear}) {
                for (const AddressMode address :
                     {AddressMode::Repeat, AddressMode::MirroredRepeat, AddressMode::ClampToEdge}) {
                    SamplerDesc desc{};
                    desc.minFilter = min;
                    desc.magFilter = mag;
                    desc.mipmapMode = mip;
                    desc.addressModeU = address;
                    desc.addressModeV = address;
                    auto sampler = device.CreateSampler(desc);
                    if (!sampler || !sampler->IsValid() || sampler->GetNativeHandle() == nullptr) {
                        return Fail("CreateSampler for a valid description failed");
                    }
                    keep.push_back(std::move(*sampler));
                }
            }
        }
    }
    // Anisotropy beyond what the device supports is clamped, not rejected; so is 'off' and nonsense-high.
    for (const float anisotropy : {0.0f, 1.0f, 2.0f, 16.0f, 1000.0f}) {
        SamplerDesc desc{};
        desc.maxAnisotropy = anisotropy;
        if (!device.CreateSampler(desc)) {
            return Fail("CreateSampler with maxAnisotropy " + std::to_string(anisotropy) + " failed");
        }
    }
    SamplerDesc lod{};
    lod.minLod = 1.0f;
    lod.maxLod = 3.0f;
    if (!device.CreateSampler(lod)) {
        return Fail("CreateSampler with a LOD range failed");
    }

    const float nan = std::numeric_limits<float>::quiet_NaN();
    SamplerDesc bad{};
    bad.maxLod = -1.0f;
    if (device.CreateSampler(bad)) {
        return Fail("CreateSampler with maxLod < minLod unexpectedly succeeded");
    }
    bad = {};
    bad.minLod = -0.5f;
    if (device.CreateSampler(bad)) {
        return Fail("CreateSampler with a negative minLod unexpectedly succeeded");
    }
    bad = {};
    bad.maxAnisotropy = nan;
    if (device.CreateSampler(bad)) {
        return Fail("CreateSampler with a NaN anisotropy unexpectedly succeeded");
    }

    renderer::Sampler moved = std::move(keep.back());
    if (keep.back().IsValid() || !moved.IsValid()) {
        return Fail("moving a Sampler left the source valid or the target invalid");
    }
    return true;
}

bool TestMisuse(renderer::RenderDevice& device)
{
    const auto expectError = [](const auto& result, const char* what, const char* detailContains) {
        if (result) {
            return Fail(std::string(what) + " unexpectedly succeeded");
        }
        if (detailContains != nullptr && result.error().detail.find(detailContains) == std::string::npos) {
            return Fail(
                std::string(what) + ": error '" + result.error().detail + "' does not mention '" + detailContains + "'"
            );
        }
        return true;
    };

    // --- CreateImage ---
    if (!expectError(
            MakeImage(device, 0, 8, 1, ImageFormat::Rgba8Unorm, kTexture), "CreateImage with width 0", "at least 1"
        ) ||
        !expectError(
            MakeImage(device, 8, 0, 1, ImageFormat::Rgba8Unorm, kTexture), "CreateImage with height 0", "at least 1"
        ) ||
        !expectError(
            MakeImage(device, 8, 8, 1, ImageFormat::Rgba8Unorm, ImageUsage{}), "CreateImage without usage", "usage"
        ) ||
        !expectError(
            MakeImage(device, 8, 8, 5, ImageFormat::Rgba8Unorm, kTexture),
            "CreateImage with too many mip levels",
            "at most 4"
        ) ||
        !expectError(
            MakeImage(device, 1u << 30, 1u << 30, 1, ImageFormat::Rgba8Unorm, kTexture),
            "CreateImage far beyond the device limit",
            "supports at most"
        )) {
        return false;
    }

    auto tex = MakeImage(device, 8, 8, 1, ImageFormat::Rgba8Unorm, kTexture);
    auto sampledOnly = MakeImage(device, 8, 8, 1, ImageFormat::Rgba8Unorm, ImageUsage::Sampled);
    auto srcOnly = MakeImage(device, 8, 8, 1, ImageFormat::Rgba8Unorm, ImageUsage::TransferSrc);
    auto dstOnly = MakeImage(device, 8, 8, 2, ImageFormat::Rgba8Unorm, ImageUsage::TransferDst);
    if (!tex || !sampledOnly || !srcOnly || !dstOnly) {
        return Fail("CreateImage for the misuse tests failed");
    }
    const auto data = Pattern(tex->GetMipSizeBytes(0), 5);

    // --- UploadImage ---
    if (!expectError(
            device.UploadImage(*sampledOnly, data.data(), data.size()), "UploadImage without TransferDst", "TransferDst"
        ) ||
        !expectError(
            device.UploadImage(*tex, data.data(), data.size() - 1), "UploadImage with a short buffer", "size"
        ) ||
        !expectError(
            device.UploadImage(*tex, data.data(), data.size() + 4), "UploadImage with a long buffer", "size"
        ) ||
        !expectError(device.UploadImage(*tex, nullptr, data.size()), "UploadImage with null data", nullptr) ||
        !expectError(
            device.UploadImage(*tex, data.data(), data.size(), 1), "UploadImage past the last mip level", "out of range"
        ) ||
        !expectError(
            device.UploadImage(Image{}, data.data(), data.size()), "UploadImage to an empty Image", "valid Image"
        )) {
        return false;
    }
    // The second level of a 2-level 8x8 image is 4x4: 64 bytes, not 256.
    if (!expectError(
            device.UploadImage(*dstOnly, data.data(), data.size(), 1),
            "UploadImage of level 0's bytes into level 1",
            "size"
        )) {
        return false;
    }

    // --- CopyImageToBuffer ---
    auto readback = MakeReadbackBuffer(device, 256);
    BufferDesc noTransfer{};
    noTransfer.size = 256;
    noTransfer.usage = BufferUsage::VertexBuffer;
    noTransfer.memoryUsage = BufferMemoryUsage::CpuToGpu;
    auto plainBuffer = device.CreateBuffer(noTransfer);
    if (!readback || !plainBuffer) {
        return Fail("CreateBuffer for the readback misuse tests failed");
    }
    if (!expectError(
            device.CopyImageToBuffer(*dstOnly, *readback, 0), "CopyImageToBuffer without TransferSrc", "TransferSrc"
        ) ||
        !expectError(
            device.CopyImageToBuffer(*tex, *plainBuffer, 0),
            "CopyImageToBuffer into a buffer without TransferDst",
            "TransferDst"
        ) ||
        !expectError(
            device.CopyImageToBuffer(*tex, *readback, 1), "CopyImageToBuffer past the last mip level", "out of range"
        ) ||
        !expectError(
            device.CopyImageToBuffer(*tex, *readback, 0, 4),
            "CopyImageToBuffer where the level does not fit",
            "does not fit"
        ) ||
        !expectError(
            device.CopyImageToBuffer(*tex, *readback, 0, 2),
            "CopyImageToBuffer with a misaligned offset",
            "multiple of 4"
        ) ||
        !expectError(
            device.CopyImageToBuffer(Image{}, *readback, 0), "CopyImageToBuffer from an empty Image", "valid Image"
        ) ||
        !expectError(
            device.CopyImageToBuffer(*tex, Buffer{}, 0), "CopyImageToBuffer into an empty Buffer", "valid Buffer"
        )) {
        return false;
    }
    // An offset that is aligned and fits works (and the bytes land there): the level is 256 bytes,
    // so the buffer needs 64 + 256.
    auto roomy = MakeReadbackBuffer(device, 512);
    if (!roomy) {
        return Fail("CreateBuffer (512 bytes)", roomy.error());
    }
    if (!device.UploadImage(*tex, data.data(), data.size()) || !device.CopyImageToBuffer(*tex, *roomy, 0, 64)) {
        return Fail("CopyImageToBuffer at an aligned offset failed");
    }
    std::vector<std::byte> back(512);
    if (!roomy->Read(back.data(), back.size()) || std::memcmp(back.data() + 64, data.data(), data.size()) != 0) {
        return Fail("CopyImageToBuffer at an offset wrote to the wrong place");
    }

    // --- GenerateMips ---
    auto mipsNoSrc = MakeImage(device, 8, 8, 0, ImageFormat::Rgba8Unorm, ImageUsage::Sampled | ImageUsage::TransferDst);
    auto mipsNoDst = MakeImage(device, 8, 8, 0, ImageFormat::Rgba8Unorm, ImageUsage::Sampled | ImageUsage::TransferSrc);
    if (!mipsNoSrc || !mipsNoDst) {
        return Fail("CreateImage for the GenerateMips misuse tests failed");
    }
    if (!expectError(device.GenerateMips(*mipsNoSrc), "GenerateMips without TransferSrc", "TransferSrc") ||
        !expectError(device.GenerateMips(*mipsNoDst), "GenerateMips without TransferDst", "TransferDst") ||
        !expectError(device.GenerateMips(Image{}), "GenerateMips of an empty Image", "valid Image")) {
        return false;
    }

    // --- an image of another device is refused before its handle is touched ---
    auto otherDevice = renderer::CreateRenderDevice(renderer::GraphicsAPI::Vulkan);
    if (!otherDevice) {
        return Fail("could not create a second device", otherDevice.error());
    }
    {
        auto foreign = MakeImage(**otherDevice, 8, 8, 1, ImageFormat::Rgba8Unorm, kTexture);
        if (!foreign) {
            return Fail("CreateImage on the second device", foreign.error());
        }
        if (!expectError(
                device.UploadImage(*foreign, data.data(), data.size()),
                "UploadImage to another device's image",
                "this device"
            ) ||
            !expectError(device.GenerateMips(*foreign), "GenerateMips of another device's image", "this device") ||
            !expectError(
                device.CopyImageToBuffer(*foreign, *readback, 0),
                "CopyImageToBuffer from another device's image",
                "this device"
            )) {
            return false;
        }
    }
    (*otherDevice)->Shutdown();
    return true;
}

bool TestDeviceLoss()
{
    auto deviceResult = renderer::CreateRenderDevice(renderer::GraphicsAPI::Vulkan);
    if (!deviceResult) {
        return Fail("CreateRenderDevice (device loss test)", deviceResult.error());
    }
    std::unique_ptr<renderer::RenderDevice> device = std::move(*deviceResult);
    bool ok = false;
    {
        auto image = MakeImage(*device, 8, 8, 0, ImageFormat::Rgba8Unorm, kTexture);
        auto buffer = MakeReadbackBuffer(*device, 256);
        if (image && buffer) {
            const auto data = Pattern(image->GetMipSizeBytes(0), 12);
            const bool worksBefore = device->UploadImage(*image, data.data(), data.size()).has_value();
            device->SimulateDeviceLossForTesting();
            const auto upload = device->UploadImage(*image, data.data(), data.size());
            const auto mips = device->GenerateMips(*image);
            const auto copy = device->CopyImageToBuffer(*image, *buffer, 0);
            const auto create = MakeImage(*device, 8, 8, 1, ImageFormat::Rgba8Unorm, kTexture);
            const auto lost = [](const auto& r) {
                return !r && r.error().code == renderer::RenderErrorCode::DeviceLost;
            };
            ok = worksBefore && lost(upload) && lost(mips) && lost(copy) && lost(create);
            if (!ok) {
                Fail(
                    "after a simulated device loss UploadImage/GenerateMips/CopyImageToBuffer/CreateImage must report "
                    "DeviceLost"
                );
            }
        } else {
            Fail("CreateImage/CreateBuffer (device loss test)");
        }
    }
    device->Shutdown();
    return ok;
}

} // namespace

int main()
{
    auto deviceResult = renderer::CreateRenderDevice(renderer::GraphicsAPI::Vulkan);
    if (!deviceResult) {
        std::fprintf(stderr, "CreateRenderDevice failed: %s\n", deviceResult.error().detail.c_str());
        return 1;
    }
    std::unique_ptr<renderer::RenderDevice> device = std::move(*deviceResult);

    std::printf(
        "device: %.*s, validation %s\n",
        static_cast<int>(device->GetDeviceName().size()),
        device->GetDeviceName().data(),
        device->IsValidationEnabled() ? "ON" : "off"
    );
    if (EnvFlagSet("CV_REQUIRE_VALIDATION") && !device->IsValidationEnabled()) {
        std::fprintf(stderr, "CV_REQUIRE_VALIDATION is set but the validation layer is not running\n");
        device->Shutdown();
        return 1;
    }

    bool ok = TestFormatRoundTrips(*device) && TestLevelsAreIndependent(*device) && TestGenerateMips(*device) &&
              TestBandedUpload(*device) && TestSamplers(*device) && TestMisuse(*device);
    device->Shutdown();
    ok = ok && TestDeviceLoss();

    if (renderer::ValidationErrorCount() != 0) {
        std::fprintf(
            stderr,
            "FAIL: the validation layer reported %zu error(s)\n",
            static_cast<std::size_t>(renderer::ValidationErrorCount())
        );
        ok = false;
    }
    if (!ok) {
        return 1;
    }
    std::printf("image OK\n");
    return 0;
}
