// Renderer M6 proof, part 2 - bindless rendering on the GPU, checked pixel by pixel, and the
// guarantee that makes it optional:
//
//   * the SAME textured cube is drawn through every path the device offers - the bound (M5) path:
//     a material ParameterBlock holding a texture + sampler, always available; and the bindless
//     path: a material holding two indices into the global tables of a BindlessTable (set 2),
//     only on devices with descriptor indexing (RenderDevice::GetBindlessCapabilities()). Both
//     come from the same shading code (textured_core.slang, linked with a different material
//     variant); each path's pixels are verified against the textures, and when both ran their
//     images must be byte-identical - which is why a device without bindless support can fall
//     back to the M5 path without the picture changing;
//   * two materials alternate for many frames, so the per-frame pools, the uniform ring and the
//     frames in flight keep cycling while the global tables are bound;
//   * texture hot-swap (bindless only): a texture is unregistered, its slot is held back for
//     the frames still in flight, then reused with a new generation for a different image - the
//     material that stores the index is NOT touched, and draws the new picture. The descriptor
//     write happens while earlier frames are in flight (update-after-bind), which the validation
//     layer checks.
//
// On a device without bindless support (or with CV_RENDERER_NO_BINDLESS=1, which a second ctest
// entry uses) only the bound path runs - the fallback - and the test still passes. A surface that
// does not allow reading images back skips the pixel checks. Run with the validation layer
// (CV_REQUIRE_VALIDATION=1 makes a missing layer fail the test).

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <gtest/gtest.h>
#include <iterator>
#include <memory>
#include <span>
#include <string>
#include <utility>
#include <vector>

#include "cv-math/Math.hpp"
#include "renderer/BindlessTable.hpp"
#include "renderer/BuiltinMeshes.hpp"
#include "renderer/BuiltinShaders.hpp"
#include "renderer/Diagnostics.hpp"
#include "renderer/RenderDeviceFactory.hpp"
#include "renderer/ShaderLoader.hpp"
#include "renderer/UniformRing.hpp"

#ifdef _WIN32
    #include <windows.h>
#elifdef __linux__
    #include <X11/Xlib.h>
#endif

namespace {

#ifdef _WIN32

struct DummyWindow {
    HWND hwnd = nullptr;

    DummyWindow()
    {
        WNDCLASSW wc{};
        wc.lpfnWndProc = DefWindowProcW;
        wc.hInstance = GetModuleHandleW(nullptr);
        wc.lpszClassName = L"CoreverseBindlessCubeTestWindow";
        RegisterClassW(&wc);

        hwnd = CreateWindowExW(
            0,
            wc.lpszClassName,
            L"Coreverse bindless cube test",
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

constexpr std::uint32_t kInitialWidth = 320;
constexpr std::uint32_t kInitialHeight = 240;

/// True when the environment variable is set to something other than "" or "0".
bool EnvFlagSet(const char* name)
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

bool Fail(const char* what, const renderer::RenderError& error)
{
    std::fprintf(stderr, "%s: %s\n", what, error.detail.c_str());
    return false;
}

bool Fail(const std::string& what)
{
    std::fprintf(stderr, "%s\n", what.c_str());
    return false;
}

struct Rgb {
    float r;
    float g;
    float b;
};

/// A 2x2 texture: one texel per quadrant of a cube face (top-left, top-right, bottom-left, bottom-right).
struct TextureSpec {
    std::array<std::array<std::uint8_t, 3>, 4> texels;

    [[nodiscard]] Rgb Quadrant(int q) const
    {
        const auto& t = texels[static_cast<std::size_t>(q)];
        return {
            .r = static_cast<float>(t[0]) / 255.0F,
            .g = static_cast<float>(t[1]) / 255.0F,
            .b = static_cast<float>(t[2]) / 255.0F,
        };
    }
};

const TextureSpec kTextureA{{{{255, 0, 0}, {0, 255, 0}, {0, 0, 255}, {255, 255, 0}}}}; // red green / blue yellow
const TextureSpec kTextureB{
    {{{0, 255, 255}, {255, 0, 255}, {255, 255, 255}, {128, 128, 128}}},
}; // cyan magenta / white gray
const TextureSpec kTextureC{
    {{{255, 128, 0}, {128, 0, 255}, {0, 128, 128}, {255, 192, 204}}},
}; // orange purple / teal pink

constexpr renderer::ClearColor kClear{.r = 0.05F, .g = 0.05F, .b = 0.08F, .a = 1.0F};

float EncodeSrgb(float linear)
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

bool NearlyEqual(const int actual[3], const Rgb& linear, const Pixels& pixels, const std::string& what)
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

/// The four quadrants of the cube's face hold `texture`'s texels, the corners are the clear color.
bool VerifyPixels(const Pixels& pixels, const TextureSpec& texture, const std::string& label)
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

struct BoundSet {
    std::uint32_t set;
    const renderer::ParameterBlock* block;
};

/// Everything the paths share: device, window surface, swapchain, frame loop, cube, readback.
struct Scene {
    std::unique_ptr<renderer::RenderDevice> device; // first: destroyed last
    renderer::Surface surface;
    renderer::Swapchain swapchain;
    renderer::FrameSync sync;
    renderer::Buffer vertexBuffer;
    renderer::Buffer indexBuffer;
    renderer::Buffer readback;
    renderer::UniformRing ring;
    renderer::Sampler sampler;

    bool Build(const DummyWindow& window)
    {
        auto deviceResult = renderer::CreateRenderDevice(renderer::GraphicsAPI::Vulkan);
        if (!deviceResult) {
            return Fail("CreateRenderDevice failed", deviceResult.error());
        }
        device = std::move(*deviceResult);
        if (EnvFlagSet("CV_REQUIRE_VALIDATION") && !device->IsValidationEnabled()) {
            return Fail("CV_REQUIRE_VALIDATION is set but the validation layer is not running");
        }
        auto surfaceResult = device->CreateSurface(window.ToNativeHandle());
        if (!surfaceResult) {
            return Fail("CreateSurface failed", surfaceResult.error());
        }
        surface = std::move(*surfaceResult);
        renderer::SwapchainDesc swapchainDesc{};
        swapchainDesc.preferredImageCount = 2;
        swapchainDesc.width = kInitialWidth;
        swapchainDesc.height = kInitialHeight;
        swapchainDesc.depthBuffer = true;
        auto swapchainResult = device->CreateSwapchain(surface, swapchainDesc);
        if (!swapchainResult) {
            return Fail("CreateSwapchain failed", swapchainResult.error());
        }
        swapchain = std::move(*swapchainResult);
        auto syncResult = device->CreateFrameSync(swapchain, renderer::FrameSyncDesc{2});
        if (!syncResult) {
            return Fail("CreateFrameSync failed", syncResult.error());
        }
        sync = std::move(*syncResult);

        renderer::BufferDesc vertexDesc{};
        vertexDesc.size = sizeof(renderer::kTexturedCubeVertices);
        vertexDesc.usage = renderer::BufferUsage::VertexBuffer | renderer::BufferUsage::TransferDst;
        vertexDesc.memoryUsage = renderer::BufferMemoryUsage::GpuOnly;
        auto vertexResult = device->CreateBuffer(vertexDesc);
        if (!vertexResult) {
            return Fail("CreateBuffer (vertex) failed", vertexResult.error());
        }
        vertexBuffer = std::move(*vertexResult);
        if (auto r = device->UploadBuffer(
                vertexBuffer, renderer::kTexturedCubeVertices, sizeof(renderer::kTexturedCubeVertices)
            );
            !r) {
            return Fail("UploadBuffer (vertex) failed", r.error());
        }
        renderer::BufferDesc indexDesc{};
        indexDesc.size = sizeof(renderer::kTexturedCubeIndices);
        indexDesc.usage = renderer::BufferUsage::IndexBuffer | renderer::BufferUsage::TransferDst;
        indexDesc.memoryUsage = renderer::BufferMemoryUsage::GpuOnly;
        auto indexResult = device->CreateBuffer(indexDesc);
        if (!indexResult) {
            return Fail("CreateBuffer (index) failed", indexResult.error());
        }
        indexBuffer = std::move(*indexResult);
        if (auto r = device->UploadBuffer(
                indexBuffer, renderer::kTexturedCubeIndices, sizeof(renderer::kTexturedCubeIndices)
            );
            !r) {
            return Fail("UploadBuffer (index) failed", r.error());
        }

        renderer::SamplerDesc samplerDesc{};
        samplerDesc.minFilter = renderer::FilterMode::Nearest;
        samplerDesc.magFilter = renderer::FilterMode::Nearest;
        samplerDesc.mipmapMode = renderer::MipmapMode::Nearest;
        samplerDesc.addressModeU = renderer::AddressMode::ClampToEdge;
        samplerDesc.addressModeV = renderer::AddressMode::ClampToEdge;
        auto samplerResult = device->CreateSampler(samplerDesc);
        if (!samplerResult) {
            return Fail("CreateSampler failed", samplerResult.error());
        }
        sampler = std::move(*samplerResult);

        renderer::UniformRingDesc ringDesc;
        ringDesc.sizePerFrame = std::size_t{16} * 1024;
        ringDesc.frameCount = sync.GetFramesInFlight();
        auto ringResult = renderer::UniformRing::Create(*device, ringDesc);
        if (!ringResult) {
            return Fail("UniformRing::Create failed", ringResult.error());
        }
        ring = std::move(*ringResult);

        const renderer::Extent2D extent = swapchain.GetExtent();
        renderer::BufferDesc readbackDesc{};
        readbackDesc.size = static_cast<std::size_t>(extent.width) * extent.height * 4;
        readbackDesc.usage = renderer::BufferUsage::TransferDst;
        readbackDesc.memoryUsage = renderer::BufferMemoryUsage::GpuToCpu;
        auto readbackResult = device->CreateBuffer(readbackDesc);
        if (!readbackResult) {
            return Fail("CreateBuffer (readback) failed", readbackResult.error());
        }
        readback = std::move(*readbackResult);
        return true;
    }

    /// A 2x2 sampled texture with `spec`'s texels.
    bool MakeTexture(const TextureSpec& spec, renderer::Image& out) const
    {
        renderer::ImageDesc imageDesc{};
        imageDesc.width = 2;
        imageDesc.height = 2;
        imageDesc.format = renderer::ImageFormat::Rgba8Unorm;
        imageDesc.usage = renderer::ImageUsage::Sampled | renderer::ImageUsage::TransferDst;
        auto image = device->CreateImage(imageDesc);
        if (!image) {
            return Fail("CreateImage failed", image.error());
        }
        std::uint8_t bytes[16];
        for (std::size_t i = 0; i < 4; ++i) {
            bytes[(i * 4) + 0] = spec.texels[i][0];
            bytes[(i * 4) + 1] = spec.texels[i][1];
            bytes[(i * 4) + 2] = spec.texels[i][2];
            bytes[(i * 4) + 3] = 255;
        }
        if (auto r = device->UploadImage(*image, bytes, sizeof(bytes)); !r) {
            return Fail("UploadImage failed", r.error());
        }
        out = std::move(*image);
        return true;
    }

    /// Draws one frame with `pipeline`: set 0 = a per-frame block over a ring slice (identity model,
    /// white tint), the rest as given. `table` (bindless path) gets its BeginFrame(). Copies the
    /// result into `readback` when `captured` is wanted.
    bool RenderFrame(
        const DummyWindow& window,
        const renderer::GraphicsPipeline& pipeline,
        const renderer::ParameterLayout& frameLayout,
        std::uint32_t frameUniformBinding,
        std::span<const BoundSet> sets,
        renderer::BindlessTable* table,
        bool& captured
    )
    {
        captured = false;
        renderer::Frame frame{};
        for (int attempt = 0;; ++attempt) {
            window.Pump();
            auto begin = sync.BeginFrame(swapchain);
            if (!begin) {
                return Fail("BeginFrame failed", begin.error());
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
                    return Fail("Swapchain::Recreate failed", r.error());
                }
            }
            if (attempt > 20) {
                return Fail("BeginFrame never became ready");
            }
        }
        if (table != nullptr) {
            table->BeginFrame();
        }

        const renderer::Extent2D extent = swapchain.GetExtent();
        const float aspect = static_cast<float>(extent.width) / static_cast<float>(extent.height);
        const m::Mat4 model = m::Mat4::fromRotationY(0.0F);
        const m::Mat4 view = m::Mat4::lookAtRh(
            {.x = 0.0F, .y = 0.0F, .z = 5.0F}, {.x = 0.0F, .y = 0.0F, .z = 0.0F}, {.x = 0.0F, .y = 1.0F, .z = 0.0F}
        );
        const m::Mat4 proj = m::Mat4::perspectiveRh(1.0471976F, aspect, 0.1F, 100.0F);
        const m::Mat4 viewProjection = proj * view;
        renderer::TexturedMeshFrameParams params{};
        std::copy_n(viewProjection.data(), 16, params.viewProjection);
        const float white[4] = {1.0F, 1.0F, 1.0F, 1.0F};
        std::copy_n(white, 4, params.tint);

        ring.BeginFrame(frame.frameIndex);
        auto slice = ring.Push(params);
        if (!slice) {
            return Fail("UniformRing::Push failed", slice.error());
        }
        auto frameBlock = sync.AllocateParameterBlock(frame, frameLayout);
        if (!frameBlock) {
            return Fail("FrameSync::AllocateParameterBlock failed", frameBlock.error());
        }
        if (auto r = frameBlock->SetBuffer(frameUniformBinding, *slice->buffer, slice->offset, slice->size); !r) {
            return Fail("SetBuffer (frame block) failed", r.error());
        }

        renderer::CommandBuffer& cb = frame.commandBuffer;
        if (auto r = cb.Begin(); !r) {
            return Fail("CommandBuffer::Begin failed", r.error());
        }
        renderer::RenderingDesc rendering{};
        rendering.color = kClear;
        rendering.clearDepth = 1.0F;
        if (auto r = cb.BeginRendering(swapchain, frame.imageIndex, rendering); !r) {
            return Fail("BeginRendering failed", r.error());
        }
        if (auto r = cb.BindPipeline(pipeline); !r) {
            return Fail("BindPipeline failed", r.error());
        }
        if (auto r = cb.BindVertexBuffer(vertexBuffer); !r) {
            return Fail("BindVertexBuffer failed", r.error());
        }
        if (auto r = cb.BindIndexBuffer(indexBuffer, renderer::IndexType::U16); !r) {
            return Fail("BindIndexBuffer failed", r.error());
        }
        if (auto r = cb.BindParameterBlock(pipeline, renderer::kTexturedMeshFrameSet, *frameBlock); !r) {
            return Fail("BindParameterBlock(frame) failed", r.error());
        }
        for (const BoundSet& bound : sets) {
            if (auto r = cb.BindParameterBlock(pipeline, bound.set, *bound.block); !r) {
                return Fail("BindParameterBlock failed", r.error());
            }
        }
        if (auto r = cb.PushConstants(pipeline, model.data(), renderer::kTexturedMeshPushConstantSize); !r) {
            return Fail("PushConstants failed", r.error());
        }
        if (auto r = cb.DrawIndexed(static_cast<std::uint32_t>(std::size(renderer::kTexturedCubeIndices))); !r) {
            return Fail("DrawIndexed failed", r.error());
        }
        if (auto r = cb.EndRendering(swapchain, frame.imageIndex); !r) {
            return Fail("EndRendering failed", r.error());
        }
        auto copied = cb.CopySwapchainImageToBuffer(swapchain, frame.imageIndex, readback);
        if (copied) {
            captured = true;
        } else if (copied.error().code != renderer::RenderErrorCode::Unsupported) {
            return Fail("CopySwapchainImageToBuffer failed", copied.error());
        }
        if (auto r = cb.End(); !r) {
            return Fail("CommandBuffer::End failed", r.error());
        }
        auto end = sync.EndFrame(swapchain, frame);
        if (!end) {
            return Fail("EndFrame failed", end.error());
        }
        return true;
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
            return Fail("Buffer::Read (readback) failed", r.error());
        }
        return true;
    }
};

/// The pipeline and descriptor objects of one path (bound or bindless) of the textured cube.
struct Path {
    bool bindless = false;
    renderer::ParameterLayout frameLayout;
    renderer::ParameterLayout materialLayout;
    renderer::GraphicsPipeline pipeline;
    std::uint32_t frameUniformBinding = 0;
    std::uint32_t materialUniformBinding = 0;
    renderer::BindlessTable table; // bindless only; set 2

    /// Creates the layouts and the pipeline from the path's reflection and shader.
    bool Build(Scene& scene, bool useBindless)
    {
        bindless = useBindless;
        const std::string_view name = renderer::TexturedMeshShaderName(bindless);
        const renderer::ShaderLoader loader(*scene.device);
        auto shader = loader.Load(name);
        if (!shader) {
            return Fail("ShaderLoader::Load failed", shader.error());
        }
        auto reflection = loader.LoadReflection(name);
        if (!reflection) {
            return Fail("ShaderLoader::LoadReflection failed", reflection.error());
        }
        const renderer::ParameterBlockReflection* frame =
            reflection->reflection.FindBlockBySet(renderer::kTexturedMeshFrameSet);
        const renderer::ParameterBlockReflection* material =
            reflection->reflection.FindBlockBySet(renderer::kTexturedMeshMaterialSet);
        if (frame == nullptr || material == nullptr || !frame->hasUniformData) {
            return Fail("unexpected reflection of " + std::string(name));
        }
        frameUniformBinding = frame->uniformBinding;
        materialUniformBinding = material->uniformBinding;

        auto frameLayoutResult = scene.device->CreateParameterLayout(frame->layout);
        auto materialLayoutResult = scene.device->CreateParameterLayout(material->layout);
        if (!frameLayoutResult) {
            return Fail("CreateParameterLayout(frame) failed", frameLayoutResult.error());
        }
        if (!materialLayoutResult) {
            return Fail("CreateParameterLayout(material) failed", materialLayoutResult.error());
        }
        frameLayout = std::move(*frameLayoutResult);
        materialLayout = std::move(*materialLayoutResult);

        std::vector<const renderer::ParameterLayout*> layouts = {&frameLayout, &materialLayout};
        if (bindless) {
            const renderer::ParameterBlockReflection* tables =
                reflection->reflection.FindBlockBySet(renderer::kTexturedMeshBindlessTableSet);
            if (tables == nullptr) {
                return Fail("the bindless shader has no table set");
            }
            renderer::BindlessTableDesc tableDesc;
            tableDesc.maxTextures = 2048;
            tableDesc.framesInFlight = scene.sync.GetFramesInFlight();
            auto tableResult = renderer::BindlessTable::Create(*scene.device, tables->layout, tableDesc);
            if (!tableResult) {
                return Fail("BindlessTable::Create failed", tableResult.error());
            }
            table = std::move(*tableResult);
            layouts.push_back(&table.GetLayout());
        }

        renderer::GraphicsPipelineDesc pipelineDesc{};
        pipelineDesc.vertex = {.module = &shader->module, .entryPoint = renderer::kTexturedMeshVertexEntry};
        pipelineDesc.fragment = {.module = &shader->module, .entryPoint = renderer::kTexturedMeshFragmentEntry};
        pipelineDesc.vertexStride = sizeof(renderer::TexturedVertex);
        pipelineDesc.vertexAttributes = renderer::kTexturedVertexAttributes;
        pipelineDesc.pushConstantSize = renderer::kTexturedMeshPushConstantSize;
        pipelineDesc.parameterLayouts = layouts;
        pipelineDesc.cullMode = renderer::CullMode::Back;
        pipelineDesc.depthTest = true;
        pipelineDesc.depthWrite = true;
        auto pipelineResult = scene.device->CreateGraphicsPipeline(scene.swapchain, pipelineDesc);
        if (!pipelineResult) {
            return Fail("CreateGraphicsPipeline failed", pipelineResult.error());
        }
        pipeline = std::move(*pipelineResult);
        return true;
    }

    void Teardown()
    {
        pipeline = renderer::GraphicsPipeline{};
        table = renderer::BindlessTable{};
        materialLayout = renderer::ParameterLayout{};
        frameLayout = renderer::ParameterLayout{};
    }
};

/// One material of a path: what set 1 holds.
struct Material {
    renderer::ParameterBlock block;
    renderer::Buffer indices; // bindless: the buffer behind the block's uniform buffer
};

bool MakeBoundMaterial(Scene& scene, Path& path, const renderer::Image& texture, Material& out)
{
    auto block = scene.device->CreateParameterBlock(path.materialLayout);
    if (!block) {
        return Fail("CreateParameterBlock(bound material) failed", block.error());
    }
    // The bound material's layout is a texture binding and a sampler binding, numbered by Slang.
    for (const renderer::DescriptorBindingDesc& binding : path.materialLayout.GetDesc().bindings) {
        if (binding.type == renderer::DescriptorType::SampledImage) {
            if (auto r = block->SetTexture(binding.binding, texture); !r) {
                return Fail("SetTexture failed", r.error());
            }
        } else if (binding.type == renderer::DescriptorType::Sampler) {
            if (auto r = block->SetSampler(binding.binding, scene.sampler); !r) {
                return Fail("SetSampler failed", r.error());
            }
        }
    }
    out.block = std::move(*block);
    return true;
}

bool MakeBindlessMaterial(
    Scene& scene, Path& path, renderer::TextureHandle texture, renderer::SamplerHandle sampler, Material& out
)
{
    renderer::BufferDesc bufferDesc{};
    bufferDesc.size = sizeof(renderer::TexturedMeshBindlessMaterial);
    bufferDesc.usage = renderer::BufferUsage::UniformBuffer;
    bufferDesc.memoryUsage = renderer::BufferMemoryUsage::CpuToGpu;
    auto buffer = scene.device->CreateBuffer(bufferDesc);
    if (!buffer) {
        return Fail("CreateBuffer (material indices) failed", buffer.error());
    }
    const renderer::TexturedMeshBindlessMaterial data{.albedoTexture = texture.index, .albedoSampler = sampler.index};
    if (auto r = buffer->Write(&data, sizeof(data)); !r) {
        return Fail("Buffer::Write (material indices) failed", r.error());
    }
    auto block = scene.device->CreateParameterBlock(path.materialLayout);
    if (!block) {
        return Fail("CreateParameterBlock(bindless material) failed", block.error());
    }
    if (auto r = block->SetBuffer(path.materialUniformBinding, *buffer); !r) {
        return Fail("SetBuffer (material indices) failed", r.error());
    }
    out.indices = std::move(*buffer);
    out.block = std::move(*block);
    return true;
}

/// Draws one frame with `material` and, if the surface allows, verifies the pixels against
/// `expected`; `pixelsOut` receives the readback.
bool DrawAndVerify(
    Scene& scene,
    const DummyWindow& window,
    Path& path,
    const Material& material,
    const TextureSpec& expected,
    const std::string& label,
    Pixels* pixelsOut,
    bool& pixelChecks
)
{
    BoundSet sets[2] = {
        {.set = renderer::kTexturedMeshMaterialSet, .block = &material.block},
        {.set = renderer::kTexturedMeshBindlessTableSet, .block = &path.table.GetParameterBlock()},
    };
    const std::size_t setCount = path.bindless ? 2U : 1U;
    bool captured = false;
    if (!scene.RenderFrame(
            window,
            path.pipeline,
            path.frameLayout,
            path.frameUniformBinding,
            std::span<const BoundSet>(sets, setCount),
            path.bindless ? &path.table : nullptr,
            captured
        )) {
        return false;
    }
    if (!captured) {
        pixelChecks = false;
        return true;
    }
    Pixels pixels;
    if (!scene.ReadPixels(pixels)) {
        return false;
    }
    if (!VerifyPixels(pixels, expected, label)) {
        return false;
    }
    if (pixelsOut != nullptr) {
        *pixelsOut = std::move(pixels);
    }
    return true;
}

/// The frames every path runs: materials A and B alternate; the first frame of each is kept.
bool RunAlternation(
    Scene& scene,
    const DummyWindow& window,
    Path& path,
    const Material& a,
    const Material& b,
    Pixels& firstA,
    Pixels& firstB,
    bool& pixelChecks
)
{
    const char* const pathName = path.bindless ? "bindless" : "bound";
    for (int i = 0; i < 8; ++i) {
        const bool useA = i % 2 == 0;
        const std::string label = std::string(pathName) + " frame " + std::to_string(i) + (useA ? " (A)" : " (B)");
        Pixels* keep = nullptr;
        if (i < 2) {
            keep = i == 0 ? &firstA : &firstB;
        }
        if (!DrawAndVerify(scene, window, path, useA ? a : b, useA ? kTextureA : kTextureB, label, keep, pixelChecks)) {
            return false;
        }
    }
    return true;
}

/// Bindless only: swap the texture behind material A without touching the material.
bool RunHotSwap(
    Scene& scene,
    const DummyWindow& window,
    Path& path,
    const Material& a,
    const Material& b,
    renderer::TextureHandle handleA,
    bool& pixelChecks
)
{
    renderer::Image textureC;
    if (!scene.MakeTexture(kTextureC, textureC)) {
        return false;
    }
    if (auto r = path.table.Unregister(handleA); !r) {
        return Fail("Unregister(texture A) failed", r.error());
    }
    if (path.table.IsAlive(handleA)) {
        return Fail("an unregistered handle is still alive");
    }
    if (path.table.GetPendingCount() != 1) {
        return Fail("the retired slot is not waiting for its retirement");
    }

    // While the slot is retired, frames keep drawing with material B (material A must not be used
    // from here on). After framesInFlight frames the slot may be reused.
    for (std::uint32_t i = 0; i < scene.sync.GetFramesInFlight(); ++i) {
        if (!DrawAndVerify(scene, window, path, b, kTextureB, "hot-swap: B while A is retired", nullptr, pixelChecks)) {
            return false;
        }
    }
    if (path.table.GetPendingCount() != 0) {
        return Fail("the retirement has not passed after framesInFlight frames");
    }
    auto handleC = path.table.RegisterTexture(textureC);
    if (!handleC) {
        return Fail("RegisterTexture(texture C) failed", handleC.error());
    }
    if (handleC->index != handleA.index || handleC->generation != handleA.generation + 1) {
        return Fail("texture C did not reuse A's slot with the next generation");
    }
    if (path.table.IsAlive(handleA) || !path.table.IsAlive(*handleC)) {
        return Fail("stale/new handle liveness is wrong after the slot was reused");
    }

    // Material A still holds A's old index - and now shows texture C. B is unaffected.
    for (int i = 0; i < 4; ++i) {
        if (!DrawAndVerify(
                scene, window, path, a, kTextureC, "hot-swap: A shows the new texture", nullptr, pixelChecks
            )) {
            return false;
        }
        if (!DrawAndVerify(scene, window, path, b, kTextureB, "hot-swap: B after the swap", nullptr, pixelChecks)) {
            return false;
        }
    }
    scene.device->WaitIdle(); // texture C must outlive the frames that sample it
    return true;
}

#endif

} // namespace

namespace {

// The whole scenario; 0 on success. It prints what failed.
int RunScenario()
{
#if !defined(_WIN32) && !defined(__linux__)
    std::fprintf(stderr, "bindless_cube_test: no dummy window implementation for this platform\n");
    return 1;
#else
    DummyWindow window;
    if (!window.IsValid()) {
        std::fprintf(stderr, "failed to create dummy test window\n");
        return 1;
    }

    Scene scene;
    if (!scene.Build(window)) {
        return 1;
    }
    const renderer::BindlessCapabilities caps = scene.device->GetBindlessCapabilities();
    std::printf(
        "device: %s, validation %s, bindless %s\n",
        std::string(scene.device->GetDeviceName()).c_str(),
        scene.device->IsValidationEnabled() ? "ON" : "off",
        caps.supported ? "supported" : "not supported"
    );
    if (EnvFlagSet("CV_RENDERER_NO_BINDLESS") && caps.supported) {
        std::fprintf(stderr, "CV_RENDERER_NO_BINDLESS is set but the device reports bindless support\n");
        return 1;
    }

    renderer::Image textureA;
    renderer::Image textureB;
    if (!scene.MakeTexture(kTextureA, textureA) || !scene.MakeTexture(kTextureB, textureB)) {
        return 1;
    }

    bool pixelChecks = true;
    Pixels boundA;
    Pixels boundB;
    Pixels bindlessA;
    Pixels bindlessB;
    bool ok = true;

    // ---- The bound (M5) path: every device ----
    {
        Path path;
        Material materialA;
        Material materialB;
        ok = path.Build(scene, false) && MakeBoundMaterial(scene, path, textureA, materialA) &&
             MakeBoundMaterial(scene, path, textureB, materialB) &&
             RunAlternation(scene, window, path, materialA, materialB, boundA, boundB, pixelChecks);
        scene.device->WaitIdle();
        materialA = Material{};
        materialB = Material{};
        path.Teardown();
    }

    // ---- The bindless path: devices with descriptor indexing ----
    if (ok && caps.supported) {
        Path path;
        Material materialA;
        Material materialB;
        ok = path.Build(scene, true);
        if (ok) {
            auto s = path.table.RegisterSampler(scene.sampler);
            auto ta = path.table.RegisterTexture(textureA);
            auto tb = path.table.RegisterTexture(textureB);
            if (!s || !ta || !tb) {
                ok = Fail("registering the textures and the sampler failed");
            } else {
                auto samplerHandle = *s;
                auto handleA = *ta;
                ok = MakeBindlessMaterial(scene, path, *ta, samplerHandle, materialA) &&
                     MakeBindlessMaterial(scene, path, *tb, samplerHandle, materialB) &&
                     RunAlternation(scene, window, path, materialA, materialB, bindlessA, bindlessB, pixelChecks) &&
                     RunHotSwap(scene, window, path, materialA, materialB, handleA, pixelChecks);
            }
        }
        scene.device->WaitIdle();
        materialA = Material{};
        materialB = Material{};
        path.Teardown();
    } else if (ok) {
        std::printf("note: bindless is not available - only the bound (fallback) path was drawn and verified\n");
    }

    if (ok && pixelChecks && caps.supported) {
        if (boundA.bytes != bindlessA.bytes || boundB.bytes != bindlessB.bytes || boundA.bytes.empty()) {
            ok = Fail("the bound and the bindless path did not draw identical images");
        } else {
            std::printf("the bound and the bindless path draw identical images\n");
        }
    }
    if (ok && !pixelChecks) {
        std::printf("note: this surface does not allow reading images back - pixel checks skipped\n");
    }

    textureA = renderer::Image{};
    textureB = renderer::Image{};
    scene.device->WaitIdle();
    scene.ring = renderer::UniformRing{};
    scene.readback = renderer::Buffer{};
    scene.sampler = renderer::Sampler{};
    scene.indexBuffer = renderer::Buffer{};
    scene.vertexBuffer = renderer::Buffer{};
    scene.sync = renderer::FrameSync{};
    scene.swapchain = renderer::Swapchain{};
    scene.surface = renderer::Surface{};
    scene.device->Shutdown();
    scene.device.reset();

    if (!ok) {
        return 1;
    }
    if (renderer::ValidationErrorCount() != 0) {
        std::fprintf(stderr, "the validation layer reported errors (see the [vulkan] lines above)\n");
        return 1;
    }
    std::printf("bindless cube OK\n");
    return 0;
#endif
}

} // namespace

TEST(BindlessCube, Scenario)
{
    EXPECT_EQ(RunScenario(), 0) << "see the output above";
}
