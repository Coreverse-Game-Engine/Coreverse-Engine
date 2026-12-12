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

#include <QApplication>
#include <QCommandLineOption>
#include <QCommandLineParser>
#include <QDebug>
#include <QDir>

#include "EditorWindow.hpp"
#include "cv-ffi/Vfs.hpp"
#include "renderer/Diagnostics.hpp"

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
            "Open the project in <dir>: the scene's shader and texture are loaded from its Assets/shaders and "
            "Assets/textures folders (through the VFS); anything missing falls back to the built-in one."
        ),
        QStringLiteral("dir")
    );
    parser.addOption(projectOption);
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

    // The VFS is a process-wide, initialize-once service (cv_ffi::vfs::Init): a project is opened here,
    // before the first window exists, and stays open until the process ends.
    if (parser.isSet(projectOption)) {
        const QString projectRoot = parser.value(projectOption);
        if (!QDir(projectRoot).exists()) {
            // The VFS would accept a folder that is not there and every file would then "fall back"; a mistyped
            // path deserves an error instead.
            qCritical().noquote() << "the project folder" << projectRoot << "does not exist";
            return 66; // EX_NOINPUT
        }
        if (auto opened = cv_ffi::vfs::Init(projectRoot.toStdString(), cv_ffi::vfs::Mode::Development); !opened) {
            qCritical().noquote() << "cannot open the project" << projectRoot << "-"
                                  << QString::fromStdString(opened.error());
            return 66; // EX_NOINPUT
        }
    }

    int exitCode = 0;
    {
        editor::EditorWindow window;
        if (parser.isSet(projectOption)) {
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
