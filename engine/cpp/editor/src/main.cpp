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
// Editor milestone E6: File > Project Settings (ui/ProjectSettingsDialog) edits the project's manifest, its project and
// user settings and its build configurations through the ProjectService; `--smoke-settings` is its automated test.
//
// Editor milestone E5: the window gets a File menu (New Project, Open Folder, Open Project File, Open Recent, Close
// Project, Exit), a View menu, a Project dock and a status bar entry (ui/ProjectShell). The VFS serves one project for
// the life of the process, so every way to another project restarts the editor: the shell asks, and once the window and
// the project are torn down, main() starts a new editor with `--open <path>` (or with no project for Close Project).
//
// Editor milestone E4: started without `--project` (and not as a smoke test) the editor shows the welcome screen first
// (ui/WelcomeDialog): the recent projects, New Project, Open Folder, Open Project File. The project that is picked
// there goes through the same steps below as one named on the command line.
//
// Editor milestone E2: `--project` goes through the project system (cv_ffi::project, since E3 by way of
// editor::ProjectService): the manifest is read and
// checked, the engine version compared, the layout inspected, the project is recorded in the list of recent
// projects, and only then is the VFS started *for that project* (cv_ffi::project::StartVfs). A project that
// cannot be opened ends the process with the stable CV-PROJ-* code in the message and an exit code that says what
// kind of failure it was.

#include <QApplication>
#include <QCommandLineOption>
#include <QCommandLineParser>
#include <QDebug>
#include <QFileInfo>
#include <QProcess>
#include <optional>
#include <string>
#include <utility>

#include "EditorWindow.hpp"
#include "SettingsSmokeTest.hpp"
#include "ShellSmokeTest.hpp"
#include "WelcomeSmokeTest.hpp"
#include "cv-ffi/Project.hpp"
#include "cv-ffi/Vfs.hpp"
#include "project/ProjectService.hpp"
#include "renderer/Diagnostics.hpp"
#include "ui/ProjectShell.hpp"
#include "ui/WelcomeDialog.hpp"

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

} // namespace

// TODO: split; an escaping exception may terminate
// NOLINTNEXTLINE(readability-function-cognitive-complexity,bugprone-exception-escape)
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
            "With --project or the welcome screen: keep the list of recent projects in <file> instead of the user's "
            "standard list (shared with the launcher)."
        ),
        QStringLiteral("file")
    );
    parser.addOption(recentsFileOption);
    const QCommandLineOption openOption(
        QStringLiteral("open"),
        QStringLiteral(
            "Like --project, but a project that cannot be opened is shown in the welcome screen with the reason "
            "instead of ending the editor. The editor starts itself with this when you switch projects. With "
            "--smoke-frames there is nobody to answer the welcome screen, so the project must open (or the test fails)."
        ),
        QStringLiteral("dir")
    );
    parser.addOption(openOption);
    const QCommandLineOption noWelcomeOption(
        QStringLiteral("no-welcome"),
        QStringLiteral(
            "Without --project or --open: do not show the welcome screen, open the editor with no project (the "
            "built-in scene)."
        )
    );
    parser.addOption(noWelcomeOption);
    const QCommandLineOption smokeWelcomeOption(
        QStringLiteral("smoke-welcome"),
        QStringLiteral(
            "Run the automated test of the welcome screen and the New Project dialog (in a temporary folder, with the "
            "list of recent projects in memory), then exit: 0 if every check passed. For automated tests."
        )
    );
    parser.addOption(smokeWelcomeOption);
    const QCommandLineOption smokeShellOption(
        QStringLiteral("smoke-shell"),
        QStringLiteral(
            "Run the automated test of the project shell - File menu, Project dock, status bar and switching "
            "projects - on a project in a temporary folder, then exit: 0 if every check passed. For automated tests."
        )
    );
    parser.addOption(smokeShellOption);
    const QCommandLineOption smokeSettingsOption(
        QStringLiteral("smoke-settings"),
        QStringLiteral(
            "Run the automated test of the Project Settings dialog - the tabs, saving, field errors, revert - on a "
            "project in a temporary folder, then exit: 0 if every check passed. For automated tests."
        )
    );
    parser.addOption(smokeSettingsOption);
    const QCommandLineOption noRecentsOption(
        QStringLiteral("no-recents"),
        QStringLiteral(
            "With --project or the welcome screen: keep the list of recent projects in memory only, so nothing is "
            "read or written. For automated tests."
        )
    );
    parser.addOption(noRecentsOption);
    const QCommandLineOption expectAssetsOption(
        QStringLiteral("expect-project-assets"),
        QStringLiteral(
            "With --project or --open and --smoke-frames: fail unless the scene ends up drawing with the project's own "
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

    if (parser.isSet(expectAssetsOption) &&
        (!(parser.isSet(projectOption) || parser.isSet(openOption)) || smokeFrames == 0)) {
        qCritical() << "--expect-project-assets only works together with --project or --open, and --smoke-frames";
        return 64; // EX_USAGE
    }

    // The automated tests of the project screens: each runs on its own (they start the VFS or need a clean process) and
    // cannot be combined with anything else.
    const QList<const QCommandLineOption*> smokeScreens{&smokeWelcomeOption, &smokeShellOption, &smokeSettingsOption};
    int smokeScreenCount = 0;
    for (const QCommandLineOption* screen : smokeScreens) {
        smokeScreenCount += parser.isSet(*screen) ? 1 : 0;
    }
    if (smokeScreenCount != 0) {
        if (smokeScreenCount > 1) {
            qCritical() << "--smoke-welcome, --smoke-shell and --smoke-settings cannot be combined with each other";
            return exit_code::kUsage;
        }
        for (const QCommandLineOption* other :
             {&smokeOption, &projectOption, &openOption, &recentsFileOption, &noRecentsOption, &noWelcomeOption}) {
            if (parser.isSet(*other)) {
                qCritical()
                    << "--smoke-welcome, --smoke-shell and --smoke-settings cannot be combined with other options";
                return exit_code::kUsage;
            }
        }
        if (parser.isSet(smokeWelcomeOption)) {
            return editor::RunWelcomeSmokeTest();
        }
        return parser.isSet(smokeShellOption) ? editor::RunShellSmokeTest() : editor::RunSettingsSmokeTest();
    }

    if (parser.isSet(openOption) && (parser.isSet(projectOption) || parser.isSet(noWelcomeOption))) {
        qCritical() << "--open cannot be combined with --project or --no-welcome";
        return exit_code::kUsage;
    }

    // The welcome screen is for a person: not for a smoke test, not when the editor is told to start bare.
    const bool showWelcome =
        !parser.isSet(projectOption) && !parser.isSet(openOption) && smokeFrames == 0 && !parser.isSet(noWelcomeOption);

    if ((parser.isSet(recentsFileOption) || parser.isSet(noRecentsOption)) && !parser.isSet(projectOption) &&
        !parser.isSet(openOption) && !showWelcome) {
        qCritical() << "--recents-file and --no-recents need a project to open: use --project or --open, or start the "
                       "editor without --smoke-frames and --no-welcome to get the welcome screen";
        return exit_code::kUsage;
    }
    if (parser.isSet(noWelcomeOption) && parser.isSet(projectOption)) {
        qCritical() << "--no-welcome only works without --project";
        return exit_code::kUsage;
    }

    if (parser.isSet(recentsFileOption) && parser.isSet(noRecentsOption)) {
        qCritical() << "--recents-file and --no-recents cannot be used together";
        return exit_code::kUsage;
    }

    // The project is opened here, before the first window exists, and stays open until the process ends. The
    // ProjectService owns the project manager (it is shut down, and the project closed, when the service goes out of
    // scope at the end of main()). The project manager and the VFS are both process-wide (the VFS can be started
    // once), so switching projects means starting the editor again.
    editor::ProjectService projectService;
    std::optional<cv_ffi::project::Info> project;

    // The list of recent projects: a file of the user's choosing, memory only, or the standard list.
    editor::ProjectService::RecentsSetup recents;
    if (parser.isSet(recentsFileOption)) {
        recents.mode = editor::ProjectService::RecentsMode::File;
        recents.file = parser.value(recentsFileOption);
    } else if (parser.isSet(noRecentsOption)) {
        recents.mode = editor::ProjectService::RecentsMode::MemoryOnly;
    }

    if (parser.isSet(projectOption) || parser.isSet(openOption) || showWelcome) {
        if (const auto initialized = projectService.initialize(recents); !initialized) {
            qCritical().noquote() << "cannot start the project system -" << editor::ErrorText(initialized.error());
            return exit_code::kSoftware;
        }
        if (!projectService.recentsWarning().isEmpty()) {
            // The standard list is unreadable (broken, or written by a newer engine). Opening a project does not
            // depend on it: the service went on with a list kept in memory.
            qWarning().noquote() << "the list of recent projects is unusable and is not kept this time -"
                                 << projectService.recentsWarning();
        }
    }

    if (parser.isSet(projectOption)) {
        const QString projectPath = parser.value(projectOption);
        if (!QFileInfo::exists(projectPath)) {
            // Say so plainly instead of the project system's "no .coreproject file here".
            qCritical().noquote() << "the project" << projectPath << "does not exist";
            return exit_code::kNoInput;
        }
        if (const auto opened = projectService.open(projectPath); !opened) {
            qCritical().noquote() << "cannot open the project" << projectPath << "-"
                                  << editor::ErrorText(opened.error());
            return ExitCodeFor(opened.error().kind);
        }
    } else if (parser.isSet(openOption) || showWelcome) {
        // The person picks (or creates) the project; closing the screen any other way ends the editor. With --open the
        // project that was asked for is tried first: if it opens clean the screen is not shown at all, and if it does
        // not the screen shows why (or the warnings) and the list.
        editor::WelcomeDialog welcome(projectService);
        bool picked = false;
        if (parser.isSet(openOption)) {
            const QString openPath = parser.value(openOption);
            const bool opened = welcome.openProject(openPath);
            if (smokeFrames != 0) {
                // A smoke test has nobody to answer the welcome screen: the project opens (warnings are logged below,
                // as for
                // --project) or the test fails. This is the path the editor takes after a project switch, so it is
                // tested too.
                if (!opened) {
                    qCritical().noquote() << "cannot open the project" << openPath << "-" << welcome.statusText();
                    return exit_code::kNoInput;
                }
                if (welcome.isShowingWarnings()) {
                    welcome.continueWithProject();
                }
                picked = true;
            } else {
                picked = welcome.result() == QDialog::Accepted;
            }
        }
        if (!picked && welcome.exec() != QDialog::Accepted) {
            return 0;
        }
        if (!projectService.isOpen()) {
            return 0;
        }
    }

    if (projectService.isOpen()) {
        if (!projectService.info()) {
            qCritical() << "cannot read the project's information";
            return exit_code::kSoftware;
        }
        project = projectService.info();
        for (const QString& warning : projectService.warnings()) {
            qWarning().noquote() << "project:" << warning;
        }
        if (project->engineOlder) {
            qWarning().noquote() << "project:" << QString::fromStdString(project->name)
                                 << "was made for an older engine version ("
                                 << QString::fromStdString(project->engineVersion) << ")";
        }
        if (const auto recentsError = cv_ffi::project::RecentsErrorMessage(); recentsError) {
            qWarning().noquote() << "project: the list of recent projects could not be saved -"
                                 << QString::fromStdString(*recentsError);
        }

        // Through the project system, so the process remembers which project it serves.
        if (const auto started = projectService.startVfs(); !started) {
            qCritical().noquote() << "cannot start the virtual file system for the project -"
                                  << editor::ErrorText(started.error());
            return ExitCodeFor(started.error().kind);
        }
    }

    // What a restarted editor gets besides the project: the way this one keeps the list of recent projects.
    editor::ProjectShell::Options shellOptions;
    if (parser.isSet(recentsFileOption)) {
        shellOptions.passThroughArguments << QStringLiteral("--recents-file") << parser.value(recentsFileOption);
    } else if (parser.isSet(noRecentsOption)) {
        shellOptions.passThroughArguments << QStringLiteral("--no-recents");
    }
    editor::RestartRequest restart;

    int exitCode = 0;
    {
        editor::EditorWindow window;
        editor::ProjectShell shell(
            projectService.isInitialized() ? &projectService : nullptr, window, restart, shellOptions
        );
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

    // Switching projects: this editor is gone (window, renderer, log files); close its project and start the next one.
    if (restart.pending) {
        projectService.shutdown();
        if (!QProcess::startDetached(QCoreApplication::applicationFilePath(), restart.arguments)) {
            qCritical().noquote() << "cannot start the editor again:" << QCoreApplication::applicationFilePath();
            return exit_code::kSoftware;
        }
        return exitCode;
    }

    if (smokeFrames != 0 && exitCode == 0 && renderer::ValidationErrorCount() != 0) {
        qCritical() << "editor smoke test: the validation layer reported errors (see the [vulkan] lines above)";
        return editor::smoke_exit::kValidationErrors;
    }
    return exitCode;
}
