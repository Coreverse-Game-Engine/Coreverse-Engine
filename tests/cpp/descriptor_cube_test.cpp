// Renderer M5 proof, part 3 - the whole descriptor path, checked pixel by pixel:
//
//   Slang textured_mesh shader (built in) -> reflection -> ParameterLayouts -> pipeline with two
//   descriptor sets -> a long-lived material ParameterBlock (2x2 texture + sampler) and, every
//   frame, a ParameterBlock from the frame's own pool whose uniform buffer points into a
//   UniformRing slice (camera matrix + tint) -> BindParameterBlock() x2 + push constants (model
//   matrix) -> draw -> CopySwapchainImageToBuffer() -> the pixels are compared with what the
//   texture, the tint and the clear color say they must be.
//
// It also checks what only a frame loop can show: the per-frame pools and the uniform ring are
// recycled correctly when an in-flight slot comes round again (alternating tints over many
// frames, 100 extra blocks in one frame to force the frame pool to grow), a destroyed
// ParameterLayout does not hurt the pipeline or the blocks made from it, and misuse of
// BindParameterBlock()/CopySwapchainImageToBuffer()/pipeline creation is reported, not recorded.
//
// The validation layer turns any mistake in layouts, descriptor writes or barriers into a failing
// test; CV_REQUIRE_VALIDATION=1 (CI) also fails when the layer is not running. A device without
// Vulkan 1.3 dynamic rendering reports Unsupported and the test skips itself; a surface that does
// not allow reading images back skips the pixel checks.

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <gtest/gtest.h>
#include <iterator>
#include <memory>
#include <numbers>
#include <string>
#include <utility>
#include <vector>

#include "cv-math/Math.hpp"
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
        wc.lpszClassName = L"CoreverseDescriptorCubeTestWindow";
        RegisterClassW(&wc);

        hwnd = CreateWindowExW(
            0,
            wc.lpszClassName,
            L"Coreverse descriptor cube test",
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

constexpr int kSkipExitCode = 0;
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

/// True when `result` is an error whose message contains `needle`.
template <typename T>
bool Refused(const std::expected<T, renderer::RenderError>& result, const char* needle, const char* what)
{
    if (result) {
        return Fail(std::string(what) + " was accepted");
    }
    if (result.error().detail.find(needle) == std::string::npos) {
        return Fail(std::string(what) + ": message '" + result.error().detail + "' does not mention '" + needle + "'");
    }
    return true;
}

namespace m = cv_math;

/// What one frame draws.
struct FrameSpec {
    float tint[4] = {1.0F, 1.0F, 1.0F, 1.0F};
    float modelYaw = 0.0F; ///< Radians around +Y; pi shows the cube's back face instead.
};

struct Rgb {
    float r;
    float g;
    float b;
};

constexpr renderer::ClearColor kClear{.r = 0.05F, .g = 0.05F, .b = 0.08F, .a = 1.0F};
// The texture: row 0 (top) red, green; row 1 blue, yellow - one texel per quadrant of a face.
constexpr std::uint8_t kTexels[16] = {
    255,
    0,
    0,
    255,
    0,
    255,
    0,
    255, // red, green
    0,
    0,
    255,
    255,
    255,
    255,
    0,
    255, // blue, yellow
};
constexpr Rgb kQuadrantColor[4] = {
    {.r = 1, .g = 0, .b = 0},
    {.r = 0, .g = 1, .b = 0},
    {.r = 0, .g = 0, .b = 1},
    {.r = 1, .g = 1, .b = 0},
}; // top-left, top-right, bottom-left, bottom-right

float EncodeSrgb(float linear)
{
    return linear <= 0.0031308F ? 12.92F * linear : (1.055F * std::pow(linear, 1.0F / 2.4F)) - 0.055F;
}

struct Scene {
    std::unique_ptr<renderer::RenderDevice> device; // declared first: destroyed last
    renderer::Surface surface;
    renderer::Swapchain swapchain;
    renderer::FrameSync sync;
    renderer::Buffer vertexBuffer;
    renderer::Buffer indexBuffer;
    renderer::Buffer readback;
    renderer::Image texture;
    renderer::Sampler sampler;
    renderer::ParameterLayout frameLayout; // kept: the per-frame blocks are allocated against it
    renderer::ParameterBlock materialBlock;
    renderer::UniformRing ring;
    renderer::GraphicsPipeline pipeline;
    renderer::ParameterBlockReflection frameInfo;
    unsigned frameCounter = 0;

    bool Build(const DummyWindow& window, bool& unsupported)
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

        // Geometry, texture and sampler.
        if (!UploadStatic()) {
            return false;
        }

        // The shader and its reflection -> layouts.
        const renderer::ShaderLoader loader(*device);
        auto shader = loader.Load(renderer::kTexturedMeshShaderName);
        if (!shader) {
            return Fail("ShaderLoader::Load(textured_mesh) failed", shader.error());
        }
        auto reflection = loader.LoadReflection(renderer::kTexturedMeshShaderName);
        if (!reflection) {
            return Fail("ShaderLoader::LoadReflection(textured_mesh) failed", reflection.error());
        }
        const renderer::ParameterBlockReflection* frame =
            reflection->reflection.FindBlockBySet(renderer::kTexturedMeshFrameSet);
        const renderer::ParameterBlockReflection* material =
            reflection->reflection.FindBlockBySet(renderer::kTexturedMeshMaterialSet);
        if (frame == nullptr || material == nullptr || !frame->hasUniformData ||
            material->layout.bindings.size() != 2) {
            return Fail("unexpected textured_mesh reflection");
        }
        frameInfo = *frame;

        auto frameLayoutResult = device->CreateParameterLayout(frame->layout);
        auto materialLayoutResult = device->CreateParameterLayout(material->layout);
        if (!frameLayoutResult) {
            return Fail("CreateParameterLayout(frame) failed", frameLayoutResult.error());
        }
        if (!materialLayoutResult) {
            return Fail("CreateParameterLayout(material) failed", materialLayoutResult.error());
        }
        frameLayout = std::move(*frameLayoutResult);
        renderer::ParameterLayout materialLayout = std::move(*materialLayoutResult);

        // The long-lived material block: texture + sampler, written once.
        auto materialResult = device->CreateParameterBlock(materialLayout);
        if (!materialResult) {
            return Fail("CreateParameterBlock(material) failed", materialResult.error());
        }
        materialBlock = std::move(*materialResult);
        // An unwritten block must not be bindable; checked in CheckBindMisuse(), here it is filled in.
        for (const renderer::DescriptorBindingDesc& binding : material->layout.bindings) {
            if (binding.type == renderer::DescriptorType::SampledImage) {
                if (auto r = materialBlock.SetTexture(binding.binding, texture); !r) {
                    return Fail("SetTexture failed", r.error());
                }
            } else if (binding.type == renderer::DescriptorType::Sampler) {
                if (auto r = materialBlock.SetSampler(binding.binding, sampler); !r) {
                    return Fail("SetSampler failed", r.error());
                }
            }
        }

        // Pipeline with two descriptor sets: element N of parameterLayouts is set N.
        const renderer::ParameterLayout* layouts[] = {&frameLayout, &materialLayout};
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
        auto pipelineResult = device->CreateGraphicsPipeline(swapchain, pipelineDesc);
        if (!pipelineResult) {
            if (pipelineResult.error().code == renderer::RenderErrorCode::Unsupported) {
                unsupported = true;
            }
            return Fail("CreateGraphicsPipeline failed", pipelineResult.error());
        }
        pipeline = std::move(*pipelineResult);

        // The pipeline copied what it needs, and the material block holds its own reference: the
        // material layout object can go now (the validation layer checks that nothing breaks).
        materialLayout = renderer::ParameterLayout{};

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

    bool UploadStatic()
    {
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

        renderer::ImageDesc imageDesc{};
        imageDesc.width = 2;
        imageDesc.height = 2;
        imageDesc.format = renderer::ImageFormat::Rgba8Unorm;
        imageDesc.usage = renderer::ImageUsage::Sampled | renderer::ImageUsage::TransferDst;
        auto imageResult = device->CreateImage(imageDesc);
        if (!imageResult) {
            return Fail("CreateImage failed", imageResult.error());
        }
        texture = std::move(*imageResult);
        if (auto r = device->UploadImage(texture, kTexels, sizeof(kTexels)); !r) {
            return Fail("UploadImage failed", r.error());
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
        return true;
    }

    void Teardown()
    {
        if (device) {
            device->WaitIdle();
        }
        readback = renderer::Buffer{};
        ring = renderer::UniformRing{};
        pipeline = renderer::GraphicsPipeline{};
        materialBlock = renderer::ParameterBlock{};
        frameLayout = renderer::ParameterLayout{};
        sampler = renderer::Sampler{};
        texture = renderer::Image{};
        indexBuffer = renderer::Buffer{};
        vertexBuffer = renderer::Buffer{};
        sync = renderer::FrameSync{};
        swapchain = renderer::Swapchain{};
        surface = renderer::Surface{};
        if (device) {
            device->Shutdown();
            device.reset();
        }
    }

    /// Records, submits and presents one frame; copies the result into `readback` when
    /// `capture` is set. `extraBlocks` per-frame blocks are allocated on top (never bound), to make
    /// the frame pool grow beyond one pool.
    bool
    RenderFrame(const DummyWindow& window, const FrameSpec& spec, bool capture, bool& captured, int extraBlocks = 0)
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

        const renderer::Extent2D extent = swapchain.GetExtent();
        const float aspect = static_cast<float>(extent.width) / static_cast<float>(extent.height);
        const m::Mat4 model = m::Mat4::fromRotationY(spec.modelYaw);
        const m::Mat4 view = m::Mat4::lookAtRh(
            {.x = 0.0F, .y = 0.0F, .z = 5.0F}, {.x = 0.0F, .y = 0.0F, .z = 0.0F}, {.x = 0.0F, .y = 1.0F, .z = 0.0F}
        );
        const m::Mat4 proj = m::Mat4::perspectiveRh(1.0471976F, aspect, 0.1F, 100.0F);
        const m::Mat4 viewProjection = proj * view;

        renderer::TexturedMeshFrameParams params{};
        std::copy_n(viewProjection.data(), 16, params.viewProjection);
        std::copy_n(spec.tint, 4, params.tint);

        ring.BeginFrame(frame.frameIndex);
        auto slice = ring.Push(params);
        if (!slice) {
            return Fail("UniformRing::Push failed", slice.error());
        }
        auto frameBlock = sync.AllocateParameterBlock(frame, frameLayout);
        if (!frameBlock) {
            return Fail("FrameSync::AllocateParameterBlock failed", frameBlock.error());
        }
        if (auto r = frameBlock->SetBuffer(frameInfo.uniformBinding, *slice->buffer, slice->offset, slice->size); !r) {
            return Fail("SetBuffer (frame block) failed", r.error());
        }
        std::vector<renderer::ParameterBlock> extra;
        for (int i = 0; i < extraBlocks; ++i) {
            auto block = sync.AllocateParameterBlock(frame, frameLayout);
            if (!block) {
                return Fail("FrameSync::AllocateParameterBlock (extra) failed", block.error());
            }
            if (auto r = block->SetBuffer(frameInfo.uniformBinding, *slice->buffer, slice->offset, slice->size); !r) {
                return Fail("SetBuffer (extra block) failed", r.error());
            }
            extra.push_back(std::move(*block));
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
        if (frameCounter == 0 && !CheckBindMisuse(cb)) {
            return false;
        }
        if (auto r = cb.BindParameterBlock(pipeline, renderer::kTexturedMeshFrameSet, *frameBlock); !r) {
            return Fail("BindParameterBlock(frame) failed", r.error());
        }
        if (auto r = cb.BindParameterBlock(pipeline, renderer::kTexturedMeshMaterialSet, materialBlock); !r) {
            return Fail("BindParameterBlock(material) failed", r.error());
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
        if (capture) {
            auto copied = cb.CopySwapchainImageToBuffer(swapchain, frame.imageIndex, readback);
            if (copied) {
                captured = true;
            } else if (copied.error().code != renderer::RenderErrorCode::Unsupported) {
                return Fail("CopySwapchainImageToBuffer failed", copied.error());
            }
        }
        if (auto r = cb.End(); !r) {
            return Fail("CommandBuffer::End failed", r.error());
        }
        auto end = sync.EndFrame(swapchain, frame);
        if (!end) {
            return Fail("EndFrame failed", end.error());
        }
        ++frameCounter;
        return true;
    }

    /// Misuse of the new recording calls is refused with a message (nothing reaches the driver).
    bool CheckBindMisuse(renderer::CommandBuffer& cb) const
    {
        // A block nobody wrote to.
        auto persistentUnwritten = device->CreateParameterBlock(frameLayout);
        if (!persistentUnwritten) {
            return Fail("CreateParameterBlock (misuse test) failed", persistentUnwritten.error());
        }
        bool ok = true;
        ok &= Refused(
            cb.BindParameterBlock(pipeline, 0, *persistentUnwritten),
            "never written",
            "binding a block with unwritten bindings"
        );
        ok &= Refused(
            cb.BindParameterBlock(pipeline, 2, materialBlock),
            "does not exist",
            "binding to a set the pipeline does not have"
        );
        ok &= Refused(
            cb.BindParameterBlock(pipeline, 0, materialBlock),
            "not compatible",
            "binding a material block as the frame set"
        );
        ok &= Refused(
            cb.BindParameterBlock(pipeline, 0, renderer::ParameterBlock{}), "valid", "binding an invalid block"
        );
        ok &= Refused(
            cb.BindParameterBlock(renderer::GraphicsPipeline{}, 0, materialBlock),
            "valid",
            "binding with an invalid pipeline"
        );

        // Readback misuse: a buffer that is too small / not a transfer destination.
        // (not named `small`: <windows.h> defines that as a macro)
        renderer::BufferDesc tinyDesc{};
        tinyDesc.size = 16;
        tinyDesc.usage = renderer::BufferUsage::TransferDst;
        tinyDesc.memoryUsage = renderer::BufferMemoryUsage::GpuToCpu;
        auto tooSmall = device->CreateBuffer(tinyDesc);
        renderer::BufferDesc noTransfer{};
        noTransfer.size = readback.GetSize();
        noTransfer.usage = renderer::BufferUsage::VertexBuffer;
        noTransfer.memoryUsage = renderer::BufferMemoryUsage::GpuToCpu;
        auto notDst = device->CreateBuffer(noTransfer);
        if (tooSmall && notDst) {
            ok &= Refused(
                cb.CopySwapchainImageToBuffer(swapchain, 0, *tooSmall),
                "needs",
                "a readback into a buffer that is too small"
            );
            ok &= Refused(
                cb.CopySwapchainImageToBuffer(swapchain, 0, *notDst),
                "TransferDst",
                "a readback into a buffer without TransferDst"
            );
        }
        ok &= Refused(
            cb.CopySwapchainImageToBuffer(swapchain, 99, readback),
            "valid",
            "a readback of an image index that does not exist"
        );
        return ok;
    }
};

/// Pixel at (x, y) of the readback as linear-agnostic 0..255 RGB.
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

bool NearlyEqual(const int actual[3], const Rgb& linear, const Pixels& pixels, const char* what)
{
    const float channels[3] = {linear.r, linear.g, linear.b};
    for (int c = 0; c < 3; ++c) {
        const float stored = pixels.IsSrgb() ? EncodeSrgb(channels[c]) : channels[c];
        const int expected = static_cast<int>(std::lround(std::clamp(stored, 0.0F, 1.0F) * 255.0F));
        if (std::abs(actual[c] - expected) > 3) {
            std::fprintf(
                stderr,
                "%s: channel %d is %d, expected %d (actual %d,%d,%d)\n",
                what,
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

/// Checks the four texture quadrants on the cube's face, the clear color around it, and tint.
bool VerifyPixels(const Pixels& pixels, const FrameSpec& spec, const char* label)
{
    const std::uint32_t cx = pixels.width / 2;
    const std::uint32_t cy = pixels.height / 2;
    // The face spans about +-16% of the width around the center; its quadrants are half that far out.
    const auto d = static_cast<std::uint32_t>(std::lround(0.08 * static_cast<double>(pixels.width)));
    const std::uint32_t xs[4] = {cx - d, cx + d, cx - d, cx + d};
    const std::uint32_t ys[4] = {cy - d, cy - d, cy + d, cy + d};
    static const char* const kNames[4] = {"top-left", "top-right", "bottom-left", "bottom-right"};
    for (int q = 0; q < 4; ++q) {
        int actual[3];
        pixels.At(xs[q], ys[q], actual);
        const Rgb expected{
            .r = kQuadrantColor[q].r * spec.tint[0],
            .g = kQuadrantColor[q].g * spec.tint[1],
            .b = kQuadrantColor[q].b * spec.tint[2],
        };
        const std::string what = std::string(label) + ": " + kNames[q] + " quadrant";
        if (!NearlyEqual(actual, expected, pixels, what.c_str())) {
            return false;
        }
    }
    // Corners are clear color (the cube is much smaller than the window).
    const std::uint32_t cornersX[2] = {2, pixels.width - 3};
    const std::uint32_t cornersY[2] = {2, pixels.height - 3};
    for (const std::uint32_t x : cornersX) {
        for (const std::uint32_t y : cornersY) {
            int actual[3];
            pixels.At(x, y, actual);
            if (!NearlyEqual(
                    actual,
                    Rgb{.r = kClear.r, .g = kClear.g, .b = kClear.b},
                    pixels,
                    (std::string(label) + ": background").c_str()
                )) {
                return false;
            }
        }
    }
    return true;
}

bool ReadPixels(Scene& scene, Pixels& out)
{
    scene.device->WaitIdle();
    const renderer::Extent2D extent = scene.swapchain.GetExtent();
    out.width = extent.width;
    out.height = extent.height;
    out.format = scene.swapchain.GetFormat();
    if (out.format == renderer::SwapchainFormat::Other) {
        return Fail("the swapchain format is not one of the 8-bit formats the test understands");
    }
    out.bytes.resize(static_cast<std::size_t>(extent.width) * extent.height * 4);
    if (auto r = scene.readback.Read(out.bytes.data(), out.bytes.size()); !r) {
        return Fail("Buffer::Read (readback) failed", r.error());
    }
    return true;
}

#endif

} // namespace

namespace {

// The whole scenario; 0 on success. It prints what failed.
int RunScenario()
{
#if !defined(_WIN32) && !defined(__linux__)
    std::fprintf(stderr, "descriptor_cube_test: no dummy window implementation for this platform\n");
    return 1;
#else
    DummyWindow window;
    if (!window.IsValid()) {
        std::fprintf(stderr, "failed to create dummy test window\n");
        return 1;
    }

    Scene scene;
    bool unsupported = false;
    if (!scene.Build(window, unsupported)) {
        scene.Teardown();
        if (unsupported) {
            std::printf("descriptor_cube_test: SKIPPED - the device has no Vulkan 1.3 dynamic rendering\n");
            return kSkipExitCode;
        }
        return 1;
    }
    std::printf(
        "device: %s, validation %s\n",
        std::string(scene.device->GetDeviceName()).c_str(),
        scene.device->IsValidationEnabled() ? "ON" : "off"
    );

    // Pipeline creation misuse: a null entry and an invalid layout in parameterLayouts.
    {
        const renderer::ShaderLoader loader(*scene.device);
        auto shader = loader.Load(renderer::kTexturedMeshShaderName);
        const renderer::ParameterLayout invalidLayout;
        const renderer::ParameterLayout* withNull[] = {nullptr};
        const renderer::ParameterLayout* withInvalid[] = {&invalidLayout};
        renderer::GraphicsPipelineDesc desc{};
        if (shader) {
            desc.vertex = {.module = &shader->module, .entryPoint = renderer::kTexturedMeshVertexEntry};
            desc.fragment = {.module = &shader->module, .entryPoint = renderer::kTexturedMeshFragmentEntry};
            desc.vertexStride = sizeof(renderer::TexturedVertex);
            desc.vertexAttributes = renderer::kTexturedVertexAttributes;
            desc.pushConstantSize = renderer::kTexturedMeshPushConstantSize;
            desc.parameterLayouts = withNull;
            if (!Refused(
                    scene.device->CreateGraphicsPipeline(scene.swapchain, desc),
                    "parameterLayouts",
                    "a null entry in parameterLayouts"
                )) {
                scene.Teardown();
                return 1;
            }
            desc.parameterLayouts = withInvalid;
            if (!Refused(
                    scene.device->CreateGraphicsPipeline(scene.swapchain, desc),
                    "parameterLayouts",
                    "an invalid layout in parameterLayouts"
                )) {
                scene.Teardown();
                return 1;
            }
        }
    }

    // Frame 0: identity model, white tint, with 100 extra per-frame blocks (the frame pool grows).
    // Frames 1..8: alternating tints, so every in-flight slot, pool and ring region is reused.
    bool pixelChecksSkipped = false;
    const FrameSpec specs[] = {
        {.tint = {1.0F, 1.0F, 1.0F, 1.0F}, .modelYaw = 0.0F},
        {.tint = {0.5F, 0.5F, 0.5F, 1.0F}, .modelYaw = 0.0F},
        {
            .tint = {1.0F, 1.0F, 1.0F, 1.0F},
            .modelYaw = std::numbers::pi_v<float>,
        }, // the back face: same picture, other vertices
        {.tint = {0.25F, 1.0F, 0.5F, 1.0F}, .modelYaw = 0.0F},
        {.tint = {1.0F, 1.0F, 1.0F, 1.0F}, .modelYaw = 0.0F},
        {.tint = {0.5F, 0.5F, 0.5F, 1.0F}, .modelYaw = 0.0F},
        {.tint = {1.0F, 0.5F, 1.0F, 1.0F}, .modelYaw = 0.0F},
        {.tint = {1.0F, 1.0F, 1.0F, 1.0F}, .modelYaw = std::numbers::pi_v<float>},
        {.tint = {0.5F, 0.5F, 0.5F, 1.0F}, .modelYaw = 0.0F},
    };
    int index = 0;
    for (const FrameSpec& spec : specs) {
        bool captured = false;
        if (!scene.RenderFrame(window, spec, true, captured, index == 0 ? 100 : 0)) {
            scene.Teardown();
            return 1;
        }
        if (!captured) {
            pixelChecksSkipped = true;
            ++index;
            continue;
        }
        Pixels pixels;
        if (!ReadPixels(scene, pixels)) {
            scene.Teardown();
            return 1;
        }
        const std::string label = "frame " + std::to_string(index);
        if (!VerifyPixels(pixels, spec, label.c_str())) {
            scene.Teardown();
            return 1;
        }
        ++index;
    }
    if (pixelChecksSkipped) {
        std::printf("note: this surface does not allow reading images back - pixel checks skipped\n");
    } else {
        std::printf("verified the pixels of %d frames\n", index);
    }

    scene.Teardown();

    if (renderer::ValidationErrorCount() != 0) {
        std::fprintf(stderr, "the validation layer reported errors (see the [vulkan] lines above)\n");
        return 1;
    }
    std::printf("descriptor cube OK\n");
    return 0;
#endif
}

} // namespace

TEST(DescriptorCube, Scenario)
{
    EXPECT_EQ(RunScenario(), 0) << "see the output above";
}
