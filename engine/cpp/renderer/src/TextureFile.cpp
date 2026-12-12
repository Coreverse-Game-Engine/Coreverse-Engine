#include "renderer/TextureFile.hpp"

#include <algorithm>
#include <array>
#include <utility>

namespace renderer {

namespace {

/// The file's format codes. Spelled out instead of casting ImageFormat so reordering that enum can
/// never change what is in files that already exist.
constexpr std::uint32_t kCodeR8Unorm = 1;
constexpr std::uint32_t kCodeRg8Unorm = 2;
constexpr std::uint32_t kCodeRgba8Unorm = 3;
constexpr std::uint32_t kCodeRgba8Srgb = 4;
constexpr std::uint32_t kCodeRgba16Float = 5;

std::uint32_t ToCode(ImageFormat format) noexcept
{
    switch (format) {
        case ImageFormat::R8Unorm:
            return kCodeR8Unorm;
        case ImageFormat::Rg8Unorm:
            return kCodeRg8Unorm;
        case ImageFormat::Rgba8Unorm:
            return kCodeRgba8Unorm;
        case ImageFormat::Rgba8Srgb:
            return kCodeRgba8Srgb;
        case ImageFormat::Rgba16Float:
            return kCodeRgba16Float;
    }
    return 0;
}

bool FromCode(std::uint32_t code, ImageFormat& format) noexcept
{
    switch (code) {
        case kCodeR8Unorm:
            format = ImageFormat::R8Unorm;
            return true;
        case kCodeRg8Unorm:
            format = ImageFormat::Rg8Unorm;
            return true;
        case kCodeRgba8Unorm:
            format = ImageFormat::Rgba8Unorm;
            return true;
        case kCodeRgba8Srgb:
            format = ImageFormat::Rgba8Srgb;
            return true;
        case kCodeRgba16Float:
            format = ImageFormat::Rgba16Float;
            return true;
        default:
            return false;
    }
}

std::uint32_t ReadU32(std::span<const std::byte> bytes, std::size_t offset) noexcept
{
    return static_cast<std::uint32_t>(bytes[offset]) | (static_cast<std::uint32_t>(bytes[offset + 1]) << 8U) |
           (static_cast<std::uint32_t>(bytes[offset + 2]) << 16U) |
           (static_cast<std::uint32_t>(bytes[offset + 3]) << 24U);
}

void WriteU32(std::vector<std::byte>& out, std::uint32_t value)
{
    out.push_back(static_cast<std::byte>(value & 0xFFU));
    out.push_back(static_cast<std::byte>((value >> 8U) & 0xFFU));
    out.push_back(static_cast<std::byte>((value >> 16U) & 0xFFU));
    out.push_back(static_cast<std::byte>((value >> 24U) & 0xFFU));
}

/// The checks the header's fields must pass, for reading and writing alike.
std::expected<void, std::string> CheckFields(std::uint32_t width, std::uint32_t height, std::uint32_t mipLevels)
{
    if (width == 0 || height == 0 || width > kTextureFileMaxDimension || height > kTextureFileMaxDimension) {
        return std::unexpected(
            "size " + std::to_string(width) + "x" + std::to_string(height) + " is outside 1.." +
            std::to_string(kTextureFileMaxDimension)
        );
    }
    const std::uint32_t fullChain = FullMipChainLength(width, height);
    if (mipLevels == 0 || mipLevels > fullChain) {
        return std::unexpected(
            "mip level count " + std::to_string(mipLevels) + " is outside 1.." + std::to_string(fullChain) + " for a " +
            std::to_string(width) + "x" + std::to_string(height) + " texture"
        );
    }
    return {};
}

} // namespace

std::expected<TextureData, std::string> ParseTextureFile(std::span<const std::byte> bytes)
{
    if (bytes.size() < kTextureFileHeaderSize) {
        return std::unexpected(
            "too small to be a texture file (" + std::to_string(bytes.size()) + " bytes, the header alone is " +
            std::to_string(kTextureFileHeaderSize) + ")"
        );
    }
    if (ReadU32(bytes, 0) != kTextureFileMagic) {
        return std::unexpected("no CVTX magic number (not a .cvtex texture file)");
    }
    if (const std::uint32_t version = ReadU32(bytes, 4); version != kTextureFileVersion) {
        return std::unexpected(
            "unsupported texture file version " + std::to_string(version) + " (this reader understands " +
            std::to_string(kTextureFileVersion) + ")"
        );
    }

    TextureData texture;
    texture.width = ReadU32(bytes, 8);
    texture.height = ReadU32(bytes, 12);
    const std::uint32_t formatCode = ReadU32(bytes, 16);
    texture.mipLevels = ReadU32(bytes, 20);
    if (!FromCode(formatCode, texture.format)) {
        return std::unexpected("unknown pixel format code " + std::to_string(formatCode));
    }
    if (ReadU32(bytes, 24) != 0 || ReadU32(bytes, 28) != 0) {
        return std::unexpected("reserved header fields are not zero (a file from a newer version?)");
    }
    if (auto fields = CheckFields(texture.width, texture.height, texture.mipLevels); !fields) {
        return std::unexpected(fields.error());
    }

    // The size comes from the header and is checked against the real size before any allocation.
    const std::uint64_t pixelBytes =
        TexturePixelBytes(texture.width, texture.height, texture.format, texture.mipLevels);
    const std::uint64_t expected = kTextureFileHeaderSize + pixelBytes;
    if (bytes.size() != expected) {
        return std::unexpected(
            std::string(bytes.size() < expected ? "truncated" : "too long") + ": " + std::to_string(bytes.size()) +
            " bytes, the header describes " + std::to_string(expected)
        );
    }

    const auto pixels = bytes.subspan(kTextureFileHeaderSize);
    texture.pixels.assign(pixels.begin(), pixels.end());
    return texture;
}

std::expected<std::vector<std::byte>, std::string> SerializeTextureFile(const TextureData& texture)
{
    if (auto fields = CheckFields(texture.width, texture.height, texture.mipLevels); !fields) {
        return std::unexpected(fields.error());
    }
    const std::uint64_t pixelBytes =
        TexturePixelBytes(texture.width, texture.height, texture.format, texture.mipLevels);
    if (texture.pixels.size() != pixelBytes) {
        return std::unexpected(
            "pixel data is " + std::to_string(texture.pixels.size()) + " bytes, a " + std::to_string(texture.width) +
            "x" + std::to_string(texture.height) + " texture with " + std::to_string(texture.mipLevels) +
            " level(s) needs " + std::to_string(pixelBytes)
        );
    }

    std::vector<std::byte> out;
    out.reserve(kTextureFileHeaderSize + texture.pixels.size());
    WriteU32(out, kTextureFileMagic);
    WriteU32(out, kTextureFileVersion);
    WriteU32(out, texture.width);
    WriteU32(out, texture.height);
    WriteU32(out, ToCode(texture.format));
    WriteU32(out, texture.mipLevels);
    WriteU32(out, 0); // flags
    WriteU32(out, 0); // reserved
    out.insert(out.end(), texture.pixels.begin(), texture.pixels.end());
    return out;
}

} // namespace renderer
