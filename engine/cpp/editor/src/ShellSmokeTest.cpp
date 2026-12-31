#include "ShellSmokeTest.hpp"

#include <QAction>
#include <QApplication>
#include <QCloseEvent>
#include <QCoreApplication>
#include <QDir>
#include <QFile>
#include <QFileInfo>
#include <QImage>
#include <QLabel>
#include <QMainWindow>
#include <QMenu>
#include <QMenuBar>
#include <QModelIndex>
#include <QStatusBar>
#include <QString>
#include <QStringList>
#include <algorithm>
#include <cstdio>

#include <QTemporaryDir>

#include "cv-ffi/Project.hpp"
#include "project/ProjectService.hpp"
#include "ui/ProjectPanel.hpp"
#include "ui/ProjectSettingsDialog.hpp"
#include "ui/ProjectShell.hpp"
#include "ui/UnsavedChangesGuard.hpp"

namespace editor {

namespace {

namespace project = cv_ffi::project;

// process-wide state, intentionally mutable
// NOLINTNEXTLINE(cppcoreguidelines-avoid-non-const-global-variables)
int g_failures = 0;

void Check(bool ok, const char* what)
{
    if (!ok) {
        std::fprintf(stderr, "FAIL: %s\n", what);
        ++g_failures;
    }
}

bool WriteFile(const QString& path, const QByteArray& content)
{
    QDir().mkpath(QFileInfo(path).absolutePath());
    QFile file(path);
    if (!file.open(QIODevice::WriteOnly)) {
        return false;
    }
    return file.write(content) == content.size();
}

/// The action of a menu with this text (without mnemonics), or null.
QAction* FindAction(const QMenu* menu, const QString& text)
{
    const auto actions = menu->actions();
    if (const auto it = std::ranges::find_if(
            actions, [&](const auto& action) { return action->text().remove(QLatin1Char('&')) == text; }
        );
        it != std::ranges::end(actions)) {
        return *it;
    }
    return nullptr;
}

QString NativeOrEmpty(const QStringList& list, int index)
{
    return index >= 0 && index < list.size() ? list.at(index) : QString();
}

void Reset(RestartRequest& restart, int& quits)
{
    restart = RestartRequest{};
    quits = 0;
}

// TODO: split this function
// NOLINTNEXTLINE(readability-function-cognitive-complexity)
void TestShellWithProject(ProjectService& service, const QString& parent)
{
    QMainWindow window;
    window.setCentralWidget(new QLabel(QStringLiteral("viewport"), &window));
    RestartRequest restart;
    int quits = 0;
    ProjectShell::Options options;
    options.passThroughArguments = {QStringLiteral("--no-recents")};
    ProjectShell shell(&service, window, restart, options);
    shell.setQuitFunction([&quits] { ++quits; });

    // the test has already established that the value exists
    // NOLINTNEXTLINE(bugprone-unchecked-optional-access)
    const QString root = QString::fromStdString(service.info()->rootDir);
    // the test has already established that the value exists
    // NOLINTNEXTLINE(bugprone-unchecked-optional-access)
    const QString manifest = QString::fromStdString(service.info()->manifestPath);

    // -- menus ---------------------------------------------------------------------------------------------
    Check(window.menuBar()->actions().size() == 2, "the menu bar has File and View");
    Check(shell.fileMenu() != nullptr && shell.fileMenu()->title().remove(QLatin1Char('&')) == "File", "a File menu");
    Check(shell.viewMenu() != nullptr && shell.viewMenu()->title().remove(QLatin1Char('&')) == "View", "a View menu");
    for (const char* text : {
             "New Project…",
             "Open Folder…",
             "Open Project File…",
             "Open Recent",
             "Project Settings…",
             "Close Project",
             "Exit",
         }) {
        Check(FindAction(shell.fileMenu(), QString::fromUtf8(text)) != nullptr, text);
    }
    Check(shell.newAction()->isEnabled(), "New Project is enabled with a project service");
    Check(shell.closeAction()->isEnabled(), "Close Project is enabled while a project is open");
    Check(
        shell.settingsAction() != nullptr && shell.settingsAction()->isEnabled() && shell.canEditSettings(),
        "Project Settings is enabled while the manager has this editor's project open"
    );
    Check(FindAction(shell.viewMenu(), "Project") != nullptr, "the View menu toggles the Project dock");

    // -- status bar ----------------------------------------------------------------------------------------
    Check(
        shell.statusLabel() != nullptr && shell.statusLabel()->text().contains("Shell Project"),
        "the status bar says which project this is"
    );
    Check(shell.statusLabel()->toolTip().contains(QFileInfo(root).fileName()), "and its folder is the tooltip");

    // -- the Project dock ----------------------------------------------------------------------------------
    ProjectPanel* panel = shell.panel();
    Check(panel != nullptr, "there is a Project dock");
    if (panel == nullptr) {
        return;
    }
    Check(panel->projectName() == "Shell Project", "the dock shows the project's name");
    Check(panel->folderText() == root, "and its folder");
    Check(panel->warningsText() == "none", "and that it opened without warnings");
    const QStringList expectedRoots{"Assets", "Config", "Mods", "Packages", "Source", "Build", "Cache", "Logs", "Temp"};
    Check(panel->rootNames() == expectedRoots, "the tree lists the nine folders of a project, versioned ones first");

    const QModelIndex assets = panel->indexOf(QModelIndex(), "Assets");
    Check(assets.isValid() && panel->childNames(assets).isEmpty(), "a folder is not listed until it is expanded");
    panel->expand(assets);
    Check(ProjectPanel::isAvailable(assets), "Assets can be listed through the VFS");
    const QStringList assetChildren = panel->childNames(assets);
    Check(assetChildren.contains("shaders") && assetChildren.contains("readme.md"), "Assets lists what is in it");
    Check(assetChildren.indexOf("shaders") < assetChildren.indexOf("readme.md"), "folders come before files");
    const QModelIndex shaders = panel->indexOf(assets, "shaders");
    panel->expand(shaders);
    Check(panel->childNames(shaders) == QStringList({"a.txt"}), "a sub-folder is listed when it is expanded");
    for (const QString& name : expectedRoots) {
        panel->expand(
            panel->indexOf(QModelIndex(), name)
        ); // a root that cannot be listed (not there yet) must not break anything
    }
    Check(ProjectPanel::isAvailable(panel->indexOf(QModelIndex(), "Config")), "Config can be listed");

    window.resize(1000, 640);
    window.show();
    QCoreApplication::processEvents();
    Check(!window.grab().toImage().isNull(), "the window with the dock renders");

    // -- opening the project this editor is for does nothing -------------------------------------------------------
    Reset(restart, quits);
    shell.requestOpen(root);
    Check(!restart.pending && quits == 0, "opening this editor's own project does not restart");
    Check(window.statusBar()->currentMessage().contains("open on"), "and says so in the status bar");
    shell.requestOpen(manifest);
    Check(!restart.pending && quits == 0, "the same through its .coreproject file");
    shell.requestOpen(QString());
    Check(!restart.pending, "an empty path does nothing");

    // -- unsaved changes are asked about before the editor leaves --------------------------------------------------
    {
        QStringList asked;
        UnsavedChangesGuard::Choice answer = UnsavedChangesGuard::Choice::Cancel;
        shell.guard().setPrompt([&](QWidget*, const QStringList& names) {
            asked = names;
            return answer;
        });

        Check(shell.settingsDialog() == nullptr, "no settings dialog before it is opened");
        shell.openProjectSettings();
        ProjectSettingsDialog* dialog = shell.settingsDialog();
        Check(
            dialog != nullptr && dialog->isVisible() && !dialog->isModal(),
            "Project Settings opens as a dialog that is not modal"
        );
        shell.openProjectSettings();
        Check(shell.settingsDialog() == dialog, "a second call shows the same dialog");
        if (dialog == nullptr) {
            return;
        }
        dialog->setConfirmDiscard(false); // the dialog's own question is not under test here

        Reset(restart, quits);
        asked.clear();
        shell.requestOpen("/some/other/project");
        Check(
            // cppcheck-suppress knownConditionTrueFalse
            restart.pending && quits == 1 && asked.isEmpty(),
            "with nothing unsaved the editor leaves without asking"
        );

        dialog->setDescription("Edited in the dialog");
        Check(
            shell.guard().dirtyNames() == QStringList({"Project Settings"}),
            "the open dialog with edits is a source of unsaved changes"
        );

        Reset(restart, quits);
        answer = UnsavedChangesGuard::Choice::Cancel;
        shell.requestOpen("/some/other/project");
        Check(
            !restart.pending && quits == 0 && asked == QStringList({"Project Settings"}),
            "unsaved changes: the person is asked, naming the source"
        );
        Check(window.statusBar()->currentMessage().contains("Cancelled"), "and Cancel keeps the editor, saying so");
        shell.exitEditor();
        Check(quits == 0, "Exit asks too, and Cancel keeps the editor");
        shell.closeProject();
        Check(!restart.pending && quits == 0, "so does Close Project");
        Check(dialog->isDirty(), "and the edits are still there");

        answer = UnsavedChangesGuard::Choice::Discard;
        shell.requestOpen("/some/other/project");
        Check(restart.pending && quits == 1, "Discard goes on without saving");
        Check(
            service.info() && service.info()->description != "Edited in the dialog",
            "the discarded edit was not written"
        );

        Reset(restart, quits);
        answer = UnsavedChangesGuard::Choice::Save;
        shell.requestOpen("/some/other/project");
        Check(restart.pending && quits == 1, "Save goes on after saving");
        Check(
            service.info() && service.info()->description == "Edited in the dialog" && !dialog->isDirty(),
            "and the edit was written"
        );

        // Save that cannot save: nothing is lost silently, the editor stays.
        Reset(restart, quits);
        dialog->setProjectStartupScene("../outside.scene");
        answer = UnsavedChangesGuard::Choice::Save;
        shell.requestOpen("/some/other/project");
        Check(!restart.pending && quits == 0, "a source that cannot be saved keeps the editor open");
        Check(
            shell.guard().lastProblem() == QStringList({"Project Settings"}) &&
                window.statusBar()->currentMessage().contains("Not saved"),
            "and the status bar says which one"
        );
        Check(dialog->isDirty(), "with its edits intact");

        // The window's close button asks too.
        answer = UnsavedChangesGuard::Choice::Cancel;
        QCloseEvent refused;
        QApplication::sendEvent(&window, &refused);
        Check(!refused.isAccepted(), "closing the window with unsaved changes can be cancelled");
        Check(window.isVisible(), "and the window stays");

        // Nothing unsaved: Exit does not ask.
        dialog->revert();
        asked.clear();
        Reset(restart, quits);
        shell.exitEditor();
        Check(
            // cppcheck-suppress knownConditionTrueFalse
            quits == 1 && asked.isEmpty() && !restart.pending,
            "with nothing unsaved Exit quits without asking or restarting"
        );

        // Closing the dialog removes its source.
        dialog->close();
        QCoreApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
        Check(
            shell.settingsDialog() == nullptr && !shell.guard().hasUnsavedChanges(),
            "a closed dialog is gone and no longer guarded"
        );
        shell.guard().setPrompt({}); // back to the real question
    }

    // -- recent menu with nothing else ---------------------------------------------------------------------
    Check(shell.recentEntries().isEmpty(), "no other recent project yet");
    Check(
        shell.recentMenu()->actions().size() == 1 && !shell.recentMenu()->actions().first()->isEnabled(),
        "the Open Recent menu says there is none"
    );

    // -- New Project: the manager moves on to the new project, the panel does not -----------------------------------
    project::CreateOptions second;
    second.name = "Second Project";
    second.platforms = project::ToMask(project::Platform::Linux);
    Check(service.create(parent, second).has_value(), "create a second project (what the New Project dialog does)");
    // the test has already established that the value exists
    // NOLINTNEXTLINE(bugprone-unchecked-optional-access)
    const QString secondRoot = QString::fromStdString(service.info()->rootDir);
    Check(!shell.canEditSettings(), "once the manager moved on, the settings of the wrong project cannot be edited");
    shell.openProjectSettings(); // must not open a dialog (it would block): it says why instead
    Check(window.statusBar()->currentMessage().contains("moved on"), "and the status bar says why");
    Check(
        panel->projectName() == "Shell Project" && panel->folderText() == root,
        "the dock keeps showing this editor's project"
    );
    Check(shell.statusLabel()->text().contains("Shell Project"), "and so does the status bar");
    panel->refreshTree();
    panel->expand(panel->indexOf(QModelIndex(), "Assets"));
    Check(
        panel->childNames(panel->indexOf(QModelIndex(), "Assets")).contains("readme.md"),
        "the tree still lists this project's files (the VFS serves it)"
    );

    Check(
        shell.recentEntries().size() == 1 && shell.recentEntries().first().name == "Second Project",
        "the new project is the one Open Recent offers"
    );
    Check(
        shell.recentMenu()->actions().size() == 1 &&
            shell.recentMenu()->actions().first()->text() == "Second Project" &&
            shell.recentMenu()->actions().first()->isEnabled(),
        "the Open Recent menu follows the list"
    );

    Reset(restart, quits);
    shell.openCreatedProject();
    Check(restart.pending && quits == 1, "a created project restarts the editor");
    Check(
        restart.arguments == QStringList({"--no-recents", "--open", secondRoot}),
        "with --open and the options of this editor"
    );

    Reset(restart, quits);
    shell.openRecent(0);
    Check(
        restart.pending && quits == 1 && NativeOrEmpty(restart.arguments, 2) == secondRoot,
        "a recent project restarts the editor for it"
    );
    Reset(restart, quits);
    shell.openRecent(5);
    Check(!restart.pending && quits == 0, "a row that is not there does nothing");

    Reset(restart, quits);
    shell.closeProject();
    Check(
        restart.pending && quits == 1 && restart.arguments == QStringList({"--no-recents"}),
        "Close Project restarts with no project (the welcome screen)"
    );

    Reset(restart, quits);
    shell.exitEditor();
    Check(!restart.pending && quits == 1, "Exit quits without a restart");

    // A recent project whose folder is gone is offered, disabled.
    Check(QDir(secondRoot).removeRecursively(), "delete the second project's folder");
    emit shell.recentMenu()->aboutToShow();
    Check(
        shell.recentMenu()->actions().size() == 1 && !shell.recentMenu()->actions().first()->isEnabled(),
        "showing the Open Recent menu notices the missing folder and disables the entry"
    );
}

/// The guard on its own: sources that are clean, dirty, and unsavable.
void TestGuard()
{
    UnsavedChangesGuard guard;
    int prompts = 0;
    UnsavedChangesGuard::Choice answer = UnsavedChangesGuard::Choice::Cancel;
    QStringList asked;
    guard.setPrompt([&](QWidget*, const QStringList& names) {
        ++prompts;
        asked = names;
        return answer;
    });

    bool aDirty = false;
    bool bDirty = false;
    bool bCanSave = true;
    int aSaves = 0;
    int bSaves = 0;
    const int a = guard.addSource({
        .name = "A",
        .isDirty = [&] { return aDirty; },
        .save =
            [&] {
                ++aSaves;
                aDirty = false;
                return true;
            },
    });
    guard.addSource({
        .name = "B",
        .isDirty = [&] { return bDirty; },
        .save =
            [&] {
                ++bSaves;
                if (bCanSave) {
                    bDirty = false;
                }
                return bCanSave;
            },
    });

    Check(
        !guard.hasUnsavedChanges() && guard.confirmProceed(nullptr) && prompts == 0,
        "nothing unsaved: yes, without asking"
    );

    aDirty = true;
    bDirty = true;
    Check(guard.dirtyNames() == QStringList({"A", "B"}), "both are named, in the order they registered");
    Check(
        !guard.confirmProceed(nullptr) && prompts == 1 && asked == QStringList({"A", "B"}),
        "Cancel: no, after one question naming both"
    );
    Check(aSaves == 0 && bSaves == 0, "and nothing was saved");

    answer = UnsavedChangesGuard::Choice::Discard;
    Check(guard.confirmProceed(nullptr) && aSaves == 0 && aDirty, "Discard: yes, nothing saved");

    answer = UnsavedChangesGuard::Choice::Save;
    bCanSave = false;
    Check(!guard.confirmProceed(nullptr), "Save with a source that cannot save: no");
    Check(
        aSaves == 1 && bSaves == 1 && guard.lastProblem() == QStringList({"B"}),
        "the others were saved and the one that failed is named"
    );
    bCanSave = true;
    Check(
        guard.confirmProceed(nullptr) && bSaves == 2 && !guard.hasUnsavedChanges() && guard.lastProblem().isEmpty(),
        "Save when all can: yes"
    );

    aDirty = true;
    guard.removeSource(a);
    Check(!guard.hasUnsavedChanges(), "a removed source is not asked about");
}

void TestShellWithoutProject()
{
    QMainWindow window;
    RestartRequest restart;
    int quits = 0;
    ProjectShell shell(nullptr, window, restart);
    shell.setQuitFunction([&quits] { ++quits; });

    Check(shell.panel() == nullptr, "no project, no Project dock");
    Check(shell.statusLabel()->text() == "No project", "the status bar says so");
    Check(
        !shell.newAction()->isEnabled() && !shell.closeAction()->isEnabled() && !shell.settingsAction()->isEnabled(),
        "New Project, Project Settings and Close Project are disabled"
    );
    shell.closeProject();
    Check(!restart.pending, "Close Project does nothing without a project");
    shell.newProject();
    Check(!restart.pending, "New Project does nothing without a project service");
    shell.requestOpen("/some/project");
    Check(
        restart.pending && quits == 1 && restart.arguments == QStringList({"--open", "/some/project"}),
        "opening a project still works: it restarts with --open"
    );
    window.show();
    QCoreApplication::processEvents();
    Check(!window.grab().toImage().isNull(), "the window renders");
}

} // namespace

int RunShellSmokeTest()
{
    g_failures = 0;
    QTemporaryDir temp;
    if (!temp.isValid()) {
        std::fprintf(stderr, "FAIL: cannot make a temporary folder\n");
        return 1;
    }
    const QString parent = QDir::cleanPath(temp.path());

    ProjectService service;
    ProjectService::RecentsSetup memory;
    memory.mode = ProjectService::RecentsMode::MemoryOnly;
    if (const auto initialized = service.initialize(memory); !initialized) {
        std::fprintf(
            stderr,
            "FAIL: cannot start the project system: %s\n",
            ErrorText(initialized.error()).toLocal8Bit().constData()
        );
        return 1;
    }

    project::CreateOptions options;
    options.name = "Shell Project";
    options.platforms = project::ToMask(project::Platform::Linux);
    if (const auto created = service.create(parent, options); !created) {
        std::fprintf(
            stderr, "FAIL: cannot create the project: %s\n", ErrorText(created.error()).toLocal8Bit().constData()
        );
        return 1;
    }
    // the test has already established that the value exists
    // NOLINTNEXTLINE(bugprone-unchecked-optional-access)
    const QString root = QString::fromStdString(service.info()->rootDir);
    Check(
        WriteFile(root + "/Assets/readme.md", "hello") && WriteFile(root + "/Assets/shaders/a.txt", "x"),
        "write files into the project's Assets"
    );
    if (const auto started = service.startVfs(); !started) {
        std::fprintf(stderr, "FAIL: cannot start the VFS: %s\n", ErrorText(started.error()).toLocal8Bit().constData());
        return 1;
    }

    TestGuard();
    TestShellWithProject(service, parent);
    TestShellWithoutProject();

    if (g_failures != 0) {
        std::fprintf(stderr, "shell smoke: %d check(s) failed\n", g_failures);
        return 1;
    }
    std::printf("shell smoke: all checks passed\n");
    return 0;
}

} // namespace editor
