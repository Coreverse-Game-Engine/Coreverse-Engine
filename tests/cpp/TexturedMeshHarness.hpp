// Shared pieces of the renderer's textured-mesh GPU tests (textured_mesh_pass_test, textured_mesh_vfs_test): a
// dummy native window, the device/surface/swapchain/frame-loop scene that draws a TexturedMeshPass and reads
// the picture back, and the pixel checks of the textured cube's front face. Header-only, test code only.

#ifndef COREVERSE_TEXTUREDMESHHARNESS_HPP
#define COREVERSE_TEXTUREDMESHHARNESS_HPP

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <memory>
#include <string>
#include <utility>
#include <vector>

#include "cv-math/Math.hpp"
#include "renderer/Diagnostics.hpp"
#include "renderer/RenderDeviceFactory.hpp"
#include "renderer/TexturedMeshPass.hpp"

#ifdef _WIN32
    #include <windows.h>
#elifdef __linux__
    #include <X11/Xlib.h>
#endif

namespace cv_test {

#ifdef _WIN32

struct DummyWindow {
    HWND hwnd = nullptr;

    DummyWindow()
    {
        WNDCLASSW wc{};
        wc.lpfnWndProc = DefWindowProcW;
        wc.hInstance = GetModuleHandleW(nullptr);
        wc.lpszClassName = L"CoreverseTexturedMeshPassTestWindow";
        RegisterClassW(&wc);

        hwnd = CreateWindowExW(
            0,
            wc.lpszClassName,
            L"Coreverse textured mesh pass test",
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            320,
            240,
            nullptr,
            nullptr,
            wc.hInstance,
            nullptr
        );
        if (hwnd != nullptr) {
            // A window that was never shown may never get its images back
            // from the presentation engine on some drivers.
            ShowWindow(hwnd, SW_SHOWNA);
        }
    }

    ~DummyWindow()
    {
        if (hwnd != nullptr) {
            DestroyWindow(hwnd);
        }
    }

    [[nodiscard]] bool IsValid() const
    {
        return hwnd != nullptr;
    }

    /// Resizes the window so its CLIENT area is exactly newWidth x
    /// newHeight (which is what the surface's extent reports).
    void Resize(std::uint32_t newWidth, std::uint32_t newHeight) const
    {
        RECT rect{.left = 0, .top = 0, .right = static_cast<LONG>(newWidth), .bottom = static_cast<LONG>(newHeight)};
        AdjustWindowRect(&rect, WS_OVERLAPPEDWINDOW, FALSE);
        SetWindowPos(
            hwnd,
            nullptr,
            0,
            0,
            rect.right - rect.left,
            rect.bottom - rect.top,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE
        );
    }

    /// Keeps the window responsive while the loop runs.
    // cppcheck-suppress functionStatic
    // The other platform variants of this window use member state.
    // NOLINTNEXTLINE(readability-convert-member-functions-to-static)
    void Pump() const
    {
        MSG msg;
        while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE) != 0) {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    [[nodiscard]] renderer::NativeWindowHandle ToNativeHandle() const
    {
        renderer::NativeWindowHandle handle{};
        handle.hinstance = GetModuleHandleW(nullptr);
        handle.hwnd = hwnd;
        return handle;
    }
};

#elifdef __linux__

struct DummyWindow {
    Display* display = nullptr;
    Window window = 0;

    DummyWindow()
    {
        display = XOpenDisplay(nullptr);
        if (display == nullptr) {
            return;
        }
        const int screen = DefaultScreen(display);
        window = XCreateSimpleWindow(
            display,
            RootWindow(display, screen),
            0,
            0,
            320,
            240,
            0,
            BlackPixel(display, screen),
            WhitePixel(display, screen)
        );
        XMapWindow(display, window);
        XSync(display, False);
    }

    ~DummyWindow()
    {
        if (display != nullptr) {
            if (window != 0) {
                XDestroyWindow(display, window);
            }
            XCloseDisplay(display);
        }
    }

    [[nodiscard]] bool IsValid() const
    {
        return display != nullptr && window != 0;
    }

    void Resize(std::uint32_t newWidth, std::uint32_t newHeight) const
    {
        XResizeWindow(display, window, newWidth, newHeight);
        XSync(display, False); // the surface's extent is read back from the server
    }

    // The other platform variants of this window use member state.
    // NOLINTNEXTLINE(readability-convert-member-functions-to-static)
    void Pump() const {}

    [[nodiscard]] renderer::NativeWindowHandle ToNativeHandle() const
    {
        renderer::NativeWindowHandle handle{};
        handle.xlibDisplay = display;
        handle.xlibWindow = window;
        return handle;
    }
};

#endif

#if defined(_WIN32) || defined(__linux__)

inline constexpr std::uint32_t kInitialWidth = 320;
inline constexpr std::uint32_t kInitialHeight = 240;
inline constexpr int kFramesPerCase = 8; // more than the frames in flight: ring regions and frame pools cycle

inline bool EnvFlagSet(const char* name)
{
    #ifdef _WIN32
    char* value = nullptr;
    std::size_t length = 0;
    if (_dupenv_s(&value, &length, name) != 0 || value == nullptr) {
        return false;
    }
    const bool set = value[0] != '\0' && value[0] != '0';
    // _dupenv_s allocates with malloc
    // NOLINTNEXTLINE(cppcoreguidelines-no-malloc)
    std::free(value);
    return set;
    #else
    const char* value = std::getenv(name);
    return value != nullptr && value[0] != '\0' && value[0] != '0';
    #endif
}

inline bool Fail(const std::string& what)
{
    std::fprintf(stderr, "FAIL: %s\n", what.c_str());
    return false;
}

struct Rgb {
    float r;
    float g;
    float b;
};

/// A texture of four flat quadrants (top-left, top-right, bottom-left, bottom-right), 64x64: big enough
/// that the pass's linear filter only blends within a texel of the quadrant borders, far from where
/// the test samples.
struct TextureSpec {
    std::array<std::array<std::uint8_t, 3>, 4> quadrants;

    [[nodiscard]] Rgb Quadrant(int q) const
    {
        const auto& t = quadrants[static_cast<std::size_t>(q)];
        return {
            .r = static_cast<float>(t[0]) / 255.0F,
            .g = static_cast<float>(t[1]) / 255.0F,
            .b = static_cast<float>(t[2]) / 255.0F,
        };
    }

    [[nodiscard]] renderer::TextureData ToTexture() const
    {
        renderer::TextureData texture;
        texture.width = 64;
        texture.height = 64;
        texture.format = renderer::ImageFormat::Rgba8Unorm;
        texture.mipLevels = 1;
        texture.pixels.resize(std::size_t{64} * 64 * 4);
        for (std::uint32_t y = 0; y < 64; ++y) {
            for (std::uint32_t x = 0; x < 64; ++x) {
                const auto& c = quadrants[(static_cast<std::size_t>(y / 32U) * 2U) + (x / 32U)];
                const std::size_t i = ((static_cast<std::size_t>(y) * 64U) + x) * 4U;
                texture.pixels[i + 0] = static_cast<std::byte>(c[0]);
                texture.pixels[i + 1] = static_cast<std::byte>(c[1]);
                texture.pixels[i + 2] = static_cast<std::byte>(c[2]);
                texture.pixels[i + 3] = static_cast<std::byte>(255);
            }
        }
        return texture;
    }
};

inline const TextureSpec kTextureA{{{{255, 0, 0}, {0, 255, 0}, {0, 0, 255}, {255, 255, 0}}}};

inline constexpr renderer::ClearColor kClear{.r = 0.05F, .g = 0.05F, .b = 0.08F, .a = 1.0F};

inline float EncodeSrgb(float linear)
{
    return linear <= 0.0031308F ? 12.92F * linear : (1.055F * std::pow(linear, 1.0F / 2.4F)) - 0.055F;
}

namespace m = cv_math;

struct Pixels {
    std::vector<std::uint8_t> bytes;
    std::uint32_t width = 0;
    std::uint32_t height = 0;
    renderer::SwapchainFormat format = renderer::SwapchainFormat::Other;

    [[nodiscard]] bool IsSrgb() const
    {
        return format == renderer::SwapchainFormat::Bgra8Srgb || format == renderer::SwapchainFormat::Rgba8Srgb;
    }
    [[nodiscard]] bool IsBgra() const
    {
        return format == renderer::SwapchainFormat::Bgra8Unorm || format == renderer::SwapchainFormat::Bgra8Srgb;
    }
    void At(std::uint32_t x, std::uint32_t y, int out[3]) const
    {
        const std::size_t i = ((static_cast<std::size_t>(y) * width) + x) * 4;
        out[0] = bytes[i + (IsBgra() ? 2 : 0)];
        out[1] = bytes[i + 1];
        out[2] = bytes[i + (IsBgra() ? 0 : 2)];
    }
};

inline bool NearlyEqual(const int actual[3], const Rgb& linear, const Pixels& pixels, const std::string& what)
{
    const float channels[3] = {linear.r, linear.g, linear.b};
    for (int c = 0; c < 3; ++c) {
        const float stored = pixels.IsSrgb() ? EncodeSrgb(channels[c]) : channels[c];
        const int expected = static_cast<int>(std::lround(std::clamp(stored, 0.0F, 1.0F) * 255.0F));
        if (std::abs(actual[c] - expected) > 3) {
            std::fprintf(
                stderr,
                "%s: channel %d is %d, expected %d (actual %d,%d,%d)\n",
                what.c_str(),
                c,
                actual[c],
                expected,
                actual[0],
                actual[1],
                actual[2]
            );
            return false;
        }
    }
    return true;
}

/// The four quadrants of the cube's front face hold `texture`'s colours, the corners are the clear colour.
inline bool VerifyPixels(const Pixels& pixels, const TextureSpec& texture, const std::string& label)
{
    const std::uint32_t cx = pixels.width / 2;
    const std::uint32_t cy = pixels.height / 2;
    const auto d = static_cast<std::uint32_t>(std::lround(0.08 * static_cast<double>(pixels.width)));
    const std::uint32_t xs[4] = {cx - d, cx + d, cx - d, cx + d};
    const std::uint32_t ys[4] = {cy - d, cy - d, cy + d, cy + d};
    static const char* const kNames[4] = {"top-left", "top-right", "bottom-left", "bottom-right"};
    for (int q = 0; q < 4; ++q) {
        int actual[3];
        pixels.At(xs[q], ys[q], actual);
        if (!NearlyEqual(actual, texture.Quadrant(q), pixels, label + ": " + kNames[q] + " quadrant")) {
            return false;
        }
    }
    const std::uint32_t cornersX[2] = {2, pixels.width - 3};
    const std::uint32_t cornersY[2] = {2, pixels.height - 3};
    for (const std::uint32_t x : cornersX) {
        for (const std::uint32_t y : cornersY) {
            int actual[3];
            pixels.At(x, y, actual);
            if (!NearlyEqual(
                    actual, Rgb{.r = kClear.r, .g = kClear.g, .b = kClear.b}, pixels, label + ": background"
                )) {
                return false;
            }
        }
    }
    return true;
}

/// Everything the cases share: device, window surface, swapchain, frame loop, readback - and the pass
/// under test. Members are in creation order; the destructor tears them down in reverse (pass first).
struct Scene {
    std::unique_ptr<renderer::RenderDevice> device;
    renderer::Surface surface;
    renderer::Swapchain swapchain;
    renderer::FrameSync sync;
    renderer::Buffer readback;
    renderer::TexturedMeshPass pass;

    bool Build(const DummyWindow& window)
    {
        auto deviceResult = renderer::CreateRenderDevice(renderer::GraphicsAPI::Vulkan);
        if (!deviceResult) {
            return Fail("CreateRenderDevice failed: " + deviceResult.error().detail);
        }
        device = std::move(*deviceResult);
        if (EnvFlagSet("CV_REQUIRE_VALIDATION") && !device->IsValidationEnabled()) {
            return Fail("CV_REQUIRE_VALIDATION is set but the validation layer is not running");
        }
        auto surfaceResult = device->CreateSurface(window.ToNativeHandle());
        if (!surfaceResult) {
            return Fail("CreateSurface failed: " + surfaceResult.error().detail);
        }
        surface = std::move(*surfaceResult);
        renderer::SwapchainDesc swapchainDesc{};
        swapchainDesc.preferredImageCount = 2;
        swapchainDesc.width = kInitialWidth;
        swapchainDesc.height = kInitialHeight;
        swapchainDesc.depthBuffer = true;
        auto swapchainResult = device->CreateSwapchain(surface, swapchainDesc);
        if (!swapchainResult) {
            return Fail("CreateSwapchain failed: " + swapchainResult.error().detail);
        }
        swapchain = std::move(*swapchainResult);
        auto syncResult = device->CreateFrameSync(swapchain, renderer::FrameSyncDesc{2});
        if (!syncResult) {
            return Fail("CreateFrameSync failed: " + syncResult.error().detail);
        }
        sync = std::move(*syncResult);

        const renderer::Extent2D extent = swapchain.GetExtent();
        renderer::BufferDesc readbackDesc{};
        readbackDesc.size = static_cast<std::size_t>(extent.width) * extent.height * 4;
        readbackDesc.usage = renderer::BufferUsage::TransferDst;
        readbackDesc.memoryUsage = renderer::BufferMemoryUsage::GpuToCpu;
        auto readbackResult = device->CreateBuffer(readbackDesc);
        if (!readbackResult) {
            return Fail("CreateBuffer (readback) failed: " + readbackResult.error().detail);
        }
        readback = std::move(*readbackResult);
        return true;
    }

    /// Builds the pass from `desc` (the frame-in-flight count is the sync's).
    bool MakePass(renderer::TexturedMeshPassDesc desc)
    {
        desc.framesInFlight = sync.GetFramesInFlight();
        pass = renderer::TexturedMeshPass{}; // the old pass goes first
        auto created = renderer::TexturedMeshPass::Create(*device, swapchain, desc);
        if (!created) {
            return Fail("TexturedMeshPass::Create failed: " + created.error().detail);
        }
        pass = std::move(*created);
        return true;
    }

    /// Draws `kFramesPerCase` frames with the pass and copies the last one into `readback`.
    /// Returns the first error of the render calls (DeviceLost after a simulated loss).
    std::expected<bool, renderer::RenderError> DrawFrames(const DummyWindow& window)
    {
        bool captured = false;
        for (int i = 0; i < kFramesPerCase; ++i) {
            auto frameCaptured = DrawFrame(window, i == kFramesPerCase - 1);
            if (!frameCaptured) {
                return std::unexpected(std::move(frameCaptured.error()));
            }
            captured = *frameCaptured;
        }
        return captured;
    }

    std::expected<bool, renderer::RenderError> DrawFrame(const DummyWindow& window, bool capture)
    {
        renderer::Frame frame{};
        for (int attempt = 0;; ++attempt) {
            window.Pump();
            auto begin = sync.BeginFrame(swapchain);
            if (!begin) {
                return std::unexpected(std::move(begin.error()));
            }
            if (begin->status == renderer::FrameStatus::Ready) {
                frame = begin->frame;
                break;
            }
            if (begin->status == renderer::FrameStatus::OutOfDate) {
                const renderer::Extent2D extent = swapchain.GetExtent();
                renderer::SwapchainDesc desc{};
                desc.preferredImageCount = 2;
                desc.width = extent.width;
                desc.height = extent.height;
                desc.depthBuffer = true;
                if (auto r = swapchain.Recreate(surface, desc); !r) {
                    return std::unexpected(std::move(r.error()));
                }
            }
            if (attempt > 20) {
                return std::unexpected(
                    renderer::RenderError{
                        .code = renderer::RenderErrorCode::Unknown,
                        .detail = "BeginFrame never became ready",
                    }
                );
            }
        }

        const renderer::Extent2D extent = swapchain.GetExtent();
        const float aspect = static_cast<float>(extent.width) / static_cast<float>(extent.height);
        const m::Mat4 model = m::Mat4::fromRotationY(0.0F);
        const m::Mat4 view = m::Mat4::lookAtRh(
            {.x = 0.0F, .y = 0.0F, .z = 5.0F}, {.x = 0.0F, .y = 0.0F, .z = 0.0F}, {.x = 0.0F, .y = 1.0F, .z = 0.0F}
        );
        const m::Mat4 proj = m::Mat4::perspectiveRh(1.0471976F, aspect, 0.1F, 100.0F);
        const m::Mat4 viewProjection = proj * view;
        renderer::TexturedMeshDraw draw;
        std::copy_n(model.data(), 16, draw.model);
        std::copy_n(viewProjection.data(), 16, draw.viewProjection);

        renderer::CommandBuffer& cb = frame.commandBuffer;
        if (auto r = cb.Begin(); !r) {
            return std::unexpected(std::move(r.error()));
        }
        renderer::RenderingDesc rendering{};
        rendering.color = kClear;
        rendering.clearDepth = 1.0F;
        if (auto r = cb.BeginRendering(swapchain, frame.imageIndex, rendering); !r) {
            return std::unexpected(std::move(r.error()));
        }
        if (auto r = pass.Record(sync, frame, draw); !r) {
            return std::unexpected(std::move(r.error()));
        }
        if (auto r = cb.EndRendering(swapchain, frame.imageIndex); !r) {
            return std::unexpected(std::move(r.error()));
        }
        bool captured = false;
        if (capture) {
            auto copied = cb.CopySwapchainImageToBuffer(swapchain, frame.imageIndex, readback);
            if (copied) {
                captured = true;
            } else if (copied.error().code != renderer::RenderErrorCode::Unsupported) {
                return std::unexpected(std::move(copied.error()));
            }
        }
        if (auto r = cb.End(); !r) {
            return std::unexpected(std::move(r.error()));
        }
        auto end = sync.EndFrame(swapchain, frame);
        if (!end) {
            return std::unexpected(std::move(end.error()));
        }
        return captured;
    }

    bool ReadPixels(Pixels& out) const
    {
        device->WaitIdle();
        const renderer::Extent2D extent = swapchain.GetExtent();
        out.width = extent.width;
        out.height = extent.height;
        out.format = swapchain.GetFormat();
        if (out.format == renderer::SwapchainFormat::Other) {
            return Fail("the swapchain format is not one of the 8-bit formats the test understands");
        }
        out.bytes.resize(static_cast<std::size_t>(extent.width) * extent.height * 4);
        if (auto r = readback.Read(out.bytes.data(), out.bytes.size()); !r) {
            return Fail("Buffer::Read (readback) failed: " + r.error().detail);
        }
        return true;
    }

    ~Scene()
    {
        if (device != nullptr) {
            device->WaitIdle();
        }
        pass = renderer::TexturedMeshPass{};
        readback = renderer::Buffer{};
        sync = renderer::FrameSync{};
        swapchain = renderer::Swapchain{};
        surface = renderer::Surface{};
        if (device != nullptr) {
            device->Shutdown();
        }
    }
};

/// Draws with the pass `desc` describes and returns the pixels (empty when the surface cannot be read
/// back). `pixelChecks` turns false when it cannot.
inline bool RunCase(
    Scene& scene, const DummyWindow& window, const renderer::TexturedMeshPassDesc& desc, Pixels& out, bool& pixelChecks
)
{
    if (!scene.MakePass(desc)) {
        return false;
    }
    auto drawn = scene.DrawFrames(window);
    if (!drawn) {
        return Fail("drawing failed: " + drawn.error().detail);
    }
    if (!*drawn) {
        pixelChecks = false;
        return true;
    }
    return scene.ReadPixels(out);
}

inline bool Expect(bool condition, const std::string& what)
{
    return condition ? true : Fail(what);
}

#endif

} // namespace cv_test

#endif // COREVERSE_TEXTUREDMESHHARNESS_HPP
