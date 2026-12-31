#ifndef COREVERSE_EDITOR_UI_PROJECTSHELL_HPP
#define COREVERSE_EDITOR_UI_PROJECTSHELL_HPP

#include <QObject>
#include <QPointer>
#include <QString>
#include <QStringList>
#include <functional>

#include "ui/UnsavedChangesGuard.hpp"

class QAction;
class QLabel;
class QMainWindow;
class QMenu;

namespace editor {

class ProjectPanel;
class ProjectService;
class ProjectSettingsDialog;

/// Set by the shell when the editor has to start again to work on another project (or on none); read by `main()` once
/// the window is gone, which then starts the new process.
///
/// Why a restart: the VFS can be started once per process and then serves one project for the rest of it, so the editor
/// process belongs to its project. Switching means: close this editor, start a new one with the other project. The new
/// process gets `--open <path>` (not `--project`): a project that cannot be opened is then shown in the welcome screen
/// with the reason, instead of the new editor vanishing.
struct RestartRequest {
    bool pending = false;
    QStringList arguments; ///< For the new process (without the program).
};

/// What the editor adds to its main window for projects: the **File** menu (New Project, Open Folder, Open Project
/// File, Open Recent, Close Project, Exit), the **View** menu with the toggle of the Project dock, the Project dock
/// itself (ProjectPanel) and, in the status bar, which project this is. It is a QObject that lives as long as the
/// window; it owns no window. Create it once the window exists and, if a project is open, after the VFS was started.
///
/// Switching projects never happens in place: every menu action that leads to another project (or to none) fills in the
/// RestartRequest and quits the application. `main()` starts the new editor after this one is fully torn down, so the
/// two never share the project's `Logs/` folder.
///
/// Without a ProjectService (the editor started with `--no-welcome` and no project) New Project, Open Recent and Close
/// Project are disabled; opening a folder or a project file still works (it restarts with `--open`).
class ProjectShell : public QObject
{
    Q_OBJECT

public:
    struct Options {
        /// Arguments every restarted editor gets, e.g. the `--recents-file <file>` / `--no-recents` of this one.
        QStringList passThroughArguments;
    };

    /// `service` may be null. The shell does not own anything it is given.
    ProjectShell(ProjectService* service, QMainWindow& window, RestartRequest& restart, Options options);
    ProjectShell(ProjectService* service, QMainWindow& window, RestartRequest& restart);

    // -- what the actions do (also how a test drives them) ------------------------------------------------------

    /// Shows the New Project dialog; if it creates a project, restarts the editor for it.
    void newProject();
    void openFolder();
    void openProjectFile();
    /// Restarts the editor for the recent project in `row` of the list (see recentEntries()).
    void openRecent(int row);
    /// Shows the Project Settings dialog (ui/ProjectSettingsDialog) for this editor's project, if canEditSettings().
    /// The dialog is not modal: it stays open next to the editor, and its unsaved edits are guarded (see guard()). A
    /// second call brings the open one to the front.
    void openProjectSettings();
    /// The open Project Settings dialog, or null.
    [[nodiscard]] ProjectSettingsDialog* settingsDialog() const noexcept;
    /// Whether the project manager still has this editor's project open: the settings of the manager's *current*
    /// project are what the dialog would change, and after the New Project dialog created another project that is not
    /// this one (the editor is about to restart for it).
    [[nodiscard]] bool canEditSettings() const;
    /// Restarts the editor with no project: it shows the welcome screen.
    void closeProject();
    void exitEditor();

    /// Restarts the editor for the project in `path` (a folder or its `.coreproject` file). Does nothing - but says so
    /// in the status bar - if that is the project this editor is for.
    void requestOpen(const QString& path);
    /// What the New Project dialog does after it created a project: restarts the editor for it.
    void openCreatedProject();

    /// The recent projects the Open Recent menu offers: every one except this editor's own project.
    struct RecentEntry {
        QString id;
        QString name;
        QString path;
        bool exists = true;
    };
    [[nodiscard]] QList<RecentEntry> recentEntries() const;

    // -- parts (null if there is none) -------------------------------------------------------------------------
    [[nodiscard]] QMenu* fileMenu() const noexcept
    {
        return m_fileMenu;
    }
    [[nodiscard]] QMenu* recentMenu() const noexcept
    {
        return m_recentMenu;
    }
    [[nodiscard]] QMenu* viewMenu() const noexcept
    {
        return m_viewMenu;
    }
    [[nodiscard]] ProjectPanel* panel() const noexcept
    {
        return m_panel;
    }
    [[nodiscard]] QLabel* statusLabel() const noexcept
    {
        return m_statusLabel;
    }
    [[nodiscard]] QAction* newAction() const noexcept
    {
        return m_newAction;
    }
    [[nodiscard]] QAction* closeAction() const noexcept
    {
        return m_closeAction;
    }
    [[nodiscard]] QAction* settingsAction() const noexcept
    {
        return m_settingsAction;
    }
    [[nodiscard]] QAction* exitAction() const noexcept
    {
        return m_exitAction;
    }

    /// Everything that ends or restarts the editor - Exit, the window's close button, every way to another project -
    /// asks this first. Things that can hold unsaved changes register as sources (the Project Settings dialog does);
    /// with none, nothing is asked.
    [[nodiscard]] UnsavedChangesGuard& guard() noexcept
    {
        return m_guard;
    }

    /// Replaces what "quit" does (default: QCoreApplication::quit()); for tests.
    void setQuitFunction(std::function<void()> quit);

protected:
    /// Watches the main window's close event: with unsaved changes the person is asked first, and Cancel keeps the
    /// window.
    bool eventFilter(QObject* watched, QEvent* event) override;

private:
    void buildMenus();
    void rebuildRecentMenu();
    void updateActions();
    void restartWith(const QStringList& arguments);
    [[nodiscard]] bool isOwnProject(const QString& path) const;
    void say(const QString& message);

    ProjectService* m_service;
    QMainWindow& m_window;
    RestartRequest& m_restart;
    Options m_options;
    std::function<void()> m_quit;

    QString m_projectId;   ///< The project this editor is for (empty if none).
    QString m_projectRoot; ///< Its folder.
    QString m_projectName;

    QMenu* m_fileMenu = nullptr;
    QMenu* m_recentMenu = nullptr;
    QMenu* m_viewMenu = nullptr;
    QAction* m_newAction = nullptr;
    QAction* m_openFolderAction = nullptr;
    QAction* m_openFileAction = nullptr;
    QAction* m_recentAction = nullptr;
    QAction* m_settingsAction = nullptr;
    QAction* m_closeAction = nullptr;
    QAction* m_exitAction = nullptr;
    ProjectPanel* m_panel = nullptr;
    QLabel* m_statusLabel = nullptr;
    UnsavedChangesGuard m_guard;
    QPointer<ProjectSettingsDialog> m_settingsDialog;
    bool m_leaveConfirmed =
        false; ///< The guard said yes and the editor is on its way out: the close event must not ask again.
};

} // namespace editor

#endif // COREVERSE_EDITOR_UI_PROJECTSHELL_HPP
