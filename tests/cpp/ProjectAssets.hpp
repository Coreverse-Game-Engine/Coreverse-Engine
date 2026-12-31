// Writes the files of a throw-away Coreverse project for the renderer's M7 tests: `Assets/shaders/` with the
// built-in textured-mesh shaders (SPIR-V + reflection) exactly as the shader generator's --spv-dir writes
// them, and `Assets/textures/` with a `.cvtex` texture. Test code only; used by textured_mesh_vfs_test and by
// m7_project_tool (which prepares the project the editor/runtime smoke tests open with `--project`).

#ifndef COREVERSE_PROJECTASSETS_HPP
#define COREVERSE_PROJECTASSETS_HPP

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <string>
#include <string_view>
#include <system_error>
#include <vector>

#include "renderer/BuiltinShaders.hpp"
#include "renderer/TextureFile.hpp"

namespace cv_test {

/// Writes `bytes` to `path`, creating the folders. False when it could not.
inline bool WriteFile(const std::filesystem::path& path, const std::vector<std::byte>& bytes)
{
    std::error_code ec;
    std::filesystem::create_directories(path.parent_path(), ec);
    std::ofstream out(path, std::ios::binary | std::ios::trunc);
    out.write(reinterpret_cast<const char*>(bytes.data()), static_cast<std::streamsize>(bytes.size()));
    return out.good();
}

/// `<project>/Assets/shaders/<name>.spv` and `.reflection.json` for the built-in shader `name`.
inline bool WriteBuiltinShader(const std::filesystem::path& project, std::string_view name)
{
    const std::filesystem::path shaders = project / "Assets" / "shaders";
    const auto words = renderer::FindBuiltinShader(name);
    if (words.empty()) {
        return false;
    }
    std::vector<std::byte> spv(words.size_bytes());
    std::memcpy(spv.data(), words.data(), spv.size());
    const std::string_view json = renderer::FindBuiltinReflection(name);
    std::vector<std::byte> reflection(json.size());
    std::memcpy(reflection.data(), json.data(), json.size());
    return WriteFile(shaders / (std::string(name) + ".spv"), spv) &&
           WriteFile(shaders / (std::string(name) + ".reflection.json"), reflection);
}

/// Both textured-mesh shader variants.
inline bool WriteTexturedMeshShaders(const std::filesystem::path& project)
{
    return WriteBuiltinShader(project, renderer::kTexturedMeshShaderName) &&
           WriteBuiltinShader(project, renderer::kTexturedMeshBindlessShaderName);
}

/// `<project>/Assets/textures/<name>.cvtex` holding `texture`.
inline bool
WriteTexture(const std::filesystem::path& project, std::string_view name, const renderer::TextureData& texture)
{
    auto bytes = renderer::SerializeTextureFile(texture);
    return bytes && WriteFile(project / "Assets" / "textures" / (std::string(name) + ".cvtex"), *bytes);
}

/// A 64x64 sRGB texture of four flat quadrants (top-left, top-right, bottom-left, bottom-right).
inline renderer::TextureData MakeQuadrantTexture(const std::uint8_t (&colors)[4][3])
{
    renderer::TextureData texture;
    texture.width = 64;
    texture.height = 64;
    texture.format = renderer::ImageFormat::Rgba8Unorm;
    texture.mipLevels = 1;
    texture.pixels.resize(std::size_t{64} * 64 * 4);
    for (std::uint32_t y = 0; y < 64; ++y) {
        for (std::uint32_t x = 0; x < 64; ++x) {
            const auto* c = colors[((y / 32U) * 2U) + (x / 32U)];
            const std::size_t i = ((static_cast<std::size_t>(y) * 64U) + x) * 4U;
            texture.pixels[i + 0] = static_cast<std::byte>(c[0]);
            texture.pixels[i + 1] = static_cast<std::byte>(c[1]);
            texture.pixels[i + 2] = static_cast<std::byte>(c[2]);
            texture.pixels[i + 3] = static_cast<std::byte>(255);
        }
    }
    return texture;
}

} // namespace cv_test

#endif // COREVERSE_PROJECTASSETS_HPP
