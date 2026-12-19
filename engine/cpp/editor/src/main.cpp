// Phase 6.1 proof: QApplication + QMainWindow open and close cleanly,
// with the window title populated via a real Rust ffi call
// (ffi_build_info_string()). Confirms Qt6 bring-up, CMake wiring, and
// the FFI boundary.
//
// Phase 6.2/6.3/6.4: the window's central widget is a native-window viewport
// the Vulkan renderer presents into (device, surface, swapchain and frame
// synchronization live in ViewportRenderer, which also runs the render loop
// and rebuilds the swapchain on resize).
//
// `editor --smoke-frames N` is the automated test of that whole path: it
// renders N frames, resizes the window on the way, and exits (see
// EditorWindow::enableSmokeTest()).
//
// Editor milestone E2: `--project` goes through the project system (cv_ffi::project): the manifest is read and
// checked, the engine version compared, the layout inspected, the project is recorded in the list of recent
// projects, and only then is the VFS started *for that project* (cv_ffi::project::StartVfs). A project that
// cannot be opened ends the process with the stable CV-PROJ-* code in the message and an exit code that says what
// kind of failure it was.

#include <QApplication>
#include <QCommandLineOption>
#include <QCommandLineParser>
#include <QDebug>
#include <QFileInfo>
#include <optional>
#include <string>
#include <utility>

#include "EditorWindow.hpp"
#include "cv-ffi/Project.hpp"
#include "cv-ffi/Vfs.hpp"
#include "renderer/Diagnostics.hpp"

namespace {

/// Process exit codes of a start-up failure (the BSD sysexits.h values the editor already used).
namespace exit_code {
inline constexpr int kUsage = 64;     ///< EX_USAGE: a bad command line.
inline constexpr int kDataError = 65; ///< EX_DATAERR: the project's files are wrong or too new.
inline constexpr int kNoInput = 66;   ///< EX_NOINPUT: no such project, or it cannot be read.
inline constexpr int kSoftware = 70;  ///< EX_SOFTWARE: the project system itself failed.
} // namespace exit_code

/// The exit code for a project that could not be opened, by the kind of the failure.
int ExitCodeFor(cv_ffi::project::ErrorKind kind) noexcept
{
    using cv_ffi::project::ErrorKind;
    switch (kind) {
        case ErrorKind::NotAProject:
        case ErrorKind::Io:
        case ErrorKind::Vfs:
            return exit_code::kNoInput;
        case ErrorKind::Format:
        case ErrorKind::Engine:
        case ErrorKind::Layout:
        case ErrorKind::InvalidField:
            return exit_code::kDataError;
        default:
            return exit_code::kSoftware;
    }
}

/// Shuts the project manager down on every way out of main() (the open project is closed, its Closed event
/// delivered). The VFS keeps running: it lives for the process.
class ProjectManagerGuard
{
public:
    ProjectManagerGuard() = default;
    ProjectManagerGuard(const ProjectManagerGuard&) = delete;
    ProjectManagerGuard& operator=(const ProjectManagerGuard&) = delete;
    ~ProjectManagerGuard()
    {
        if (m_active) {
            cv_ffi::project::Shutdown();
        }
    }

    void Activate() noexcept
    {
        m_active = true;
    }

private:
    bool m_active = false;
};

} // namespace

int main(int argc, char** argv)
{
    QApplication app(argc, argv);

    QCommandLineParser parser;
    parser.setApplicationDescription(QStringLiteral("Coreverse Editor"));
    parser.addHelpOption();
    const QCommandLineOption smokeOption(
        QStringLiteral("smoke-frames"),
        QStringLiteral(
            "Render <count> frames (resizing the window on the way), then exit: 0 on success. For automated tests."
        ),
        QStringLiteral("count")
    );
    parser.addOption(smokeOption);
    const QCommandLineOption lossOption(
        QStringLiteral("simulate-device-loss"),
        QStringLiteral(
            "With --smoke-frames: make the Vulkan device report DeviceLost a quarter of the way through and "
            "require the renderer to recover and keep rendering.md."
        )
    );
    parser.addOption(lossOption);
    const QCommandLineOption projectOption(
        QStringLiteral("project"),
        QStringLiteral(
            "Open the project in <dir> (the folder, or its .coreproject file) through the project system: the "
            "manifest is checked and the project is added to the recent projects. The scene's shader and texture "
            "are loaded from its Assets/shaders and Assets/textures folders (through the VFS); anything missing "
            "falls back to the built-in one. A project that cannot be opened ends the editor with exit code 65 "
            "(its files are wrong or too new), 66 (not a project, or unreadable) or 70 (internal)."
        ),
        QStringLiteral("dir")
    );
    parser.addOption(projectOption);
    const QCommandLineOption recentsFileOption(
        QStringLiteral("recents-file"),
        QStringLiteral(
            "With --project: keep the list of recent projects in <file> instead of the user's standard list "
            "(shared with the launcher)."
        ),
        QStringLiteral("file")
    );
    parser.addOption(recentsFileOption);
    const QCommandLineOption noRecentsOption(
        QStringLiteral("no-recents"),
        QStringLiteral(
            "With --project: keep the list of recent projects in memory only, so nothing is read or written. "
            "For automated tests."
        )
    );
    parser.addOption(noRecentsOption);
    const QCommandLineOption expectAssetsOption(
        QStringLiteral("expect-project-assets"),
        QStringLiteral(
            "With --project and --smoke-frames: fail unless the scene ends up drawing with the project's own "
            "shader and texture (none fell back to a built-in)."
        )
    );
    parser.addOption(expectAssetsOption);
    parser.process(app);

    quint64 smokeFrames = 0;
    if (parser.isSet(smokeOption)) {
        bool ok = false;
        smokeFrames = parser.value(smokeOption).toULongLong(&ok);
        if (!ok || smokeFrames == 0) {
            qCritical() << "--smoke-frames needs a positive number";
            return 64; // EX_USAGE
        }
    }

    if (parser.isSet(lossOption) && smokeFrames == 0) {
        qCritical() << "--simulate-device-loss only works together with --smoke-frames";
        return 64; // EX_USAGE
    }

    if (parser.isSet(expectAssetsOption) && (!parser.isSet(projectOption) || smokeFrames == 0)) {
        qCritical() << "--expect-project-assets only works together with --project and --smoke-frames";
        return 64; // EX_USAGE
    }

    if ((parser.isSet(recentsFileOption) || parser.isSet(noRecentsOption)) && !parser.isSet(projectOption)) {
        qCritical() << "--recents-file and --no-recents only work together with --project";
        return exit_code::kUsage;
    }

    if (parser.isSet(recentsFileOption) && parser.isSet(noRecentsOption)) {
        qCritical() << "--recents-file and --no-recents cannot be used together";
        return exit_code::kUsage;
    }

    // The project is opened here, before the first window exists, and stays open until the process ends. The
    // project manager and the VFS are both process-wide (the VFS can be started once), so switching projects
    // means starting the editor again.
    ProjectManagerGuard projectManager;
    std::optional<cv_ffi::project::Info> project;
    if (parser.isSet(projectOption)) {
        namespace proj = cv_ffi::project;
        const QString projectPath = parser.value(projectOption);
        if (!QFileInfo::exists(projectPath)) {
            // Say so plainly instead of the project system's "no .coreproject file here".
            qCritical().noquote() << "the project" << projectPath << "does not exist";
            return exit_code::kNoInput;
        }

        // The list of recent projects: a file of the user's choosing, memory only, or the standard list.
        std::optional<std::string> recentsFile;
        if (parser.isSet(recentsFileOption)) {
            recentsFile = parser.value(recentsFileOption).toStdString();
        }
        auto initialized = proj::Init(recentsFile, !parser.isSet(noRecentsOption));
        if (!initialized && !recentsFile && !parser.isSet(noRecentsOption)) {
            // The standard list is unreadable (broken, or written by a newer engine). Opening a project does not
            // depend on it: say so and go on with a list kept in memory.
            qWarning().noquote() << "the list of recent projects is unusable and is not kept this time -"
                                 << QString::fromStdString(initialized.error().ToString());
            initialized = proj::Init(std::nullopt, false);
        }
        if (!initialized) {
            qCritical().noquote() << "cannot start the project system -"
                                  << QString::fromStdString(initialized.error().ToString());
            return exit_code::kSoftware;
        }
        projectManager.Activate();

        if (auto opened = proj::Open(projectPath.toStdString()); !opened) {
            qCritical().noquote() << "cannot open the project" << projectPath << "-"
                                  << QString::fromStdString(opened.error().ToString());
            return ExitCodeFor(opened.error().kind);
        }
        if (auto info = proj::GetInfo(); info) {
            project = std::move(*info);
        } else {
            qCritical().noquote() << "cannot read the project's information -"
                                  << QString::fromStdString(info.error().ToString());
            return exit_code::kSoftware;
        }
        if (auto warnings = proj::Warnings(); warnings) {
            for (const std::string& warning : *warnings) {
                qWarning().noquote() << "project:" << QString::fromStdString(warning);
            }
        }
        if (project->engineOlder) {
            qWarning().noquote() << "project:" << QString::fromStdString(project->name)
                                 << "was made for an older engine version ("
                                 << QString::fromStdString(project->engineVersion) << ")";
        }
        if (const auto recents = proj::RecentsErrorMessage(); recents) {
            qWarning().noquote() << "project: the list of recent projects could not be saved -"
                                 << QString::fromStdString(*recents);
        }

        // Through the project system, so the process remembers which project it serves.
        if (auto started = proj::StartVfs(cv_ffi::vfs::Mode::Development); !started) {
            qCritical().noquote() << "cannot start the virtual file system for the project -"
                                  << QString::fromStdString(started.error().ToString());
            return ExitCodeFor(started.error().kind);
        }
    }

    int exitCode = 0;
    {
        editor::EditorWindow window;
        if (project) {
            window.setProject(QString::fromStdString(project->name), QString::fromStdString(project->rootDir));
            window.useProjectAssets();
        }
        if (smokeFrames != 0) {
            window.enableSmokeTest(smokeFrames);
            if (parser.isSet(lossOption)) {
                window.enableDeviceLossTest();
            }
            if (parser.isSet(expectAssetsOption)) {
                window.requireProjectAssets();
            }
        }
        window.show();
        exitCode = QApplication::exec();
    } // the renderer is fully torn down here — after this, validation has said everything it will say

    if (smokeFrames != 0 && exitCode == 0 && renderer::ValidationErrorCount() != 0) {
        qCritical() << "editor smoke test: the validation layer reported errors (see the [vulkan] lines above)";
        return editor::smoke_exit::kValidationErrors;
    }
    return exitCode;
}
