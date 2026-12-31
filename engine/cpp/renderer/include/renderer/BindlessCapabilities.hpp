#ifndef COREVERSE_RENDERER_RENDERER_BINDLESSCAPABILITIES_HPP
#define COREVERSE_RENDERER_RENDERER_BINDLESSCAPABILITIES_HPP

#include <cstdint>

namespace renderer {

/// What a device can do for bindless ("descriptor indexing") rendering: one big descriptor set of
/// textures and samplers that shaders index with a plain integer, filled after the set was bound.
/// RenderDevice::GetBindlessCapabilities() reports it; BindlessTable needs `supported`.
///
/// `supported` means the device offers - and the renderer enabled - every one of:
///  * runtime descriptor arrays (`Texture2D textures[]` in a shader),
///  * non-uniform indexing of sampled image arrays (neighbouring pixels may read different indices),
///  * update-after-bind for sampled images and samplers (descriptors may be rewritten while the set
///    is bound and in use by earlier frames),
///  * partially bound descriptor arrays (slots nobody wrote may stay empty),
///  * update-unused-while-pending (the unused slots of a set may be rewritten while it is in use),
/// and that its update-after-bind limits allow tables of at least kMinBindlessTextures textures and
/// kMinBindlessSamplers samplers. Vulkan 1.2 devices usually have all of this (MoltenVK and software
/// rasterizers often do not); nothing else in the renderer depends on it.
struct BindlessCapabilities {
    bool supported = false;
    /// Largest texture table the device can host (0 when not supported).
    std::uint32_t maxTextures = 0;
    /// Largest sampler table the device can host (0 when not supported).
    std::uint32_t maxSamplers = 0;
};

/// A device reporting `supported` hosts at least this many textures / samplers in one table.
inline constexpr std::uint32_t kMinBindlessTextures = 1024;
inline constexpr std::uint32_t kMinBindlessSamplers = 16;

} // namespace renderer

#endif // COREVERSE_RENDERER_RENDERER_BINDLESSCAPABILITIES_HPP
