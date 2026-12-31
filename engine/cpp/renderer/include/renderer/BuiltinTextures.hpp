#ifndef COREVERSE_RENDERER_RENDERER_BUILTINTEXTURES_HPP
#define COREVERSE_RENDERER_RENDERER_BUILTINTEXTURES_HPP

#include <optional>
#include <string_view>

#include "renderer/TextureFile.hpp"

namespace renderer {

/// The built-in "checker" texture: 64x64, sRGB, a light/dark checkerboard of 8x8-pixel tiles whose
/// top-left tile is red, so a viewer sees at a glance which way the picture is turned and whether it
/// is mirrored. It is what TextureLoader falls back to when a project has no `textures/checker.cvtex`,
/// the way ShaderLoader falls back to the built-in shaders - the cube is never left without a texture.
inline constexpr std::string_view kCheckerTextureName = "checker";

/// The built-in texture called `name` (generated, not stored: there is no data file in the library),
/// or nothing when there is none of that name. Level 0 only; the loader builds the mip chain.
[[nodiscard]] std::optional<TextureData> MakeBuiltinTexture(std::string_view name);

/// Edge length, in pixels, of one tile of the checker texture, and the texture's size.
inline constexpr std::uint32_t kCheckerTileSize = 8;
inline constexpr std::uint32_t kCheckerTextureSize = 64;

} // namespace renderer

#endif // COREVERSE_RENDERER_RENDERER_BUILTINTEXTURES_HPP
