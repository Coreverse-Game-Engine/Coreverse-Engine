#ifndef COREVERSE_RENDERER_RENDERER_BUILTINMESHES_HPP
#define COREVERSE_RENDERER_RENDERER_BUILTINMESHES_HPP

#include <cstdint>

#include "renderer/BuiltinShaders.hpp"

namespace renderer {

/// A cube spanning [-1, 1] on every axis, one color per corner, for the colored mesh shaders
/// (ColoredVertex). Triangles are counter-clockwise seen from outside in a right-handed, Y-up
/// space - what CullMode::Back expects. Used by the editor viewport and the graphics pass test.
inline constexpr ColoredVertex kCubeVertices[] = {
    {.position = {-1.0F, -1.0F, -1.0F}, .color = {0.1F, 0.1F, 0.1F}},
    {.position = {1.0F, -1.0F, -1.0F}, .color = {1.0F, 0.2F, 0.2F}},
    {.position = {1.0F, 1.0F, -1.0F}, .color = {1.0F, 1.0F, 0.2F}},
    {.position = {-1.0F, 1.0F, -1.0F}, .color = {0.2F, 1.0F, 0.2F}},
    {.position = {-1.0F, -1.0F, 1.0F}, .color = {0.2F, 0.2F, 1.0F}},
    {.position = {1.0F, -1.0F, 1.0F}, .color = {1.0F, 0.2F, 1.0F}},
    {.position = {1.0F, 1.0F, 1.0F}, .color = {1.0F, 1.0F, 1.0F}},
    {.position = {-1.0F, 1.0F, 1.0F}, .color = {0.2F, 1.0F, 1.0F}},
};

/// 12 triangles, 16-bit indices (IndexType::U16).
inline constexpr std::uint16_t kCubeIndices[] = {
    4, 5, 6, 4, 6, 7, // +Z
    1, 0, 3, 1, 3, 2, // -Z
    1, 2, 6, 1, 6, 5, // +X
    0, 4, 7, 0, 7, 3, // -X
    7, 6, 2, 7, 2, 3, // +Y
    0, 1, 5, 0, 5, 4, // -Y
};

/// A cube spanning [-1, 1] with its own four vertices per face (24 in all), so each face carries the
/// UVs (0,0) .. (1,1) of the whole texture, for the textured mesh shader (TexturedVertex). Within a
/// face u grows towards +X / the face's right and v grows downwards, as seen from outside with +Y up
/// (texture row 0 is the top of the picture); the +Z face is the one the graphics tests look at.
/// Triangles are counter-clockwise seen from outside, like kCubeVertices.
inline constexpr TexturedVertex kTexturedCubeVertices[] = {
    // +Z (front): left -X, right +X
    {.position = {-1.0F, -1.0F, 1.0F}, .uv = {0.0F, 1.0F}},
    {.position = {1.0F, -1.0F, 1.0F}, .uv = {1.0F, 1.0F}},
    {.position = {1.0F, 1.0F, 1.0F}, .uv = {1.0F, 0.0F}},
    {.position = {-1.0F, 1.0F, 1.0F}, .uv = {0.0F, 0.0F}},
    // -Z (back): left +X, right -X
    {.position = {1.0F, -1.0F, -1.0F}, .uv = {0.0F, 1.0F}},
    {.position = {-1.0F, -1.0F, -1.0F}, .uv = {1.0F, 1.0F}},
    {.position = {-1.0F, 1.0F, -1.0F}, .uv = {1.0F, 0.0F}},
    {.position = {1.0F, 1.0F, -1.0F}, .uv = {0.0F, 0.0F}},
    // +X (right): left +Z, right -Z
    {.position = {1.0F, -1.0F, 1.0F}, .uv = {0.0F, 1.0F}},
    {.position = {1.0F, -1.0F, -1.0F}, .uv = {1.0F, 1.0F}},
    {.position = {1.0F, 1.0F, -1.0F}, .uv = {1.0F, 0.0F}},
    {.position = {1.0F, 1.0F, 1.0F}, .uv = {0.0F, 0.0F}},
    // -X (left): left -Z, right +Z
    {.position = {-1.0F, -1.0F, -1.0F}, .uv = {0.0F, 1.0F}},
    {.position = {-1.0F, -1.0F, 1.0F}, .uv = {1.0F, 1.0F}},
    {.position = {-1.0F, 1.0F, 1.0F}, .uv = {1.0F, 0.0F}},
    {.position = {-1.0F, 1.0F, -1.0F}, .uv = {0.0F, 0.0F}},
    // +Y (top): left -X, right +X, picture top towards -Z
    {.position = {-1.0F, 1.0F, 1.0F}, .uv = {0.0F, 1.0F}},
    {.position = {1.0F, 1.0F, 1.0F}, .uv = {1.0F, 1.0F}},
    {.position = {1.0F, 1.0F, -1.0F}, .uv = {1.0F, 0.0F}},
    {.position = {-1.0F, 1.0F, -1.0F}, .uv = {0.0F, 0.0F}},
    // -Y (bottom): left -X, right +X, picture top towards +Z
    {.position = {-1.0F, -1.0F, -1.0F}, .uv = {0.0F, 1.0F}},
    {.position = {1.0F, -1.0F, -1.0F}, .uv = {1.0F, 1.0F}},
    {.position = {1.0F, -1.0F, 1.0F}, .uv = {1.0F, 0.0F}},
    {.position = {-1.0F, -1.0F, 1.0F}, .uv = {0.0F, 0.0F}},
};

/// 12 triangles, 16-bit indices (IndexType::U16): two per face, four vertices per face.
inline constexpr std::uint16_t kTexturedCubeIndices[] = {
    0,  1,  2,  0,  2,  3,  // +Z
    4,  5,  6,  4,  6,  7,  // -Z
    8,  9,  10, 8,  10, 11, // +X
    12, 13, 14, 12, 14, 15, // -X
    16, 17, 18, 16, 18, 19, // +Y
    20, 21, 22, 20, 22, 23, // -Y
};

} // namespace renderer

#endif // COREVERSE_RENDERER_RENDERER_BUILTINMESHES_HPP
