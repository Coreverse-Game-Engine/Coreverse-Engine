#ifndef COREVERSE_RENDERER_RENDERER_TEXTUREFILE_HPP
#define COREVERSE_RENDERER_RENDERER_TEXTUREFILE_HPP

#include <cstddef>
#include <cstdint>
#include <expected>
#include <span>
#include <string>
#include <vector>

#include "renderer/Image.hpp"

namespace renderer {

/// The engine's own, deliberately tiny texture file (`.cvtex`): a fixed header followed by the raw
/// pixels of every mip level. It is the *runtime* format - what the renderer uploads without any
/// decoding - not an authoring format: a PNG/JPEG importer that writes these files belongs to the
/// asset pipeline (`asset` crate), which does not exist yet; until then tests, tools and the
/// project's `Assets/textures/` folder produce them with SerializeTextureFile().
///
/// Layout (all integers 32-bit unsigned, little-endian; 32-byte header):
///
///     offset  0  magic       "CVTX" (bytes 0x43 0x56 0x54 0x58)
///     offset  4  version     1
///     offset  8  width       1 .. kTextureFileMaxDimension
///     offset 12  height      1 .. kTextureFileMaxDimension
///     offset 16  format      1 R8Unorm, 2 Rg8Unorm, 3 Rgba8Unorm, 4 Rgba8Srgb, 5 Rgba16Float
///     offset 20  mipLevels   1 .. FullMipChainLength(width, height)
///     offset 24  flags       0 (reserved; a reader refuses anything else)
///     offset 28  reserved    0 (a reader refuses anything else)
///     offset 32  pixels      level 0, then level 1, ... - each tightly packed (no row padding), top
///                            row first, BytesPerPixel(format) per pixel, in the byte order of the
///                            format's memory layout (Rgba16Float: little-endian halves)
///
/// The file must be exactly header + all levels long: a shorter file is truncated, a longer one is
/// not a texture of the size it claims. The size is computed from the header and compared with the
/// real file size BEFORE anything is allocated, so a damaged or hostile header cannot make the
/// reader allocate more than the file it was handed.
inline constexpr std::uint32_t kTextureFileMagic = 0x58545643U; ///< "CVTX" read as a little-endian word.
inline constexpr std::uint32_t kTextureFileVersion = 1;
inline constexpr std::size_t kTextureFileHeaderSize = 32;
inline constexpr std::uint32_t kTextureFileMaxDimension = 16384;

/// Size in bytes of mip level `level` of a `width` x `height` base image in `format`, tightly packed.
[[nodiscard]] constexpr std::uint64_t
TextureLevelSizeBytes(std::uint32_t width, std::uint32_t height, ImageFormat format, std::uint32_t level) noexcept
{
    return static_cast<std::uint64_t>(MipDimension(width, level)) * MipDimension(height, level) * BytesPerPixel(format);
}

/// Size in bytes of the first `mipLevels` levels of such an image, all together.
[[nodiscard]] constexpr std::uint64_t
TexturePixelBytes(std::uint32_t width, std::uint32_t height, ImageFormat format, std::uint32_t mipLevels) noexcept
{
    std::uint64_t total = 0;
    for (std::uint32_t level = 0; level < mipLevels; ++level) {
        total += TextureLevelSizeBytes(width, height, format, level);
    }
    return total;
}

/// A decoded texture file: the header's fields plus the pixels of every stored level.
struct TextureData {
    std::uint32_t width = 0;
    std::uint32_t height = 0;
    ImageFormat format = ImageFormat::Rgba8Unorm;
    /// How many levels `pixels` holds (1 for a texture without stored mips).
    std::uint32_t mipLevels = 1;
    /// All stored levels, level 0 first, each tightly packed.
    std::vector<std::byte> pixels;

    /// Bytes of stored level `level`; 0 for a level that is not stored.
    [[nodiscard]] std::size_t LevelSizeBytes(std::uint32_t level) const noexcept
    {
        return level < mipLevels ? static_cast<std::size_t>(TextureLevelSizeBytes(width, height, format, level)) : 0;
    }

    /// Byte offset of stored level `level` inside `pixels`.
    [[nodiscard]] std::size_t LevelOffset(std::uint32_t level) const noexcept
    {
        return static_cast<std::size_t>(
            TexturePixelBytes(width, height, format, level < mipLevels ? level : mipLevels)
        );
    }

    /// The bytes of stored level `level` (empty for a level that is not stored or not backed by `pixels`).
    [[nodiscard]] std::span<const std::byte> Level(std::uint32_t level) const noexcept
    {
        const std::size_t size = LevelSizeBytes(level);
        const std::size_t offset = LevelOffset(level);
        if (size == 0 || offset + size > pixels.size()) {
            return {};
        }
        return std::span<const std::byte>(pixels).subspan(offset, size);
    }
};

/// Decodes a `.cvtex` file. The error says what is wrong ("no CVTX magic", "truncated: 100 of 1056
/// bytes", ...); nothing is allocated before the header has been validated against the file size.
[[nodiscard]] std::expected<TextureData, std::string> ParseTextureFile(std::span<const std::byte> bytes);

/// Encodes `texture` as a `.cvtex` file. Fails when the header fields are out of range or `pixels`
/// is not exactly the size they imply - the same rules ParseTextureFile() applies, so everything
/// this returns parses back.
[[nodiscard]] std::expected<std::vector<std::byte>, std::string> SerializeTextureFile(const TextureData& texture);

} // namespace renderer

#endif // COREVERSE_RENDERER_RENDERER_TEXTUREFILE_HPP
