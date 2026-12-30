#include "RendererBridge.hpp"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <utility>

#include "cv-math/Math.hpp"
#include "renderer/CommandBuffer.hpp"
#include "renderer/GraphicsAPI.hpp"
#include "renderer/RenderDeviceFactory.hpp"
#include "renderer/RenderError.hpp"

namespace runtime {

namespace {

constexpr std::uint32_t kFramesInFlight = 2;
/// How many times in a row DrawFrame() rebuilds after a lost device/surface before giving up.
constexpr std::uint32_t kMaxConsecutiveRecoveries = 3;
constexpr double kColorCycleSeconds = 8.0;
/// The cube's turning speed, radians per second around Y (X turns at two thirds of it), and the camera.
constexpr float kCubeSpinRadiansPerSecond = 0.9F;
constexpr float kFovYRadians = 1.0471976F; // 60 degrees

std::string Describe(const renderer::RenderError& error)
{
    return error.detail;
}

/// A calm, slowly cycling background: hue turns once every `kColorCycleSeconds`,
/// saturation and value are fixed (the same look as the editor's viewport).
renderer::ClearColor ClearColorAt(double seconds)
{
    const double hue = std::fmod(seconds / kColorCycleSeconds, 1.0) * 6.0;
    const double saturation = 0.55;
    const double value = 0.55;
    const double chroma = value * saturation;
    const double x = chroma * (1.0 - std::fabs(std::fmod(hue, 2.0) - 1.0));
    double r = 0.0;
    double g = 0.0;
    double b = 0.0;
    switch (static_cast<int>(hue)) {
        case 0:
            r = chroma;
            g = x;
            break;
        case 1:
            r = x;
            g = chroma;
            break;
        case 2:
            g = chroma;
            b = x;
            break;
        case 3:
            g = x;
            b = chroma;
            break;
        case 4:
            r = x;
            b = chroma;
            break;
        default:
            r = chroma;
            b = x;
            break;
    }
    const double m = value - chroma;
    return renderer::ClearColor{
        .r = static_cast<float>(r + m),
        .g = static_cast<float>(g + m),
        .b = static_cast<float>(b + m),
        .a = 1.0F,
    };
}

} // namespace

std::expected<renderer::NativeWindowHandle, std::string>
ToRendererHandle(const cv_ffi::window::NativeWindowHandle& handle)
{
    using cv_ffi::platform::DisplayServer;
    renderer::NativeWindowHandle native{};
#ifdef _WIN32
    if (handle.kind != DisplayServer::Win32 || handle.hwnd == nullptr) {
        return std::unexpected("the surface handle is not a Win32 window");
    }
    native.hwnd = handle.hwnd;
    native.hinstance = handle.hinstance;
#elifdef __ANDROID__
    if (handle.kind != DisplayServer::Android || handle.nativeWindow == nullptr) {
        return std::unexpected("the surface handle is not an Android native window");
    }
    native.nativeWindow = handle.nativeWindow;
#elif defined(__APPLE__)
    if ((handle.kind != DisplayServer::Cocoa && handle.kind != DisplayServer::UIKit) || handle.metalLayer == nullptr) {
        return std::unexpected("the surface handle is not a Metal layer");
    }
    native.metalLayer = handle.metalLayer;
#elif defined(__linux__)
    if (handle.kind == DisplayServer::X11 && handle.xlibWindow != 0) {
        native.xlibDisplay = handle.xlibDisplay;
        native.xlibWindow = static_cast<unsigned long>(handle.xlibWindow);
    } else if (
        handle.kind == DisplayServer::Wayland && handle.waylandDisplay != nullptr && handle.waylandSurface != nullptr
    ) {
        native.waylandDisplay = handle.waylandDisplay;
        native.waylandSurface = handle.waylandSurface;
    } else {
        return std::unexpected("the surface handle is neither an X11 nor a Wayland window");
    }
#else
    (void)handle;
    (void)native;
    return std::unexpected("this platform has no renderer surface");
#endif
    return native;
}

RendererBridge::~RendererBridge()
{
    Shutdown();
}

renderer::SwapchainDesc RendererBridge::MakeSwapchainDesc() const noexcept
{
    renderer::SwapchainDesc desc{};
    desc.preferredImageCount = 2;
    desc.width = m_width;
    desc.height = m_height;
    desc.depthBuffer = true; // for the scene's depth test (BeginRendering() attaches it)
    return desc;
}

std::expected<void, std::string> RendererBridge::OnSurfaceCreated(
    const cv_ffi::window::NativeWindowHandle& handle, std::uint32_t width, std::uint32_t height
)
{
    auto native = ToRendererHandle(handle);
    if (!native) {
        return std::unexpected(native.error());
    }

    if (m_device == nullptr) {
        auto device = renderer::CreateRenderDevice(renderer::GraphicsAPI::Vulkan);
        if (!device) {
            return std::unexpected("render device: " + Describe(device.error()));
        }
        m_device = std::move(*device);
    }

    // A second SurfaceCreated without a SurfaceLost in between would leak the first.
    ReleaseSurface();
    m_handle.reset();

    m_width = width;
    m_height = height;

    auto surface = m_device->CreateSurface(*native);
    if (!surface) {
        return std::unexpected("surface: " + Describe(surface.error()));
    }
    m_surface = std::move(*surface);

    auto swapchain = m_device->CreateSwapchain(m_surface, MakeSwapchainDesc());
    if (!swapchain) {
        ReleaseSurface();
        return std::unexpected("swapchain: " + Describe(swapchain.error()));
    }
    m_swapchain = std::move(*swapchain);

    auto frameSync = m_device->CreateFrameSync(m_swapchain, renderer::FrameSyncDesc{kFramesInFlight});
    if (!frameSync) {
        ReleaseSurface();
        return std::unexpected("frame sync: " + Describe(frameSync.error()));
    }
    m_frameSync = std::move(*frameSync);

    if (auto scene = CreateScene(); !scene) {
        ReleaseSurface();
        return std::unexpected(scene.error());
    }
    m_handle = handle;
    return {};
}

void RendererBridge::SetAssetSource(AssetSource source)
{
    m_assets = std::move(source);
}

std::expected<void, std::string> RendererBridge::CreateScene()
{
    renderer::TexturedMeshPassDesc desc;
    desc.shaderReader = m_assets.shaders;
    desc.textureReader = m_assets.textures;
    desc.framesInFlight = kFramesInFlight;

    auto pass = renderer::TexturedMeshPass::Create(*m_device, m_swapchain, desc);
    if (!pass) {
        if (pass.error().code == renderer::RenderErrorCode::Unsupported) {
            // No Vulkan 1.3 dynamic rendering (Create() has already retried without bindless): the runtime
            // still runs, it draws the clear colour only.
            std::fprintf(
                stderr,
                "coreverse-runtime: graphics pass unavailable, drawing the clear colour only: %s\n",
                pass.error().detail.c_str()
            );
            return {};
        }
        return std::unexpected("scene: " + Describe(pass.error()));
    }
    m_pass = std::move(*pass);
    for (const std::string& reason : m_pass.GetFallbackReasons()) {
        std::fprintf(stderr, "coreverse-runtime: scene asset fell back to the built-in one: %s\n", reason.c_str());
    }
    return {};
}

std::string RendererBridge::DescribeScene() const
{
    if (!m_pass.IsValid()) {
        return {};
    }
    const unsigned levels = m_pass.GetTextureMipLevels();
    return std::string("textured cube - ") + (m_pass.IsBindless() ? "bindless" : "bound") + ", shader " +
           (m_pass.GetShaderOrigin() == renderer::ShaderOrigin::Loaded ? "file" : "built-in") + ", texture " +
           (m_pass.GetTextureOrigin() == renderer::TextureOrigin::Loaded ? "file" : "built-in") + " " +
           std::to_string(m_pass.GetTextureWidth()) + "x" + std::to_string(m_pass.GetTextureHeight()) + " (" +
           std::to_string(levels) + (levels == 1 ? " level)" : " levels)");
}

void RendererBridge::OnSurfaceLost() noexcept
{
    ReleaseSurface();
    m_handle.reset();
}

void RendererBridge::ReleaseSurface() noexcept
{
    if (m_device != nullptr) {
        // The GPU must be done with the swapchain images before they go away.
        m_device->WaitIdle();
    }
    m_pass = renderer::TexturedMeshPass{}; // its pipeline belongs to the swapchain that is going away
    m_frameSync = renderer::FrameSync{};
    m_swapchain = renderer::Swapchain{};
    m_surface = renderer::Surface{};
}

std::expected<void, std::string> RendererBridge::Resize(std::uint32_t width, std::uint32_t height)
{
    if (!HasSurface() || width == 0 || height == 0) {
        return {}; // nothing to rebuild yet, or minimised: keep what there is
    }
    m_width = width;
    m_height = height;
    if (auto result = m_swapchain.Recreate(m_surface, MakeSwapchainDesc()); !result) {
        if (result.error().code == renderer::RenderErrorCode::ZeroExtent) {
            return {};
        }
        return std::unexpected("swapchain recreate: " + Describe(result.error()));
    }
    return {};
}

std::expected<bool, std::string> RendererBridge::FrameFailed(std::string_view stage, const renderer::RenderError& error)
{
    if (error.code == renderer::RenderErrorCode::DeviceLost || error.code == renderer::RenderErrorCode::SurfaceLost) {
        return Recover(stage, error);
    }
    return std::unexpected(std::string(stage) + ": " + Describe(error));
}

std::expected<bool, std::string> RendererBridge::Recover(std::string_view stage, const renderer::RenderError& error)
{
    if (!m_handle.has_value() || m_recoveries >= kMaxConsecutiveRecoveries) {
        return std::unexpected(std::string(stage) + ": " + Describe(error));
    }
    ++m_recoveries;

    // Copy first: Shutdown()/OnSurfaceLost() forget m_handle, OnSurfaceCreated() sets it again.
    const cv_ffi::window::NativeWindowHandle handle = *m_handle;
    if (error.code == renderer::RenderErrorCode::DeviceLost) {
        Shutdown(); // every resource belongs to the dead device
    } else {
        OnSurfaceLost();
    }
    if (auto created = OnSurfaceCreated(handle, m_width, m_height); !created) {
        return std::unexpected(
            std::string(stage) + " (recovery after '" + Describe(error) + "' failed): " + created.error()
        );
    }
    return false; // this frame is skipped; the next one draws on the rebuilt objects
}

std::expected<bool, std::string> RendererBridge::DrawFrame(double seconds)
{
    if (!HasSurface() || !m_frameSync.IsValid()) {
        return false;
    }

    auto begin = m_frameSync.BeginFrame(m_swapchain);
    if (!begin) {
        return FrameFailed("begin frame", begin.error());
    }
    switch (begin->status) {
        case renderer::FrameStatus::OutOfDate:
            if (auto resized = Resize(m_width, m_height); !resized) {
                return std::unexpected(resized.error());
            }
            return false;
        case renderer::FrameStatus::NotReady:
            return false; // no image within the timeout (occluded?): try again next frame
        case renderer::FrameStatus::Ready:
            break;
    }

    renderer::Frame& frame = begin->frame;
    renderer::CommandBuffer& commands = frame.commandBuffer;
    if (auto r = commands.Begin(); !r) {
        return FrameFailed("record begin", r.error());
    }
    if (!m_pass.IsValid()) {
        if (auto r = commands.ClearColor(frame.imageHandle, ClearColorAt(seconds)); !r) {
            return FrameFailed("record clear", r.error());
        }
    } else {
        namespace m = cv_math;
        const auto time = static_cast<float>(seconds);
        const float aspect = static_cast<float>(frame.extent.width) / static_cast<float>(frame.extent.height);
        const m::Mat4 model = m::Mat4::fromRotationY(time * kCubeSpinRadiansPerSecond) *
                              m::Mat4::fromRotationX(time * kCubeSpinRadiansPerSecond * 0.66F);
        const m::Mat4 view = m::Mat4::lookAtRh(
            {.x = 0.0F, .y = 0.0F, .z = 5.0F}, {.x = 0.0F, .y = 0.0F, .z = 0.0F}, {.x = 0.0F, .y = 1.0F, .z = 0.0F}
        );
        const m::Mat4 proj = m::Mat4::perspectiveRh(kFovYRadians, aspect, 0.1F, 100.0F);
        const m::Mat4 viewProjection = proj * view;
        renderer::TexturedMeshDraw draw;
        std::copy_n(model.data(), 16, draw.model);
        std::copy_n(viewProjection.data(), 16, draw.viewProjection);

        // The same animated background as the clear-only frame, darker so the cube stands out.
        renderer::RenderingDesc rendering{};
        rendering.color = ClearColorAt(seconds);
        rendering.color.r *= 0.5F;
        rendering.color.g *= 0.5F;
        rendering.color.b *= 0.5F;
        rendering.clearDepth = 1.0F;
        if (auto r = commands.BeginRendering(m_swapchain, frame.imageIndex, rendering); !r) {
            return FrameFailed("record begin rendering", r.error());
        }
        if (auto r = m_pass.Record(m_frameSync, frame, draw); !r) {
            return FrameFailed("record scene", r.error());
        }
        if (auto r = commands.EndRendering(m_swapchain, frame.imageIndex); !r) {
            return FrameFailed("record end rendering", r.error());
        }
    }
    if (auto r = commands.End(); !r) {
        return FrameFailed("record end", r.error());
    }

    auto end = m_frameSync.EndFrame(m_swapchain, frame);
    if (!end) {
        return FrameFailed("end frame", end.error());
    }
    if (*end == renderer::SwapchainStatus::OutOfDate) {
        if (auto resized = Resize(m_width, m_height); !resized) {
            return std::unexpected(resized.error());
        }
    }
    m_recoveries = 0; // a frame went all the way through: the device is working
    return true;
}

void RendererBridge::Shutdown() noexcept
{
    OnSurfaceLost();
    if (m_device != nullptr) {
        m_device->Shutdown();
        m_device.reset();
    }
}

} // namespace runtime
