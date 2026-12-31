// Renderer M7 proof, part 4 - the textured mesh drawn with shader and texture files loaded through the REAL Rust
// VFS (cv_ffi::vfs, Development mode, a temporary project directory) and renderer_vfs's readers - the exact
// setup of `editor --project` and `coreverse-runtime --project`:
//
//   1. the VFS is not initialized yet: every read fails, the pass falls back to the built-in shader and
//      texture, names the files in its reasons, and still draws;
//   2. the VFS is open but the project has no files: the same fallback;
//   3. the project has the textured-mesh shaders and a texture: the pass uses ALL of them (origin Loaded, no
//      reasons) and the cube shows the file's four colour quadrants - on the bound and on the bindless path;
//   4. a damaged texture file, then a damaged shader file: back to the built-ins with a reason, then, with the
//      files restored, Loaded again (nothing is cached across pass creations);
//   5. a lost device and the rebuild on a new device: the project's files are loaded again.
//
// Needs a display (the dummy window) and a GPU, like the other pass tests; CV_REQUIRE_VALIDATION=1 makes a
// missing validation layer fail it.

#include <algorithm>
#include <cstring>
#include <filesystem>
#include <gtest/gtest.h>
#include <random>

#include "ProjectAssets.hpp"
#include "TexturedMeshHarness.hpp"
#include "cv-ffi/Vfs.hpp"
#include "renderer_vfs/VfsShaderReader.hpp"
#include "renderer_vfs/VfsTextureReader.hpp"

namespace {

#if defined(_WIN32) || defined(__linux__)

namespace fs = std::filesystem;
using namespace cv_test;

class TempDirGuard
{
public:
    TempDirGuard()
    {
        std::random_device rd;
        std::mt19937_64 gen(rd());
        std::uniform_int_distribution<std::uint64_t> dist;
        m_path = fs::temp_directory_path() / ("coreverse_textured_mesh_vfs_test_" + std::to_string(dist(gen)));
        fs::create_directories(m_path);
    }
    // only allocation failure can throw here; terminating is acceptable
    // NOLINTNEXTLINE(bugprone-exception-escape)
    ~TempDirGuard()
    {
        std::error_code ec;
        fs::remove_all(m_path, ec);
    }
    TempDirGuard(const TempDirGuard&) = delete;
    TempDirGuard& operator=(const TempDirGuard&) = delete;
    [[nodiscard]] const fs::path& path() const
    {
        return m_path;
    }

private:
    fs::path m_path;
};

renderer::TexturedMeshPassDesc VfsDesc(bool allowBindless)
{
    renderer::TexturedMeshPassDesc desc;
    desc.shaderReader = renderer_vfs::MakeVfsShaderReader();
    desc.textureReader = renderer_vfs::MakeVfsTextureReader();
    desc.allowBindless = allowBindless;
    return desc;
}

bool ReasonMentions(const renderer::TexturedMeshPass& pass, const char* text)
{
    return std::ranges::any_of(pass.GetFallbackReasons(), [&](const auto& reason) {
        return reason.find(text) != std::string::npos;
    });
}

bool BuildAndDraw(
    Scene& scene,
    const DummyWindow& window,
    const renderer::TexturedMeshPassDesc& desc,
    Pixels& pixels,
    bool& pixelChecks
)
{
    return RunCase(scene, window, desc, pixels, pixelChecks);
}

bool RunAll(const DummyWindow& window, const fs::path& project)
{
    auto holder = std::make_unique<Scene>();
    if (!holder->Build(window)) {
        return false;
    }
    const bool bindlessAvailable = holder->device->GetBindlessCapabilities().supported;
    bool pixelChecks = true;
    Pixels pixels;

    // ---- 1. the VFS is not initialized ----
    if (!BuildAndDraw(*holder, window, VfsDesc(true), pixels, pixelChecks)) {
        return Fail("the pass failed without an initialized VFS instead of falling back");
    }
    {
        const auto& pass = holder->pass;
        if (!Expect(
                pass.GetShaderOrigin() == renderer::ShaderOrigin::Builtin &&
                    pass.GetTextureOrigin() == renderer::TextureOrigin::Builtin && ReasonMentions(pass, "shaders/") &&
                    ReasonMentions(pass, "textures/checker.cvtex"),
                "without a VFS the pass should use the built-ins and name the files it could not read"
            )) {
            return false;
        }
    }

    // ---- 2. the VFS is open, the project is empty ----
    if (auto init = cv_ffi::vfs::Init(project.string(), cv_ffi::vfs::Mode::Development); !init) {
        return Fail("cv_ffi::vfs::Init failed: " + init.error());
    }
    if (!BuildAndDraw(*holder, window, VfsDesc(true), pixels, pixelChecks) ||
        !Expect(
            holder->pass.GetShaderOrigin() == renderer::ShaderOrigin::Builtin &&
                holder->pass.GetTextureOrigin() == renderer::TextureOrigin::Builtin &&
                !holder->pass.GetFallbackReasons().empty(),
            "an empty project should fall back to the built-ins with reasons"
        )) {
        return false;
    }

    // ---- 3. the project's files are used ----
    const std::uint8_t colors[4][3] = {{255, 0, 0}, {0, 255, 0}, {0, 0, 255}, {255, 255, 0}}; // == kTextureA
    const renderer::TextureData good = MakeQuadrantTexture(colors);
    if (!WriteTexturedMeshShaders(project) || !WriteTexture(project, "checker", good)) {
        return Fail("could not write the project's assets");
    }
    Pixels boundPixels;
    for (const bool bindless : {false, true}) {
        if (bindless && !bindlessAvailable) {
            continue;
        }
        Pixels got;
        if (!BuildAndDraw(*holder, window, VfsDesc(bindless), got, pixelChecks)) {
            return false;
        }
        const auto& pass = holder->pass;
        if (!Expect(
                pass.IsBindless() == bindless && pass.GetShaderOrigin() == renderer::ShaderOrigin::Loaded &&
                    pass.GetTextureOrigin() == renderer::TextureOrigin::Loaded && pass.GetFallbackReasons().empty(),
                std::string("the project's files were not all used on the ") + (bindless ? "bindless" : "bound") +
                    " path"
            )) {
            return false;
        }
        if (pixelChecks &&
            !VerifyPixels(got, kTextureA, bindless ? "project files, bindless" : "project files, bound")) {
            return false;
        }
        if (!bindless) {
            boundPixels = got;
        } else if (pixelChecks && got.bytes != boundPixels.bytes) {
            return Fail("the project's files draw differently on the bindless and the bound path");
        }
    }
    std::printf("project files used: shader + texture Loaded, picture verified\n");

    // ---- 4. damaged files, then restored ----
    if (!WriteFile(project / "Assets" / "textures" / "checker.cvtex", std::vector<std::byte>(100, std::byte{7}))) {
        return Fail("could not damage the texture file");
    }
    if (!BuildAndDraw(*holder, window, VfsDesc(true), pixels, pixelChecks) ||
        !Expect(
            holder->pass.GetTextureOrigin() == renderer::TextureOrigin::Builtin &&
                holder->pass.GetShaderOrigin() == renderer::ShaderOrigin::Loaded &&
                ReasonMentions(holder->pass, "textures/checker.cvtex"),
            "a damaged texture file should fall back to the built-in texture and keep the project's shader"
        )) {
        return false;
    }
    if (!WriteTexture(project, "checker", good) ||
        !WriteFile(
            project / "Assets" / "shaders" / "textured_mesh_bindless.spv", std::vector<std::byte>(64, std::byte{9})
        ) ||
        !WriteFile(project / "Assets" / "shaders" / "textured_mesh.spv", std::vector<std::byte>(64, std::byte{9}))) {
        return Fail("could not damage the shader files");
    }
    if (!BuildAndDraw(*holder, window, VfsDesc(true), pixels, pixelChecks) ||
        !Expect(
            holder->pass.GetShaderOrigin() == renderer::ShaderOrigin::Builtin &&
                holder->pass.GetTextureOrigin() == renderer::TextureOrigin::Loaded &&
                ReasonMentions(holder->pass, "textured_mesh"),
            "a damaged shader file should fall back to the built-in shader and keep the project's texture"
        )) {
        return false;
    }
    if (pixelChecks && !VerifyPixels(pixels, kTextureA, "damaged shader, project texture")) {
        return false;
    }
    if (!WriteTexturedMeshShaders(project) || !BuildAndDraw(*holder, window, VfsDesc(true), pixels, pixelChecks) ||
        !Expect(
            holder->pass.GetShaderOrigin() == renderer::ShaderOrigin::Loaded &&
                holder->pass.GetTextureOrigin() == renderer::TextureOrigin::Loaded &&
                holder->pass.GetFallbackReasons().empty(),
            "restored files were not used again"
        )) {
        return false;
    }
    std::printf("damaged files fall back with a reason, restored files are used again\n");

    // ---- 5. a lost device: the rebuild loads the project's files again ----
    holder->device->SimulateDeviceLossForTesting();
    if (holder->DrawFrames(window)) {
        return Fail("drawing on a lost device did not fail");
    }
    holder.reset();
    holder = std::make_unique<Scene>();
    if (!holder->Build(window) || !BuildAndDraw(*holder, window, VfsDesc(true), pixels, pixelChecks)) {
        return Fail("the rebuild after the loss failed");
    }
    if (!Expect(
            holder->pass.GetShaderOrigin() == renderer::ShaderOrigin::Loaded &&
                holder->pass.GetTextureOrigin() == renderer::TextureOrigin::Loaded &&
                holder->pass.GetFallbackReasons().empty(),
            "after the rebuild the project's files were not loaded again"
        )) {
        return false;
    }
    if (pixelChecks && !VerifyPixels(pixels, kTextureA, "after the rebuild")) {
        return false;
    }
    std::printf("device loss: the rebuild loaded the project's files again\n");
    if (!pixelChecks) {
        std::printf("note: this surface does not allow reading images back - pixel checks skipped\n");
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
    std::fprintf(stderr, "textured_mesh_vfs_test: no dummy window implementation for this platform\n");
    return 1;
#else
    DummyWindow window;
    if (!window.IsValid()) {
        std::fprintf(stderr, "failed to create dummy test window\n");
        return 1;
    }
    const TempDirGuard project;
    if (!RunAll(window, project.path())) {
        return 1;
    }
    if (renderer::ValidationErrorCount() != 0) {
        std::fprintf(stderr, "the validation layer reported errors (see the [vulkan] lines above)\n");
        return 1;
    }
    std::printf("textured mesh vfs OK\n");
    return 0;
#endif
}

} // namespace

TEST(TexturedMeshVfs, Scenario)
{
    EXPECT_EQ(RunScenario(), 0) << "see the output above";
}
