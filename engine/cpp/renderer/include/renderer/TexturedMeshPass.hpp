#ifndef COREVERSE_RENDERER_RENDERER_TEXTUREDMESHPASS_HPP
#define COREVERSE_RENDERER_RENDERER_TEXTUREDMESHPASS_HPP

#include <cstdint>
#include <expected>
#include <memory>
#include <string>
#include <string_view>
#include <vector>

#include "renderer/BindlessTable.hpp"
#include "renderer/BuiltinTextures.hpp"
#include "renderer/FrameSync.hpp"
#include "renderer/RenderError.hpp"
#include "renderer/ShaderLoader.hpp"
#include "renderer/TextureLoader.hpp"

namespace renderer {

class RenderDevice;
class Swapchain;

namespace detail {
struct TexturedMeshPassImpl;
} // namespace detail

/// What TexturedMeshPass::Create() needs to know beyond the device and the swapchain.
struct TexturedMeshPassDesc {
    /// Reads `shaders/<name>.spv` and `shaders/<name>.reflection.json` (renderer_vfs::MakeVfsShaderReader()
    /// in the editor and the runtime). Empty: only the built-in shaders are used.
    ShaderBinaryReader shaderReader;
    /// Reads `textures/<name>.cvtex` (renderer_vfs::MakeVfsTextureReader()). Empty: only built-in textures.
    TextureBinaryReader textureReader;
    /// The albedo texture: `textures/<textureName>.cvtex`, else the built-in texture of that name.
    std::string textureName{kCheckerTextureName};
    TextureLoadOptions textureOptions;
    /// The frame-in-flight count of the FrameSync that will drive the pass (FrameSync::GetFramesInFlight()):
    /// it sizes the uniform ring and the delay before a bindless slot is reused.
    std::uint32_t framesInFlight = 2;
    /// Take the bindless path when the device supports it (RenderDevice::GetBindlessCapabilities()). False
    /// forces the bound path - for a host that wants it (and for tests); the picture is the same.
    bool allowBindless = true;
    /// Slots of the bindless texture table (clamped to what the device offers). The pass registers one
    /// texture, so the default is small; a host that shares the table with more materials raises it.
    std::uint32_t bindlessTextureCapacity = 1024;
};

/// The per-draw data of TexturedMeshPass::Record(). Matrices are column-major (the layout of
/// cv_math::Mat4::data(), which is what the shaders read): `model` goes to the push constants,
/// `viewProjection` and `tint` into the frame's uniform block.
struct TexturedMeshDraw {
    float model[16] = {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1};
    float viewProjection[16] = {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1};
    float tint[4] = {1.0F, 1.0F, 1.0F, 1.0F};
};

/// The renderer's end-to-end textured mesh: a textured cube drawn with the built-in "textured mesh"
/// Slang shader through everything milestones M1-M6 built - ShaderLoader (a file from the VFS, else the
/// built-in shader), reflection-built descriptor layouts, TextureLoader (a `.cvtex` from the VFS, else
/// the built-in checker), staged GpuOnly vertex/index buffers, a ParameterBlock material, the per-frame
/// uniform ring and, when the device allows it, the bindless texture table. It is the one piece the
/// editor's viewport and the runtime both draw with, so there is a single implementation of "set up the
/// descriptors, pick the path, record the draw" (milestone M7).
///
/// Which path draws is decided at Create() and never changes afterwards:
///  * bindless - RenderDevice::GetBindlessCapabilities().supported (and TexturedMeshPassDesc::allowBindless):
///    the shader `textured_mesh_bindless`; the material block holds two indices into the BindlessTable;
///  * bound    - everything else: the shader `textured_mesh`; the material block holds the texture and the
///    sampler themselves.
/// Both come from the same shading code, so the picture is identical (the tests compare the two byte for
/// byte). A bindless table the device turns down after all (Unsupported) falls back to the bound path
/// inside Create() instead of failing; GetFallbackReasons() says so.
///
/// Files from the VFS are trusted only as far as they match what this pass binds: a shader whose
/// reflection lacks the frame/material blocks, whose uniform structs are laid out differently from
/// TexturedMeshFrameParams / TexturedMeshBindlessMaterial, or whose `.spv` and reflection do not come from
/// the same source is rejected and the built-in pair is used instead, with the reason in
/// GetFallbackReasons(). A broken project asset thus costs the project's look, never a crash or a device
/// error from a mismatched descriptor layout.
///
/// Lifetime: a TexturedMeshPass owns GPU objects, so it must be destroyed before the RenderDevice's
/// Shutdown() (its destructor waits for the device to go idle first, so the GPU is never still reading what
/// is being freed). It is built for the swapchain's color and depth formats; a plain resize keeps it valid,
/// a swapchain whose formats change needs a new pass. After a lost device (RenderErrorCode::DeviceLost) the
/// pass is useless like every other object of that device: destroy it with the rest and Create() a new one
/// on the new device - that is the whole recovery. Not thread-safe; one thread drives the device.
class TexturedMeshPass
{
public:
    TexturedMeshPass() noexcept;
    ~TexturedMeshPass();
    TexturedMeshPass(const TexturedMeshPass&) = delete;
    TexturedMeshPass& operator=(const TexturedMeshPass&) = delete;
    TexturedMeshPass(TexturedMeshPass&& other) noexcept;
    TexturedMeshPass& operator=(TexturedMeshPass&& other) noexcept;

    /// Builds everything: shader, layouts, pipeline, buffers, texture, sampler, material, ring. Synchronous
    /// (it uploads through the staging path) - a loading-time call. Fails with Unsupported on a device
    /// without Vulkan 1.3 dynamic rendering (the hosts then draw a clear color only), with
    /// DeviceLost/OutOfMemory when the device fails, and otherwise with InitializationFailed and a
    /// description - not for a bad *file* (that falls back, see above) but for a bad built-in or a bug.
    [[nodiscard]] static std::expected<TexturedMeshPass, RenderError>
    Create(RenderDevice& device, const Swapchain& swapchain, const TexturedMeshPassDesc& desc = {});

    [[nodiscard]] bool IsValid() const noexcept
    {
        return m_impl != nullptr;
    }

    /// Records the draw into the frame's command buffer: the frame's uniform block, the material, the
    /// pipeline, the cube. Call it exactly once per frame, after FrameSync::BeginFrame() and between
    /// CommandBuffer::BeginRendering() and EndRendering() of `frame` (the host owns the rendering scope,
    /// so it also owns the clear colors). It advances the per-frame state - the uniform ring's region and
    /// the bindless table's retirement clock - which is why "once" matters.
    [[nodiscard]] std::expected<void, RenderError>
    Record(FrameSync& frameSync, Frame& frame, const TexturedMeshDraw& draw);

    /// True when the bindless path draws (see the class comment).
    [[nodiscard]] bool IsBindless() const noexcept;

    /// The shader that was asked for: "textured_mesh_bindless" or "textured_mesh" (BuiltinShaders.hpp).
    [[nodiscard]] std::string_view GetShaderName() const noexcept;

    /// Where the shader module / its reflection / the texture actually came from. The shader and its
    /// reflection always agree (a mismatch falls back to the built-in pair for both).
    [[nodiscard]] ShaderOrigin GetShaderOrigin() const noexcept;
    [[nodiscard]] TextureOrigin GetTextureOrigin() const noexcept;

    /// Why something that was asked for was not used: one entry per fallback (an unreadable or incompatible
    /// shader, an unusable texture file, a bindless table the device refused). Empty when everything was
    /// used as asked - which is also the normal case of a host without a reader. For the host to log.
    [[nodiscard]] const std::vector<std::string>& GetFallbackReasons() const noexcept;

    /// The texture's size and level count, for diagnostics.
    [[nodiscard]] std::uint32_t GetTextureWidth() const noexcept;
    [[nodiscard]] std::uint32_t GetTextureHeight() const noexcept;
    [[nodiscard]] std::uint32_t GetTextureMipLevels() const noexcept;

    /// The bindless table of the bindless path (nullptr on the bound path) - for diagnostics and tests; the
    /// pass drives it itself.
    [[nodiscard]] const BindlessTable* GetBindlessTable() const noexcept;

private:
    std::unique_ptr<detail::TexturedMeshPassImpl> m_impl;
};

} // namespace renderer

#endif // COREVERSE_RENDERER_RENDERER_TEXTUREDMESHPASS_HPP
