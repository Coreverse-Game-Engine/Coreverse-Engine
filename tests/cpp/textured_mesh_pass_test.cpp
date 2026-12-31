// Renderer M7 proof, part 3 - renderer::TexturedMeshPass on the GPU, checked pixel by pixel: the one
// piece the editor viewport and the runtime draw with.
//
//   * the textured cube drawn through the BOUND path and through the path the device picks (bindless where
//     descriptor indexing exists) shows the texture that came from the (in-memory) texture reader - the four
//     flat quadrants of a face and the clear colour around it - and the two images are byte-identical;
//   * shaders from the reader: the built-in SPIR-V + reflection handed in as files are USED (origin Loaded)
//     and draw the same picture; a broken `.spv`, a `.spv` without its reflection, and a reflection of some
//     other shader fall back to the built-in pair with a reason - the cube still draws;
//   * a texture file that cannot be used falls back to the built-in checker with a reason (and draws);
//   * a lost device: frame calls fail with DeviceLost, and destroying everything and building it all again
//     on a new device (the recovery of the editor and the runtime) draws the same picture again.
//
// A surface that does not allow reading images back skips the pixel checks. Run with the validation layer
// (CV_REQUIRE_VALIDATION=1 makes a missing layer fail the test). The _no_bindless ctest entry runs it with
// CV_RENDERER_NO_BINDLESS=1: the pass must then take the bound path on any device.

#include <cstring>
#include <gtest/gtest.h>
#include <map>

#include "TexturedMeshHarness.hpp"
#include "renderer/BuiltinShaders.hpp"

namespace {

#if defined(_WIN32) || defined(__linux__)

using namespace cv_test;

/// The reader behind the pass's files: a map from path to bytes.
// only allocation failure can throw here; terminating is acceptable
// NOLINTNEXTLINE(bugprone-exception-escape)
struct MemoryFiles {
    std::map<std::string, std::vector<std::byte>> files;

    [[nodiscard]] std::expected<std::vector<std::byte>, std::string> Read(std::string_view path) const
    {
        const auto it = files.find(std::string(path));
        if (it == files.end()) {
            return std::unexpected("no such file");
        }
        return it->second;
    }
    [[nodiscard]] renderer::ShaderBinaryReader ShaderReader() const
    {
        return [this](std::string_view path) { return Read(path); };
    }
    [[nodiscard]] renderer::TextureBinaryReader TextureReader() const
    {
        return [this](std::string_view path) { return Read(path); };
    }
    void AddTexture(const TextureSpec& spec)
    {
        files["textures/checker.cvtex"] = *renderer::SerializeTextureFile(spec.ToTexture());
    }
    /// The built-in SPIR-V and reflection of `name`, as the files a project would hold.
    void AddBuiltinShader(std::string_view name)
    {
        const auto words = renderer::FindBuiltinShader(name);
        std::vector<std::byte> spv(words.size_bytes());
        std::memcpy(spv.data(), words.data(), spv.size());
        files["shaders/" + std::string(name) + ".spv"] = std::move(spv);
        const std::string_view json = renderer::FindBuiltinReflection(name);
        std::vector<std::byte> reflection(json.size());
        std::memcpy(reflection.data(), json.data(), json.size());
        files["shaders/" + std::string(name) + ".reflection.json"] = std::move(reflection);
    }
};

bool RunAll(const DummyWindow& window)
{
    auto holder = std::make_unique<Scene>();
    Scene& scene = *holder;
    if (!scene.Build(window)) {
        return false;
    }
    const renderer::BindlessCapabilities caps = scene.device->GetBindlessCapabilities();
    std::printf(
        "device: %s, validation %s, bindless %s\n",
        std::string(scene.device->GetDeviceName()).c_str(),
        scene.device->IsValidationEnabled() ? "ON" : "off",
        caps.supported ? "supported" : "not supported"
    );
    if (EnvFlagSet("CV_RENDERER_NO_BINDLESS") && caps.supported) {
        return Fail("CV_RENDERER_NO_BINDLESS is set but the device reports bindless support");
    }

    bool pixelChecks = true;
    MemoryFiles files;
    files.AddTexture(kTextureA);

    renderer::TexturedMeshPassDesc base;
    base.textureReader = files.TextureReader();

    // ---- 1. the bound path, the texture from the reader ----
    Pixels bound;
    {
        renderer::TexturedMeshPassDesc desc = base;
        desc.allowBindless = false;
        if (!RunCase(scene, window, desc, bound, pixelChecks)) {
            return false;
        }
        const auto& pass = scene.pass;
        if (!Expect(
                !pass.IsBindless() && pass.GetShaderName() == renderer::kTexturedMeshShaderName &&
                    pass.GetBindlessTable() == nullptr,
                "allowBindless = false did not give the bound path"
            ) ||
            !Expect(
                pass.GetTextureOrigin() == renderer::TextureOrigin::Loaded && pass.GetTextureWidth() == 64 &&
                    pass.GetTextureMipLevels() >= 1,
                "the texture was not loaded from the reader"
            ) ||
            !Expect(
                pass.GetShaderOrigin() == renderer::ShaderOrigin::Builtin && pass.GetFallbackReasons().empty(),
                "a pass without shader reader reported a shader fallback"
            )) {
            return false;
        }
        if (pixelChecks && !VerifyPixels(bound, kTextureA, "bound path")) {
            return false;
        }
    }

    // ---- 2. the path the device picks ----
    {
        Pixels picked;
        if (!RunCase(scene, window, base, picked, pixelChecks)) {
            return false;
        }
        const auto& pass = scene.pass;
        const bool expectBindless = caps.supported;
        if (!Expect(
                pass.IsBindless() == expectBindless, "the pass did not pick the path the device's capabilities call for"
            ) ||
            !Expect(
                pass.GetShaderName() == renderer::TexturedMeshShaderName(expectBindless),
                "wrong shader name for the path"
            )) {
            return false;
        }
        if (expectBindless) {
            const renderer::BindlessTable* table = pass.GetBindlessTable();
            if (!Expect(
                    table != nullptr && table->GetTextureCount() == 1 && table->GetSamplerCount() == 1,
                    "the bindless table does not hold exactly the pass's texture and sampler"
                )) {
                return false;
            }
        }
        if (pixelChecks && !VerifyPixels(picked, kTextureA, "picked path")) {
            return false;
        }
        if (pixelChecks && (picked.bytes != bound.bytes || bound.bytes.empty())) {
            return Fail("the bound path and the picked path did not draw identical images");
        }
        std::printf("path: %s\n", pass.IsBindless() ? "bindless" : "bound");
    }

    // ---- 3. shader files from the reader: used when they fit ----
    for (const bool bindless : {false, true}) {
        if (bindless && !caps.supported) {
            continue;
        }
        MemoryFiles withShaders = files;
        withShaders.AddBuiltinShader(renderer::TexturedMeshShaderName(bindless));
        renderer::TexturedMeshPassDesc desc = base;
        desc.shaderReader = withShaders.ShaderReader();
        desc.textureReader = withShaders.TextureReader();
        desc.allowBindless = bindless;
        Pixels pixels;
        if (!RunCase(scene, window, desc, pixels, pixelChecks)) {
            return false;
        }
        if (!Expect(
                scene.pass.GetShaderOrigin() == renderer::ShaderOrigin::Loaded &&
                    scene.pass.GetFallbackReasons().empty(),
                "shader files that fit were not used"
            )) {
            return false;
        }
        if (pixelChecks && (!VerifyPixels(pixels, kTextureA, "loaded shader") || pixels.bytes != bound.bytes)) {
            return Fail("a loaded shader did not draw the same picture as the built-in one");
        }
    }

    // ---- 4. shader files that do not fit: back to the built-in pair, with a reason ----
    // only allocation failure can throw here; terminating is acceptable
    // NOLINTNEXTLINE(bugprone-exception-escape)
    struct BadShader {
        const char* what{};
        const char* inReason{};
        MemoryFiles files;
    };
    std::vector<BadShader> bad;
    {
        MemoryFiles brokenSpv = files;
        brokenSpv.files["shaders/textured_mesh.spv"] = std::vector<std::byte>(64, std::byte{0x55});
        brokenSpv.files["shaders/textured_mesh_bindless.spv"] = brokenSpv.files["shaders/textured_mesh.spv"];
        bad.push_back({.what = "a broken .spv", .inReason = "textured_mesh", .files = std::move(brokenSpv)});

        MemoryFiles noReflection = files;
        for (const bool bindless : {false, true}) {
            const auto words = renderer::FindBuiltinShader(renderer::TexturedMeshShaderName(bindless));
            std::vector<std::byte> spv(words.size_bytes());
            std::memcpy(spv.data(), words.data(), spv.size());
            noReflection.files["shaders/" + std::string(renderer::TexturedMeshShaderName(bindless)) + ".spv"] =
                std::move(spv);
        }
        bad.push_back(
            {.what = "a .spv without its reflection", .inReason = "different sources", .files = std::move(noReflection)}
        );

        MemoryFiles foreignReflection = files;
        for (const bool bindless : {false, true}) {
            const std::string name(renderer::TexturedMeshShaderName(bindless));
            const auto words = renderer::FindBuiltinShader(name);
            std::vector<std::byte> spv(words.size_bytes());
            std::memcpy(spv.data(), words.data(), spv.size());
            foreignReflection.files["shaders/" + name + ".spv"] = std::move(spv);
            const std::string_view json = renderer::FindBuiltinReflection(renderer::kColoredMeshShaderName);
            std::vector<std::byte> reflection(json.size());
            std::memcpy(reflection.data(), json.data(), json.size());
            foreignReflection.files["shaders/" + name + ".reflection.json"] = std::move(reflection);
        }
        bad.push_back({
            .what = "the reflection of another shader",
            .inReason = "does not fit",
            .files = std::move(foreignReflection),
        });
    }
    for (const BadShader& b : bad) {
        renderer::TexturedMeshPassDesc desc = base;
        desc.shaderReader = b.files.ShaderReader();
        desc.textureReader = b.files.TextureReader();
        Pixels pixels;
        if (!RunCase(scene, window, desc, pixels, pixelChecks)) {
            return Fail(std::string("the pass failed instead of falling back for ") + b.what);
        }
        bool mentioned = false;
        for (const std::string& reason : scene.pass.GetFallbackReasons()) {
            mentioned = mentioned || reason.contains(b.inReason);
        }
        if (!Expect(
                scene.pass.GetShaderOrigin() == renderer::ShaderOrigin::Builtin && mentioned,
                std::string(b.what) + ": expected the built-in shader and a reason mentioning '" + b.inReason + "'"
            )) {
            return false;
        }
        if (pixelChecks && !VerifyPixels(pixels, kTextureA, b.what)) {
            return false;
        }
        std::printf("  %s -> built-in, %zu reason(s)\n", b.what, scene.pass.GetFallbackReasons().size());
    }

    // ---- 5. a texture file that cannot be used: the built-in checker, with a reason ----
    {
        MemoryFiles brokenTexture;
        brokenTexture.files["textures/checker.cvtex"] = std::vector<std::byte>(40, std::byte{1});
        renderer::TexturedMeshPassDesc desc;
        desc.textureReader = brokenTexture.TextureReader();
        Pixels pixels;
        if (!RunCase(scene, window, desc, pixels, pixelChecks)) {
            return false;
        }
        if (!Expect(
                scene.pass.GetTextureOrigin() == renderer::TextureOrigin::Builtin &&
                    scene.pass.GetFallbackReasons().size() == 1 &&
                    scene.pass.GetFallbackReasons().front().contains("textures/checker.cvtex"),
                "a broken texture file was not reported as a fallback to the built-in checker"
            )) {
            return false;
        }
        if (pixelChecks && pixels.bytes == bound.bytes) {
            return Fail("the built-in checker looks like the test texture");
        }
    }

    // ---- 6. a lost device, then the recovery: everything again on a new device ----
    if (!scene.MakePass(base)) {
        return false;
    }
    scene.device->SimulateDeviceLossForTesting();
    auto lost = scene.DrawFrames(window);
    if (lost || lost.error().code != renderer::RenderErrorCode::DeviceLost) {
        return Fail("frame calls on a lost device did not fail with DeviceLost");
    }
    // The recovery of the editor and the runtime: destroy everything (pass, frame sync, swapchain, surface,
    // device, in that order), then build it all again.
    holder.reset();
    holder = std::make_unique<Scene>();
    Scene& rebuilt = *holder;
    if (!rebuilt.Build(window)) {
        return Fail("the device could not be rebuilt after the loss");
    }
    Pixels recovered;
    if (!RunCase(rebuilt, window, base, recovered, pixelChecks)) {
        return false;
    }
    if (pixelChecks && (!VerifyPixels(recovered, kTextureA, "after recovery") || recovered.bytes != bound.bytes)) {
        return Fail("the rebuilt renderer did not draw the same picture");
    }
    std::printf("device loss: rebuilt on a new device, same picture\n");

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
    std::fprintf(stderr, "textured_mesh_pass_test: no dummy window implementation for this platform\n");
    return 1;
#else
    DummyWindow window;
    if (!window.IsValid()) {
        std::fprintf(stderr, "failed to create dummy test window\n");
        return 1;
    }
    if (!RunAll(window)) {
        return 1;
    }
    if (renderer::ValidationErrorCount() != 0) {
        std::fprintf(stderr, "the validation layer reported errors (see the [vulkan] lines above)\n");
        return 1;
    }
    std::printf("textured mesh pass OK\n");
    return 0;
#endif
}

} // namespace

TEST(TexturedMeshPass, Scenario)
{
    EXPECT_EQ(RunScenario(), 0) << "see the output above";
}
