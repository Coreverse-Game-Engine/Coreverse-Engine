#ifndef COREVERSE_RUNTIME_RENDERERBRIDGE_HPP
#define COREVERSE_RUNTIME_RENDERERBRIDGE_HPP

#include <cstdint>
#include <expected>
#include <memory>
#include <optional>
#include <string>
#include <string_view>

#include "cv-ffi/Window.hpp"
#include "renderer/FrameSync.hpp"
#include "renderer/RenderDevice.hpp"
#include "renderer/ShaderLoader.hpp"
#include "renderer/Surface.hpp"
#include "renderer/Swapchain.hpp"
#include "renderer/TextureLoader.hpp"
#include "renderer/TexturedMeshPass.hpp"

namespace runtime {

/// Converts the native window handle of a platform `SurfaceCreated` event to the
/// renderer's `NativeWindowHandle`, field by field. Fails when the handle is
/// not the kind this platform's renderer expects (an X11 or Wayland handle on
/// Linux, an HWND on Windows, ...), because handing a Vulkan surface call the
/// wrong kind of pointer would not fail gracefully.
[[nodiscard]] std::expected<renderer::NativeWindowHandle, std::string>
ToRendererHandle(const cv_ffi::window::NativeWindowHandle& handle);

/// The renderer side of the runtime: a Vulkan device, and a surface, swapchain,
/// frame synchronisation and scene for the window that currently has a surface.
///
/// What it draws (renderer milestone M7) is renderer::TexturedMeshPass - a spinning, textured cube, the same
/// code the editor's viewport draws with - over the animated background. The shader and the texture come from
/// the project's VFS when SetAssetSource() was given readers (`coreverse-runtime --project <dir>`) and from
/// the renderer's built-ins otherwise; the pass takes the bindless or the bound descriptor path depending on
/// the device. A device without dynamic rendering draws the clear color only.
///
/// The device outlives surfaces (on Android the surface goes away and comes
/// back while the application lives); the surface and everything built from it
/// - the pass included, whose pipeline is made for the swapchain's formats - are created on `SurfaceCreated`
/// and destroyed on `SurfaceLost`.
class RendererBridge
{
public:
    /// Where the scene's shader and texture files come from: readers over the project's VFS
    /// (renderer_vfs::MakeVfsShaderReader() / MakeVfsTextureReader()), or empty ones for the built-ins only.
    struct AssetSource {
        renderer::ShaderBinaryReader shaders;
        renderer::TextureBinaryReader textures;
    };

    RendererBridge() = default;
    ~RendererBridge();

    RendererBridge(const RendererBridge&) = delete;
    RendererBridge& operator=(const RendererBridge&) = delete;
    RendererBridge(RendererBridge&&) = delete;
    RendererBridge& operator=(RendererBridge&&) = delete;

    /// Sets the readers for the scene's files; call it before the first OnSurfaceCreated(). It also applies to
    /// every rebuild after a lost device or surface, so a recovery reloads the files the same way.
    void SetAssetSource(AssetSource source);

    /// One line about the scene that is drawing ("textured cube - bindless, shader built-in, texture file
    /// 64x64 (7 levels)"); empty while there is no scene (no surface, or no dynamic rendering).
    [[nodiscard]] std::string DescribeScene() const;

    /// Builds the surface and swapchain from the handle of a `SurfaceCreated`
    /// event (and the device on the first call). `width` x `height` is the
    /// client area in physical pixels.
    [[nodiscard]] std::expected<void, std::string>
    OnSurfaceCreated(const cv_ffi::window::NativeWindowHandle& handle, std::uint32_t width, std::uint32_t height);

    /// Destroys the swapchain and the surface and forgets the window handle. Must run before the handler
    /// of `SurfaceLost` returns: the native window behind them is going away.
    void OnSurfaceLost() noexcept;

    /// Rebuilds the swapchain for a new size. A zero size (minimised) keeps the old one.
    [[nodiscard]] std::expected<void, std::string> Resize(std::uint32_t width, std::uint32_t height);

    /// Draws and presents one frame: the cube, turning with `seconds`, over a clear colour that cycles with
    /// `seconds` (just the clear colour when there is no scene). Does nothing without a surface. Returns whether
    /// a frame was presented.
    [[nodiscard]] std::expected<bool, std::string> DrawFrame(double seconds);

    [[nodiscard]] bool HasSurface() const noexcept
    {
        return m_surface.IsValid();
    }

    /// Waits for the GPU and destroys everything, in reverse creation order.
    void Shutdown() noexcept;

private:
    [[nodiscard]] renderer::SwapchainDesc MakeSwapchainDesc() const noexcept;

    /// Destroys the swapchain and the surface but keeps the handle (Recover() builds them again from it).
    void ReleaseSurface() noexcept;

    /// What DrawFrame() returns when a renderer call fails: DeviceLost and SurfaceLost are recovered from
    /// (see Recover()), anything else is a real error.
    [[nodiscard]] std::expected<bool, std::string>
    FrameFailed(std::string_view stage, const renderer::RenderError& error);

    /// Rebuilds what the failure took away - the whole device after DeviceLost, only the swapchain and
    /// the surface after SurfaceLost - from the remembered window handle. Returns `false`: the frame in
    /// progress is skipped, drawing resumes on the next one. Gives up with an error after
    /// kMaxConsecutiveRecoveries failures in a row (a device that is lost again every frame).
    [[nodiscard]] std::expected<bool, std::string> Recover(std::string_view stage, const renderer::RenderError& error);

    /// Builds the scene on the new swapchain. No dynamic rendering is not an error (no scene then).
    [[nodiscard]] std::expected<void, std::string> CreateScene();

    AssetSource m_assets;
    std::unique_ptr<renderer::RenderDevice> m_device;
    renderer::Surface m_surface;
    renderer::Swapchain m_swapchain;
    renderer::FrameSync m_frameSync;
    renderer::TexturedMeshPass m_pass; ///< After the frame sync: it is destroyed first, as it must be.
    std::uint32_t m_width = 0;
    std::uint32_t m_height = 0;
    /// The handle of the live surface (a copy: the pointers inside stay valid until `SurfaceLost`).
    std::optional<cv_ffi::window::NativeWindowHandle> m_handle;
    /// Recoveries since the last frame that was presented.
    std::uint32_t m_recoveries = 0;
};

} // namespace runtime

#endif // COREVERSE_RUNTIME_RENDERERBRIDGE_HPP
