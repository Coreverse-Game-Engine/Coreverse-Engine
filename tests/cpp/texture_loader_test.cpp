// Renderer M7 proof, part 2 - renderer::TextureLoader on a real device (no window, no VFS: the reader
// is an in-memory map):
//
//   * a built-in texture loads without a reader; the pixels on the GPU are the generated ones (read
//     back byte for byte), the mip chain is generated unless switched off;
//   * a `.cvtex` from the reader wins over the built-in one of the same name, in every format, with a
//     stored mip chain (every level read back), as a file that has no built-in at all, and in a sub-folder;
//   * a missing, corrupt or truncated file falls back to the built-in texture with the reason (which
//     names the file) and never fails; a bad file for a name without a built-in is an error that says both;
//   * invalid names and pixel data that does not match its description are errors;
//   * a lost device is an error (DeviceLost), NOT a silent fallback to the built-in texture.
//
// Run with the validation layer (CV_REQUIRE_VALIDATION=1 makes a missing layer fail the test).

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <map>
#include <memory>
#include <string>
#include <utility>
#include <vector>

#include "renderer/BuiltinTextures.hpp"
#include "renderer/Diagnostics.hpp"
#include "renderer/RenderDeviceFactory.hpp"
#include "renderer/TextureLoader.hpp"

namespace {

using renderer::ImageFormat;
using renderer::TextureData;

bool EnvFlagSet(const char* name)
{
#if defined(_WIN32)
    char* value = nullptr;
    std::size_t length = 0;
    if (_dupenv_s(&value, &length, name) != 0 || value == nullptr) {
        return false;
    }
    const bool set = value[0] != '\0' && value[0] != '0';
    std::free(value);
    return set;
#else
    const char* value = std::getenv(name);
    return value != nullptr && value[0] != '\0' && value[0] != '0';
#endif
}

bool Fail(const std::string& what)
{
    std::fprintf(stderr, "FAIL: %s\n", what.c_str());
    return false;
}

/// The reader of the test: a map from path to file bytes; a path that is not in it "does not exist".
struct MemoryFiles {
    std::map<std::string, std::vector<std::byte>> files;
    mutable std::vector<std::string> asked;

    [[nodiscard]] renderer::TextureBinaryReader Reader() const
    {
        return [this](std::string_view path) -> std::expected<std::vector<std::byte>, std::string> {
            asked.emplace_back(path);
            const auto it = files.find(std::string(path));
            if (it == files.end()) {
                return std::unexpected("no such file");
            }
            return it->second;
        };
    }

    bool AddTexture(const std::string& name, const TextureData& texture)
    {
        auto bytes = renderer::SerializeTextureFile(texture);
        if (!bytes) {
            return Fail("could not serialize the test texture: " + bytes.error());
        }
        files[renderer::TextureLoader::PathFor(name)] = std::move(*bytes);
        return true;
    }
};

TextureData
MakeTexture(std::uint32_t width, std::uint32_t height, ImageFormat format, std::uint32_t mips, unsigned seed)
{
    TextureData texture;
    texture.width = width;
    texture.height = height;
    texture.format = format;
    texture.mipLevels = mips;
    texture.pixels.resize(static_cast<std::size_t>(renderer::TexturePixelBytes(width, height, format, mips)));
    for (std::size_t i = 0; i < texture.pixels.size(); ++i) {
        texture.pixels[i] = static_cast<std::byte>((i * 37U + seed * 11U + 5U) & 0xFFU);
    }
    return texture;
}

/// Copies mip `level` of `image` back and compares it with `expected`.
bool LevelEquals(
    renderer::RenderDevice& device,
    const renderer::Image& image,
    std::uint32_t level,
    std::span<const std::byte> expected,
    const std::string& label
)
{
    if (image.GetMipSizeBytes(level) != expected.size()) {
        return Fail(
            label + ": level " + std::to_string(level) + " has " + std::to_string(image.GetMipSizeBytes(level)) +
            " bytes, expected " + std::to_string(expected.size())
        );
    }
    renderer::BufferDesc desc{};
    desc.size = expected.size();
    desc.usage = renderer::BufferUsage::TransferDst;
    desc.memoryUsage = renderer::BufferMemoryUsage::GpuToCpu;
    auto buffer = device.CreateBuffer(desc);
    if (!buffer) {
        return Fail(label + ": CreateBuffer failed: " + buffer.error().detail);
    }
    if (auto r = device.CopyImageToBuffer(image, *buffer, level); !r) {
        return Fail(label + ": CopyImageToBuffer failed: " + r.error().detail);
    }
    std::vector<std::byte> actual(expected.size());
    if (auto r = buffer->Read(actual.data(), actual.size()); !r) {
        return Fail(label + ": Buffer::Read failed: " + r.error().detail);
    }
    for (std::size_t i = 0; i < actual.size(); ++i) {
        if (actual[i] != expected[i]) {
            return Fail(label + ": level " + std::to_string(level) + " differs at byte " + std::to_string(i));
        }
    }
    return true;
}

bool TestBuiltin(renderer::RenderDevice& device)
{
    const renderer::TextureLoader loader(device);
    const auto checker = renderer::MakeBuiltinTexture(renderer::kCheckerTextureName);

    renderer::TextureLoadOptions options;
    options.allowReadback = true;
    auto loaded = loader.Load(renderer::kCheckerTextureName, options);
    if (!loaded) {
        return Fail("loading the built-in checker failed: " + loaded.error().detail);
    }
    if (loaded->origin != renderer::TextureOrigin::Builtin || !loaded->fallbackReason.empty() ||
        !loaded->image.IsValid()) {
        return Fail("a loader without reader did not give a plain built-in texture");
    }
    // Full chain generated (7 levels for 64x64), level 0 is the generated picture.
    if (loaded->image.GetMipLevels() != renderer::FullMipChainLength(64, 64) || loaded->image.GetWidth() != 64 ||
        loaded->image.GetFormat() != ImageFormat::Rgba8Srgb) {
        return Fail("the built-in checker is not a 64x64 sRGB image with a full mip chain");
    }
    if (!LevelEquals(device, loaded->image, 0, checker->pixels, "built-in checker")) {
        return false;
    }

    options.generateMips = false;
    auto single = loader.Load(renderer::kCheckerTextureName, options);
    if (!single || single->image.GetMipLevels() != 1) {
        return Fail("generateMips = false did not give a single-level image");
    }

    if (loader.Load("no_such_builtin")) {
        return Fail("a name that is neither a file nor a built-in was found");
    }
    return true;
}

bool TestFiles(renderer::RenderDevice& device)
{
    MemoryFiles memory;
    renderer::TextureLoadOptions options;
    options.allowReadback = true;
    options.generateMips = false;

    // Every format, one level.
    unsigned seed = 1;
    for (const ImageFormat format :
         {ImageFormat::R8Unorm,
          ImageFormat::Rg8Unorm,
          ImageFormat::Rgba8Unorm,
          ImageFormat::Rgba8Srgb,
          ImageFormat::Rgba16Float}) {
        const std::string name = "fmt" + std::to_string(static_cast<int>(format));
        const TextureData texture = MakeTexture(5, 3, format, 1, seed++);
        if (!memory.AddTexture(name, texture)) {
            return false;
        }
        const renderer::TextureLoader loader(device, memory.Reader());
        auto loaded = loader.Load(name, options);
        if (!loaded) {
            return Fail(name + ": load failed: " + loaded.error().detail);
        }
        if (loaded->origin != renderer::TextureOrigin::Loaded || !loaded->fallbackReason.empty() ||
            loaded->image.GetFormat() != format) {
            return Fail(name + ": not loaded from the file as asked (" + loaded->fallbackReason + ")");
        }
        if (!LevelEquals(device, loaded->image, 0, texture.pixels, name)) {
            return false;
        }
    }

    // A stored mip chain is used as it is: every level, even with generateMips left on.
    {
        const TextureData chain = MakeTexture(8, 4, ImageFormat::Rgba8Unorm, 4, 99);
        if (!memory.AddTexture("chain", chain)) {
            return false;
        }
        const renderer::TextureLoader loader(device, memory.Reader());
        renderer::TextureLoadOptions withMips = options;
        withMips.generateMips = true;
        auto loaded = loader.Load("chain", withMips);
        if (!loaded || loaded->image.GetMipLevels() != 4) {
            return Fail("a stored chain of 4 levels did not give a 4-level image");
        }
        for (std::uint32_t level = 0; level < 4; ++level) {
            if (!LevelEquals(device, loaded->image, level, chain.Level(level), "stored chain")) {
                return false;
            }
        }
    }

    // A file wins over the built-in texture of the same name; a file may have no built-in at all;
    // a sub-folder works.
    {
        const TextureData mine = MakeTexture(2, 2, ImageFormat::Rgba8Unorm, 1, 5);
        if (!memory.AddTexture(std::string(renderer::kCheckerTextureName), mine) ||
            !memory.AddTexture("props/crate", mine)) {
            return false;
        }
        const renderer::TextureLoader loader(device, memory.Reader());
        for (const std::string& name : {std::string(renderer::kCheckerTextureName), std::string("props/crate")}) {
            auto loaded = loader.Load(name, options);
            if (!loaded || loaded->origin != renderer::TextureOrigin::Loaded || loaded->image.GetWidth() != 2) {
                return Fail("'" + name + "' was not taken from its file");
            }
        }
        if (std::find(memory.asked.begin(), memory.asked.end(), "textures/checker.cvtex") == memory.asked.end()) {
            return Fail("the reader was not asked for textures/checker.cvtex");
        }
    }
    return true;
}

bool TestFallbacks(renderer::RenderDevice& device)
{
    MemoryFiles memory;
    const std::string path = renderer::TextureLoader::PathFor(renderer::kCheckerTextureName);
    const renderer::TextureLoader loader(device, memory.Reader());

    // Missing.
    {
        auto loaded = loader.Load(renderer::kCheckerTextureName);
        if (!loaded || loaded->origin != renderer::TextureOrigin::Builtin ||
            loaded->fallbackReason.find(path) == std::string::npos) {
            return Fail("a missing file did not fall back to the built-in texture with a reason naming the file");
        }
        std::printf("  missing  -> built-in, reason: %s\n", loaded->fallbackReason.c_str());
    }

    // Corrupt in the ways the parser distinguishes.
    const std::vector<std::byte> good =
        *renderer::SerializeTextureFile(MakeTexture(4, 4, ImageFormat::Rgba8Unorm, 1, 3));
    auto wrongMagic = good;
    wrongMagic[0] = std::byte{0};
    const std::vector<std::byte> truncated(good.begin(), good.end() - 1);
    const std::vector<std::byte> tiny(good.begin(), good.begin() + 10);
    struct Bad {
        const char* what;
        const std::vector<std::byte>* bytes;
        const char* inReason;
    };
    for (const Bad& bad :
         {Bad{"wrong magic", &wrongMagic, "magic"},
          Bad{"truncated", &truncated, "truncated"},
          Bad{"tiny", &tiny, "too small"}}) {
        memory.files[path] = *bad.bytes;
        auto loaded = loader.Load(renderer::kCheckerTextureName);
        if (!loaded || loaded->origin != renderer::TextureOrigin::Builtin ||
            loaded->fallbackReason.find(bad.inReason) == std::string::npos) {
            return Fail(
                std::string(bad.what) + ": expected the built-in texture with '" + bad.inReason + "' in the reason"
            );
        }
        std::printf("  %-8s -> built-in, reason: %s\n", bad.what, loaded->fallbackReason.c_str());
    }

    // A bad file for a name without a built-in is an error naming both.
    memory.files[renderer::TextureLoader::PathFor("only_file")] = wrongMagic;
    auto error = loader.Load("only_file");
    if (error || error.error().detail.find("magic") == std::string::npos ||
        error.error().detail.find("no built-in") == std::string::npos) {
        return Fail("a bad file without a built-in was not reported with both reasons");
    }

    // Names.
    for (const char* name : {"", "/abs", "trailing/", "a//b", "../up", "a/../b", "a\\b", "c:x", "./x"}) {
        if (loader.Load(name)) {
            return Fail(std::string("the invalid name '") + name + "' was accepted");
        }
    }
    // Names never reach the reader unvalidated.
    memory.asked.clear();
    (void)loader.Load("../secret");
    if (!memory.asked.empty()) {
        return Fail("the reader was asked for a path built from an invalid name");
    }

    // Upload() checks what it is given.
    TextureData wrongSize = MakeTexture(4, 4, ImageFormat::Rgba8Unorm, 1, 1);
    wrongSize.pixels.pop_back();
    if (loader.Upload(wrongSize)) {
        return Fail("Upload accepted pixel data of the wrong size");
    }
    TextureData tooManyLevels = MakeTexture(4, 4, ImageFormat::Rgba8Unorm, 1, 1);
    tooManyLevels.mipLevels = 9;
    if (loader.Upload(tooManyLevels)) {
        return Fail("Upload accepted a level count above the full chain");
    }
    return true;
}

/// Last: it loses the device.
bool TestDeviceLoss(renderer::RenderDevice& device)
{
    MemoryFiles memory;
    if (!memory.AddTexture("lossy", MakeTexture(4, 4, ImageFormat::Rgba8Unorm, 1, 8))) {
        return false;
    }
    const renderer::TextureLoader loader(device, memory.Reader());
    device.SimulateDeviceLossForTesting();
    auto loaded = loader.Load("lossy");
    if (loaded) {
        return Fail("a texture was loaded on a lost device");
    }
    if (loaded.error().code != renderer::RenderErrorCode::DeviceLost) {
        return Fail("a lost device was reported as '" + loaded.error().detail + "' instead of DeviceLost");
    }
    // Same through the built-in route: the file is fine, the device is not - never a "fallback".
    auto builtin = loader.Load(renderer::kCheckerTextureName);
    if (builtin) {
        return Fail("the built-in texture was loaded on a lost device");
    }
    return true;
}

} // namespace

int main()
{
    auto deviceResult = renderer::CreateRenderDevice(renderer::GraphicsAPI::Vulkan);
    if (!deviceResult) {
        std::fprintf(stderr, "CreateRenderDevice failed: %s\n", deviceResult.error().detail.c_str());
        return 1;
    }
    std::unique_ptr<renderer::RenderDevice> device = std::move(*deviceResult);
    if (EnvFlagSet("CV_REQUIRE_VALIDATION") && !device->IsValidationEnabled()) {
        std::fprintf(stderr, "CV_REQUIRE_VALIDATION is set but the validation layer is not running\n");
        return 1;
    }

    const bool ok = TestBuiltin(*device) && TestFiles(*device) && TestFallbacks(*device) && TestDeviceLoss(*device);
    device->Shutdown();
    if (!ok) {
        return 1;
    }
    if (EnvFlagSet("CV_REQUIRE_VALIDATION") && renderer::ValidationErrorCount() != 0) {
        std::fprintf(
            stderr,
            "the validation layer reported %llu error(s)\n",
            static_cast<unsigned long long>(renderer::ValidationErrorCount())
        );
        return 1;
    }
    std::printf("texture loader OK\n");
    return 0;
}
