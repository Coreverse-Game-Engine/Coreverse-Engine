#include "renderer/BuiltinTextures.hpp"

#include <array>
#include <cstddef>
#include <cstdint>

namespace renderer {

namespace {

constexpr std::array<std::uint8_t, 3> kLightTile = {220, 220, 220};
constexpr std::array<std::uint8_t, 3> kDarkTile = {70, 80, 110};
constexpr std::array<std::uint8_t, 3> kMarkerTile = {220, 50, 50};

TextureData MakeChecker()
{
    TextureData texture;
    texture.width = kCheckerTextureSize;
    texture.height = kCheckerTextureSize;
    texture.format = ImageFormat::Rgba8Srgb;
    texture.mipLevels = 1;
    texture.pixels.resize(static_cast<std::size_t>(kCheckerTextureSize) * kCheckerTextureSize * 4);

    for (std::uint32_t y = 0; y < kCheckerTextureSize; ++y) {
        for (std::uint32_t x = 0; x < kCheckerTextureSize; ++x) {
            const std::uint32_t tileX = x / kCheckerTileSize;
            const std::uint32_t tileY = y / kCheckerTileSize;
            const bool light = ((tileX + tileY) % 2U) == 0U;
            const auto& tile = light ? kLightTile : kDarkTile;
            const auto& color = (tileX == 0 && tileY == 0) ? kMarkerTile : tile;

            const std::size_t i = ((static_cast<std::size_t>(y) * kCheckerTextureSize) + x) * 4;
            texture.pixels[i + 0] = static_cast<std::byte>(color[0]);
            texture.pixels[i + 1] = static_cast<std::byte>(color[1]);
            texture.pixels[i + 2] = static_cast<std::byte>(color[2]);
            texture.pixels[i + 3] = static_cast<std::byte>(255);
        }
    }
    return texture;
}

} // namespace

std::optional<TextureData> MakeBuiltinTexture(std::string_view name)
{
    if (name == kCheckerTextureName) {
        return MakeChecker();
    }
    return std::nullopt;
}

} // namespace renderer
