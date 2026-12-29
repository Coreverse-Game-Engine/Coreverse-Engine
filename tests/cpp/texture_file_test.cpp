// Renderer M7 proof, part 1 - the `.cvtex` texture file (renderer/TextureFile.hpp) and the built-in
// checker texture. Pure CPU: no device, no window, no VFS.
//
//   * every ImageFormat round-trips through SerializeTextureFile() / ParseTextureFile(), with one level
//     and with a full mip chain, and the bytes of the header are exactly the documented layout;
//   * every way a file can be wrong is refused with a message that says what (too small, wrong magic,
//     other version, unknown format, reserved fields, sizes and level counts out of range, truncated,
//     too long);
//   * a header that LIES about a huge size is refused from the real file size - nothing is allocated for
//     what it claims;
//   * every prefix of a valid file is refused, and flipping any single byte of the header either gives an
//     error or a texture that is still consistent (size matches its description) - never a crash;
//   * SerializeTextureFile() refuses data that does not match the description, so everything it writes
//     parses back;
//   * the built-in checker texture is what its header comment says.

#include <array>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <gtest/gtest.h>
#include <string>
#include <vector>

#include "renderer/BuiltinTextures.hpp"
#include "renderer/TextureFile.hpp"

namespace {

using renderer::ImageFormat;
using renderer::TextureData;

bool Fail(const std::string& what)
{
    ADD_FAILURE() << what;
    return false;
}

std::uint32_t ReadWord(const std::vector<std::byte>& bytes, std::size_t offset)
{
    return static_cast<std::uint32_t>(bytes[offset]) | (static_cast<std::uint32_t>(bytes[offset + 1]) << 8U) |
           (static_cast<std::uint32_t>(bytes[offset + 2]) << 16U) |
           (static_cast<std::uint32_t>(bytes[offset + 3]) << 24U);
}

void WriteWord(std::vector<std::byte>& bytes, std::size_t offset, std::uint32_t value)
{
    for (std::size_t i = 0; i < 4; ++i) {
        bytes[offset + i] = static_cast<std::byte>((value >> (8U * i)) & 0xFFU);
    }
}

/// A texture whose every byte is different from its neighbours', so a mixed-up level or offset shows.
TextureData MakeTexture(std::uint32_t width, std::uint32_t height, ImageFormat format, std::uint32_t mipLevels)
{
    TextureData texture;
    texture.width = width;
    texture.height = height;
    texture.format = format;
    texture.mipLevels = mipLevels;
    texture.pixels.resize(static_cast<std::size_t>(renderer::TexturePixelBytes(width, height, format, mipLevels)));
    for (std::size_t i = 0; i < texture.pixels.size(); ++i) {
        texture.pixels[i] = static_cast<std::byte>(((i * 31U) + 7U) & 0xFFU);
    }
    return texture;
}

bool ExpectError(const std::vector<std::byte>& bytes, const char* expectedInMessage, const std::string& label)
{
    auto parsed = renderer::ParseTextureFile(bytes);
    if (parsed) {
        return Fail(label + ": a damaged file was accepted");
    }
    if (parsed.error().find(expectedInMessage) == std::string::npos) {
        return Fail(label + ": the message '" + parsed.error() + "' does not mention '" + expectedInMessage + "'");
    }
    return true;
}

bool TestRoundTrips()
{
    struct Case {
        std::uint32_t width;
        std::uint32_t height;
        ImageFormat format;
        std::uint32_t mips;
    };
    const Case cases[] = {
        {.width = 1, .height = 1, .format = ImageFormat::Rgba8Unorm, .mips = 1},
        {.width = 5, .height = 3, .format = ImageFormat::R8Unorm, .mips = 1},
        {.width = 5, .height = 3, .format = ImageFormat::Rg8Unorm, .mips = 3},
        {.width = 16, .height = 16, .format = ImageFormat::Rgba8Srgb, .mips = 5},
        {.width = 7, .height = 13, .format = ImageFormat::Rgba16Float, .mips = renderer::FullMipChainLength(7, 13)},
        {.width = 64, .height = 1, .format = ImageFormat::Rgba8Unorm, .mips = 7},
    };
    for (const Case& c : cases) {
        const std::string label = std::to_string(c.width) + "x" + std::to_string(c.height) + " format " +
                                  std::to_string(static_cast<int>(c.format)) + " mips " + std::to_string(c.mips);
        const TextureData original = MakeTexture(c.width, c.height, c.format, c.mips);
        auto file = renderer::SerializeTextureFile(original);
        if (!file) {
            return Fail(label + ": serialize failed: " + file.error());
        }
        if (file->size() != renderer::kTextureFileHeaderSize + original.pixels.size()) {
            return Fail(label + ": the file has the wrong size");
        }
        auto parsed = renderer::ParseTextureFile(*file);
        if (!parsed) {
            return Fail(label + ": parse failed: " + parsed.error());
        }
        if (parsed->width != c.width || parsed->height != c.height || parsed->format != c.format ||
            parsed->mipLevels != c.mips || parsed->pixels != original.pixels) {
            return Fail(label + ": the parsed texture differs from the original");
        }
        // The level accessors agree with the tightly packed layout.
        std::size_t offset = 0;
        for (std::uint32_t level = 0; level < c.mips; ++level) {
            const auto bytes = parsed->Level(level);
            const std::size_t size =
                static_cast<std::size_t>(renderer::TextureLevelSizeBytes(c.width, c.height, c.format, level));
            if (bytes.size() != size || parsed->LevelOffset(level) != offset ||
                (size != 0 && bytes.data() != parsed->pixels.data() + offset)) {
                return Fail(label + ": level " + std::to_string(level) + " is not where the layout says");
            }
            offset += size;
        }
        if (!parsed->Level(c.mips).empty() || parsed->LevelSizeBytes(c.mips) != 0) {
            return Fail(label + ": a level that is not stored has bytes");
        }
    }
    return true;
}

bool TestHeaderLayout()
{
    const TextureData texture = MakeTexture(3, 2, ImageFormat::Rgba8Srgb, 2);
    auto file = renderer::SerializeTextureFile(texture);
    if (!file) {
        return Fail("serialize failed: " + file.error());
    }
    const std::vector<std::byte>& f = *file;
    if (f[0] != std::byte{'C'} || f[1] != std::byte{'V'} || f[2] != std::byte{'T'} || f[3] != std::byte{'X'}) {
        return Fail("the file does not start with the bytes C V T X");
    }
    const std::uint32_t expected[8] = {renderer::kTextureFileMagic, 1, 3, 2, 4, 2, 0, 0};
    for (std::size_t i = 0; i < 8; ++i) {
        if (ReadWord(f, i * 4) != expected[i]) {
            return Fail(
                "header word " + std::to_string(i) + " is " + std::to_string(ReadWord(f, i * 4)) + ", expected " +
                std::to_string(expected[i])
            );
        }
    }
    return true;
}

bool TestRefusals()
{
    auto good = renderer::SerializeTextureFile(MakeTexture(4, 4, ImageFormat::Rgba8Unorm, 3));
    if (!good) {
        return Fail("serialize failed: " + good.error());
    }

    if (!ExpectError({}, "too small", "empty file") ||
        !ExpectError(std::vector<std::byte>(good->begin(), good->begin() + 31), "too small", "31 bytes")) {
        return false;
    }

    auto bad = *good;
    bad[0] = std::byte{'X'};
    if (!ExpectError(bad, "magic", "wrong magic")) {
        return false;
    }

    bad = *good;
    WriteWord(bad, 4, 2);
    if (!ExpectError(bad, "version", "version 2")) {
        return false;
    }

    for (const std::uint32_t code : {0U, 6U, 0xFFFFFFFFU}) {
        bad = *good;
        WriteWord(bad, 16, code);
        if (!ExpectError(bad, "format", "format code " + std::to_string(code))) {
            return false;
        }
    }

    bad = *good;
    WriteWord(bad, 24, 1);
    if (!ExpectError(bad, "reserved", "flags")) {
        return false;
    }
    bad = *good;
    WriteWord(bad, 28, 1);
    if (!ExpectError(bad, "reserved", "reserved word")) {
        return false;
    }

    for (const std::uint32_t size : {0U, renderer::kTextureFileMaxDimension + 1U, 0xFFFFFFFFU}) {
        bad = *good;
        WriteWord(bad, 8, size);
        if (!ExpectError(bad, "outside", "width " + std::to_string(size))) {
            return false;
        }
        bad = *good;
        WriteWord(bad, 12, size);
        if (!ExpectError(bad, "outside", "height " + std::to_string(size))) {
            return false;
        }
    }

    for (const std::uint32_t levels : {0U, 4U, 100U}) { // a 4x4 texture has 3 levels at most
        bad = *good;
        WriteWord(bad, 20, levels);
        if (!ExpectError(bad, "mip level count", "levels " + std::to_string(levels))) {
            return false;
        }
    }

    bad = *good;
    bad.pop_back();
    if (!ExpectError(bad, "truncated", "one byte short")) {
        return false;
    }
    bad = *good;
    bad.push_back(std::byte{0});
    if (!ExpectError(bad, "too long", "one byte too many")) {
        return false;
    }

    // A header claiming the biggest possible texture, on a file that is a header and 16 bytes: refused
    // by comparing sizes, before anything is allocated for the claimed ~2 GiB.
    bad.assign(renderer::kTextureFileHeaderSize + 16, std::byte{0});
    WriteWord(bad, 0, renderer::kTextureFileMagic);
    WriteWord(bad, 4, 1);
    WriteWord(bad, 8, renderer::kTextureFileMaxDimension);
    WriteWord(bad, 12, renderer::kTextureFileMaxDimension);
    WriteWord(bad, 16, 5); // Rgba16Float: 8 bytes per pixel
    WriteWord(bad, 20, 1);
    if (!ExpectError(bad, "truncated", "a header that lies about a 2 GiB texture")) {
        return false;
    }
    return true;
}

bool TestDamage()
{
    auto good = renderer::SerializeTextureFile(MakeTexture(6, 5, ImageFormat::Rg8Unorm, 3));
    if (!good) {
        return Fail("serialize failed: " + good.error());
    }

    // Every proper prefix is refused (a cut file is never a smaller texture).
    for (std::size_t length = 0; length < good->size(); ++length) {
        const std::vector<std::byte> prefix(good->begin(), good->begin() + static_cast<std::ptrdiff_t>(length));
        if (renderer::ParseTextureFile(prefix)) {
            return Fail("a file cut to " + std::to_string(length) + " bytes was accepted");
        }
    }

    // Flip every bit of every header byte: an error, or a texture whose data is consistent with it.
    for (std::size_t byte = 0; byte < renderer::kTextureFileHeaderSize; ++byte) {
        for (unsigned bit = 0; bit < 8; ++bit) {
            auto damaged = *good;
            damaged[byte] = damaged[byte] ^ static_cast<std::byte>(1U << bit);
            auto parsed = renderer::ParseTextureFile(damaged);
            if (parsed &&
                parsed->pixels.size() !=
                    renderer::TexturePixelBytes(parsed->width, parsed->height, parsed->format, parsed->mipLevels)) {
                return Fail(
                    "flipping bit " + std::to_string(bit) + " of header byte " + std::to_string(byte) +
                    " gave an inconsistent texture"
                );
            }
        }
    }
    return true;
}

bool TestSerializeRefusals()
{
    TextureData texture = MakeTexture(4, 4, ImageFormat::Rgba8Unorm, 1);
    texture.pixels.pop_back();
    if (renderer::SerializeTextureFile(texture)) {
        return Fail("serialize accepted pixel data that is one byte short");
    }
    texture = MakeTexture(4, 4, ImageFormat::Rgba8Unorm, 1);
    texture.pixels.push_back(std::byte{0});
    if (renderer::SerializeTextureFile(texture)) {
        return Fail("serialize accepted pixel data that is one byte too long");
    }
    texture = MakeTexture(4, 4, ImageFormat::Rgba8Unorm, 1);
    texture.mipLevels = 4; // 4x4 has 3 levels at most
    if (renderer::SerializeTextureFile(texture)) {
        return Fail("serialize accepted a level count above the full chain");
    }
    texture = MakeTexture(4, 4, ImageFormat::Rgba8Unorm, 1);
    texture.width = 0;
    if (renderer::SerializeTextureFile(texture)) {
        return Fail("serialize accepted a width of 0");
    }
    texture.width = renderer::kTextureFileMaxDimension + 1;
    if (renderer::SerializeTextureFile(texture)) {
        return Fail("serialize accepted a width above the maximum");
    }
    return true;
}

bool TestBuiltinChecker()
{
    if (renderer::MakeBuiltinTexture("no_such_texture") || renderer::MakeBuiltinTexture("")) {
        return Fail("a built-in texture exists under a name that is not one");
    }
    const auto checker = renderer::MakeBuiltinTexture(renderer::kCheckerTextureName);
    if (!checker) {
        return Fail("there is no built-in checker texture");
    }
    if (checker->width != renderer::kCheckerTextureSize || checker->height != renderer::kCheckerTextureSize ||
        checker->format != ImageFormat::Rgba8Srgb || checker->mipLevels != 1 ||
        checker->pixels.size() !=
            static_cast<std::size_t>(renderer::kCheckerTextureSize) * renderer::kCheckerTextureSize * 4) {
        return Fail("the built-in checker has the wrong size, format or level count");
    }
    const auto texel = [&](std::uint32_t x, std::uint32_t y) {
        const std::size_t i = ((static_cast<std::size_t>(y) * checker->width) + x) * 4;
        return std::array<int, 4>{
            static_cast<int>(checker->pixels[i]),
            static_cast<int>(checker->pixels[i + 1]),
            static_cast<int>(checker->pixels[i + 2]),
            static_cast<int>(checker->pixels[i + 3]),
        };
    };
    const std::array<int, 4> marker{220, 50, 50, 255};
    const std::array<int, 4> light{220, 220, 220, 255};
    const std::array<int, 4> dark{70, 80, 110, 255};
    const std::uint32_t tile = renderer::kCheckerTileSize;
    if (texel(0, 0) != marker || texel(tile - 1, tile - 1) != marker) {
        return Fail("the top-left tile of the checker is not the red marker");
    }
    if (texel(tile, 0) != dark || texel(0, tile) != dark || texel(tile, tile) != light || texel(2 * tile, 0) != light) {
        return Fail("the tiles of the checker do not alternate");
    }
    // It survives the file format, so it can be written out as a project asset.
    auto file = renderer::SerializeTextureFile(*checker);
    if (!file || !renderer::ParseTextureFile(*file)) {
        return Fail("the built-in checker does not round-trip through the file format");
    }
    return true;
}

} // namespace

TEST(TextureFile, RoundTrips)
{
    EXPECT_TRUE(TestRoundTrips());
}

TEST(TextureFile, HeaderLayout)
{
    EXPECT_TRUE(TestHeaderLayout());
}

TEST(TextureFile, Refusals)
{
    EXPECT_TRUE(TestRefusals());
}

TEST(TextureFile, Damage)
{
    EXPECT_TRUE(TestDamage());
}

TEST(TextureFile, SerializeRefusals)
{
    EXPECT_TRUE(TestSerializeRefusals());
}

TEST(TextureFile, BuiltinChecker)
{
    EXPECT_TRUE(TestBuiltinChecker());
}
