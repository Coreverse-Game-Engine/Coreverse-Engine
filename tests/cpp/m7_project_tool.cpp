// Prepares a throw-away Coreverse project for the editor/runtime smoke tests of renderer milestone M7:
//
//     m7_project_tool <project-dir>
//
// writes <project-dir>/Assets/shaders/ (the built-in textured-mesh shaders, SPIR-V + reflection, as the shader
// generator writes them) and <project-dir>/Assets/textures/checker.cvtex (four flat colour quadrants, NOT the
// built-in checker). The smoke tests then open that project with `--project <dir>` and require - through
// `--expect-project-assets` - that the scene really draws with the files, none of them falling back to a built-in.
// Used as the setup step (a ctest fixture) of editor_project_smoke and editor_project_device_loss_smoke.

#include <cstdio>
#include <filesystem>

#include "ProjectAssets.hpp"

int main(int argc, char** argv)
{
    if (argc != 2) {
        std::fprintf(stderr, "usage: m7_project_tool <project-dir>\n");
        return 64;
    }
    const std::filesystem::path project = argv[1];
    std::error_code ec;
    std::filesystem::remove_all(project, ec); // always a fresh project: stale files would hide a bug
    const std::uint8_t colors[4][3] = {{230, 60, 40}, {40, 200, 90}, {50, 90, 230}, {240, 220, 60}};
    if (!cv_test::WriteTexturedMeshShaders(project) ||
        !cv_test::WriteTexture(project, "checker", cv_test::MakeQuadrantTexture(colors))) {
        std::fprintf(stderr, "m7_project_tool: could not write the project into %s\n", project.string().c_str());
        return 1;
    }
    std::printf("m7_project_tool: project written to %s\n", project.string().c_str());
    return 0;
}
