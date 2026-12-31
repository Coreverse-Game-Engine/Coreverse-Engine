// Prepares a throw-away Coreverse project for the editor/runtime smoke tests of renderer milestone M7:
//
//     m7_project_tool <project-dir>
//
// creates a real project at <project-dir> through the project system (cv_ffi::project::Create: the `.coreproject`
// manifest, the folder layout, the settings and build files - the editor opens projects through the same system, so
// a bare folder would be refused), whose folder name is the project's name, and then
// writes <project-dir>/Assets/shaders/ (the built-in textured-mesh shaders, SPIR-V + reflection, as the shader
// generator writes them) and <project-dir>/Assets/textures/checker.cvtex (four flat colour quadrants, NOT the
// built-in checker). The smoke tests then open that project with `--project <dir>` and require - through
// `--expect-project-assets` - that the scene really draws with the files, none of them falling back to a built-in.
// Used as the setup step (a ctest fixture) of editor_project_smoke and editor_project_device_loss_smoke.

#include <cstdio>
#include <filesystem>
#include <optional>
#include <string>

#include "ProjectAssets.hpp"
#include "cv-ffi/Project.hpp"

namespace {

/// A path as UTF-8 text, what cv_ffi::project takes.
std::string Utf8(const std::filesystem::path& path)
{
    const std::u8string text = path.u8string();
    return {reinterpret_cast<const char*>(text.data()), text.size()};
}

/// Creates the project `<project>` (its folder name is its name) with the project system. The manager lives only for
/// this call, with the list of recent projects kept in memory, so nothing of the user's is touched.
bool CreateProject(const std::filesystem::path& project)
{
    namespace proj = cv_ffi::project;
    if (auto init = proj::Init(std::nullopt, false); !init) {
        std::fprintf(stderr, "m7_project_tool: %s\n", init.error().ToString().c_str());
        return false;
    }
    proj::CreateOptions options;
    options.name = Utf8(project.filename());
    options.description = "Throw-away project of the M7 smoke tests (written by m7_project_tool).";
    const auto created = proj::Create(Utf8(project.parent_path()), options);
    proj::Shutdown();
    if (!created) {
        std::fprintf(stderr, "m7_project_tool: %s\n", created.error().ToString().c_str());
        return false;
    }
    return true;
}

} // namespace

// only allocation failure can throw here; terminating is acceptable
// NOLINTNEXTLINE(bugprone-exception-escape)
int main(int argc, char** argv)
{
    if (argc != 2) {
        std::fprintf(stderr, "usage: m7_project_tool <project-dir>\n");
        return 64;
    }
    std::filesystem::path project = argv[1];
    if (!project.has_filename()) {
        project = project.parent_path(); // "dir/" is the folder "dir"
    }
    std::error_code ec;
    std::filesystem::remove_all(project, ec); // always a fresh project: stale files would hide a bug
    std::filesystem::create_directories(project.parent_path(), ec);
    if (!CreateProject(project)) {
        return 1;
    }
    const std::uint8_t colors[4][3] = {{230, 60, 40}, {40, 200, 90}, {50, 90, 230}, {240, 220, 60}};
    if (!cv_test::WriteTexturedMeshShaders(project) ||
        !cv_test::WriteTexture(project, "checker", cv_test::MakeQuadrantTexture(colors))) {
        std::fprintf(stderr, "m7_project_tool: could not write the project into %s\n", project.string().c_str());
        return 1;
    }
    std::printf("m7_project_tool: project written to %s\n", project.string().c_str());
    return 0;
}
