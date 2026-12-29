#include "ui/ProjectShell.hpp"

#include <QAction>
#include <QCloseEvent>
#include <QCoreApplication>
#include <QDir>
#include <QFileDialog>
#include <QFileInfo>
#include <QKeySequence>
#include <QLabel>
#include <QMainWindow>
#include <QMenu>
#include <QMenuBar>
#include <QStandardPaths>
#include <QStatusBar>
#include <utility>

#include "project/ProjectService.hpp"
#include "project/RecentProjectsModel.hpp"
#include "ui/NewProjectDialog.hpp"
#include "ui/ProjectPanel.hpp"
#include "ui/ProjectSettingsDialog.hpp"

namespace editor {

namespace {

QString StartFolder()
{
    const QString documents = QStandardPaths::writableLocation(QStandardPaths::DocumentsLocation);
    return documents.isEmpty() ? QDir::homePath() : documents;
}

/// A folder's identity for comparing: the project's folder whether given as the folder or as its `.coreproject` file.
QString CanonicalProjectFolder(const QString& path)
{
    const QFileInfo info(path);
    const QString folder = info.isFile() ? info.absolutePath() : info.absoluteFilePath();
    const QString canonical = QFileInfo(folder).canonicalFilePath();
    return canonical.isEmpty() ? QDir::cleanPath(folder) : canonical;
}

} // namespace

ProjectShell::ProjectShell(ProjectService* service, QMainWindow& window, RestartRequest& restart)
    : ProjectShell(service, window, restart, Options{})
{}

ProjectShell::ProjectShell(ProjectService* service, QMainWindow& window, RestartRequest& restart, Options options)
    : QObject(&window), m_service(service), m_window(window), m_restart(restart), m_options(std::move(options)),
      m_quit([] { QCoreApplication::quit(); })
{
    if (m_service != nullptr && m_service->isOpen() && m_service->info()) {
        m_projectId = QString::fromStdString(m_service->info()->id);
        m_projectRoot = QString::fromStdString(m_service->info()->rootDir);
        m_projectName = QString::fromStdString(m_service->info()->name);
    }

    buildMenus();
    m_window.installEventFilter(this);

    // The Project dock, on the left, when there is a project.
    if (!m_projectId.isEmpty()) {
        m_panel = new ProjectPanel(*m_service, &m_window);
        m_window.addDockWidget(Qt::LeftDockWidgetArea, m_panel);
        m_viewMenu->addAction(m_panel->toggleViewAction());
    }

    // Which project this is, in the status bar (the renderer's messages use the temporary message area).
    m_statusLabel = new QLabel(&m_window);
    if (m_projectId.isEmpty()) {
        m_statusLabel->setText(tr("No project"));
    } else {
        m_statusLabel->setText(tr("Project: %1").arg(m_projectName));
        m_statusLabel->setToolTip(QDir::toNativeSeparators(m_projectRoot));
    }
    m_window.statusBar()->addPermanentWidget(m_statusLabel);

    if (m_service != nullptr) {
        connect(m_service, &ProjectService::recentProjectsChanged, this, &ProjectShell::rebuildRecentMenu);
    }
    rebuildRecentMenu();
    updateActions();
}

void ProjectShell::buildMenus()
{
    QMenuBar* bar = m_window.menuBar();
    m_fileMenu = bar->addMenu(tr("&File"));

    m_newAction = m_fileMenu->addAction(tr("&New Project…"));
    m_newAction->setShortcut(QKeySequence::New);
    connect(m_newAction, &QAction::triggered, this, &ProjectShell::newProject);

    m_openFolderAction = m_fileMenu->addAction(tr("Open &Folder…"));
    m_openFolderAction->setShortcut(QKeySequence::Open);
    connect(m_openFolderAction, &QAction::triggered, this, &ProjectShell::openFolder);

    m_openFileAction = m_fileMenu->addAction(tr("Open Project &File…"));
    m_openFileAction->setShortcut(QKeySequence(Qt::CTRL | Qt::SHIFT | Qt::Key_O));
    connect(m_openFileAction, &QAction::triggered, this, &ProjectShell::openProjectFile);

    m_recentMenu = m_fileMenu->addMenu(tr("Open &Recent"));
    m_recentAction = m_recentMenu->menuAction();
    connect(m_recentMenu, &QMenu::aboutToShow, this, [this] {
        if (m_service != nullptr) {
            m_service->refreshRecents(); // a folder can vanish without an event
        }
        rebuildRecentMenu();
    });

    m_fileMenu->addSeparator();
    m_settingsAction = m_fileMenu->addAction(tr("Project &Settings…"));
    m_settingsAction->setShortcut(QKeySequence::Preferences);
    m_settingsAction->setMenuRole(QAction::NoRole);
    connect(m_settingsAction, &QAction::triggered, this, &ProjectShell::openProjectSettings);
    m_closeAction = m_fileMenu->addAction(tr("&Close Project"));
    connect(m_closeAction, &QAction::triggered, this, &ProjectShell::closeProject);

    m_fileMenu->addSeparator();
    m_exitAction = m_fileMenu->addAction(tr("E&xit"));
    m_exitAction->setShortcut(QKeySequence::Quit);
    m_exitAction->setMenuRole(QAction::QuitRole);
    connect(m_exitAction, &QAction::triggered, this, &ProjectShell::exitEditor);

    m_viewMenu = bar->addMenu(tr("&View"));
}

void ProjectShell::updateActions()
{
    const bool hasService = m_service != nullptr && m_service->isInitialized();
    m_newAction->setEnabled(hasService);
    m_recentAction->setEnabled(hasService);
    m_settingsAction->setEnabled(hasService && !m_projectId.isEmpty());
    m_closeAction->setEnabled(!m_projectId.isEmpty());
}

// -- the recent menu --------------------------------------------------------------------------------------

QList<ProjectShell::RecentEntry> ProjectShell::recentEntries() const
{
    QList<RecentEntry> entries;
    if (m_service == nullptr) {
        return entries;
    }
    const RecentProjectsModel* model = m_service->recentProjects();
    for (const RecentProjectsModel::Entry& entry : model->entries()) {
        if (entry.id == m_projectId) {
            continue; // the project this editor is for: nothing to switch to
        }
        entries.push_back({.id = entry.id, .name = entry.name, .path = entry.path, .exists = entry.exists});
    }
    return entries;
}

void ProjectShell::rebuildRecentMenu()
{
    m_recentMenu->clear();
    const QList<RecentEntry> entries = recentEntries();
    if (entries.isEmpty()) {
        QAction* none = m_recentMenu->addAction(tr("(no other recent projects)"));
        none->setEnabled(false);
        return;
    }
    for (int row = 0; row < entries.size(); ++row) {
        const RecentEntry& entry = entries.at(row);
        QAction* action = m_recentMenu->addAction(entry.name);
        action->setToolTip(QDir::toNativeSeparators(entry.path));
        action->setStatusTip(QDir::toNativeSeparators(entry.path));
        action->setEnabled(entry.exists);
        const QString path = entry.path;
        connect(action, &QAction::triggered, this, [this, path] { requestOpen(path); });
    }
}

// -- the actions ------------------------------------------------------------------------------------------

void ProjectShell::newProject()
{
    if (m_service == nullptr) {
        return;
    }
    // Create opens the new project in the project manager, which closes the one the manager had: the panel and the
    // status bar keep showing this editor's project (they do not follow other projects), and the editor restarts for
    // the new one.
    NewProjectDialog dialog(*m_service, &m_window);
    if (dialog.exec() == QDialog::Accepted) {
        openCreatedProject();
    }
}

void ProjectShell::openCreatedProject()
{
    if (m_service == nullptr || !m_service->info()) {
        return;
    }
    requestOpen(QString::fromStdString(m_service->info()->rootDir));
}

void ProjectShell::openFolder()
{
    const QString folder = QFileDialog::getExistingDirectory(&m_window, tr("Open Project Folder"), StartFolder());
    if (!folder.isEmpty()) {
        requestOpen(folder);
    }
}

void ProjectShell::openProjectFile()
{
    const QString file = QFileDialog::getOpenFileName(
        &m_window, tr("Open Project File"), StartFolder(), tr("Coreverse projects (*.coreproject);;All files (*)")
    );
    if (!file.isEmpty()) {
        requestOpen(file);
    }
}

void ProjectShell::openRecent(int row)
{
    const QList<RecentEntry> entries = recentEntries();
    if (row < 0 || row >= entries.size()) {
        return;
    }
    requestOpen(entries.at(row).path);
}

bool ProjectShell::canEditSettings() const
{
    return m_service != nullptr && !m_projectId.isEmpty() && m_service->info() &&
           QString::fromStdString(m_service->info()->id) == m_projectId;
}

void ProjectShell::openProjectSettings()
{
    if (!canEditSettings()) {
        say(tr("The project manager has moved on to another project; the editor is about to restart."));
        return;
    }
    if (m_settingsDialog != nullptr) {
        m_settingsDialog->show();
        m_settingsDialog->raise();
        m_settingsDialog->activateWindow();
        return;
    }
    // Not modal: the editor stays usable, which is what makes "unsaved changes" a real question when it is about to
    // restart or quit. The dialog registers as a source of unsaved changes for as long as it exists.
    auto* dialog = new ProjectSettingsDialog(*m_service, &m_window);
    dialog->setModal(false);
    m_settingsDialog = dialog;
    const QPointer<ProjectSettingsDialog> weak = dialog;
    const int sourceId = m_guard.addSource({
        .name = tr("Project Settings"),
        .isDirty = [weak] { return weak != nullptr && weak->isDirty(); },
        .save = [weak] { return weak == nullptr || weak->save(); },
    });
    connect(dialog, &QObject::destroyed, this, [this, sourceId] { m_guard.removeSource(sourceId); });
    connect(dialog, &QDialog::finished, dialog, &QObject::deleteLater);
    dialog->show();
}

ProjectSettingsDialog* ProjectShell::settingsDialog() const noexcept
{
    return m_settingsDialog;
}

void ProjectShell::closeProject()
{
    if (m_projectId.isEmpty()) {
        return;
    }
    restartWith(m_options.passThroughArguments);
}

void ProjectShell::exitEditor()
{
    if (!m_guard.confirmProceed(&m_window)) {
        say(m_guard.lastProblem().isEmpty()
                ? tr("Exit cancelled.")
                : tr("Not saved: %1. The editor stays open.").arg(m_guard.lastProblem().join(QStringLiteral(", "))));
        return;
    }
    m_leaveConfirmed = true; // a close event that quitting itself might cause must not ask again
    m_quit();
    m_leaveConfirmed = false;
}

void ProjectShell::requestOpen(const QString& path)
{
    if (path.trimmed().isEmpty()) {
        return;
    }
    if (isOwnProject(path)) {
        say(tr("%1 is the project this editor is open on.").arg(m_projectName));
        return;
    }
    QStringList arguments = m_options.passThroughArguments;
    arguments << QStringLiteral("--open") << path;
    restartWith(arguments);
}

bool ProjectShell::isOwnProject(const QString& path) const
{
    return !m_projectRoot.isEmpty() && CanonicalProjectFolder(path) == CanonicalProjectFolder(m_projectRoot);
}

void ProjectShell::restartWith(const QStringList& arguments)
{
    // Unsaved changes are asked about *before* anything is set in motion: a Cancel (or a source that cannot be saved)
    // leaves the editor exactly as it was.
    if (!m_guard.confirmProceed(&m_window)) {
        say(m_guard.lastProblem().isEmpty()
                ? tr("Cancelled: the editor stays on %1.")
                      .arg(m_projectName.isEmpty() ? tr("its project") : m_projectName)
                : tr("Not saved: %1. The editor stays open.").arg(m_guard.lastProblem().join(QStringLiteral(", "))));
        return;
    }
    m_restart.pending = true;
    m_restart.arguments = arguments;
    m_quit();
}

bool ProjectShell::eventFilter(QObject* watched, QEvent* event)
{
    if (watched == &m_window && event->type() == QEvent::Close && !m_leaveConfirmed && !m_restart.pending) {
        if (!m_guard.confirmProceed(&m_window)) {
            event->ignore();
            return true;
        }
        m_leaveConfirmed = true;
    }
    return QObject::eventFilter(watched, event);
}

void ProjectShell::setQuitFunction(std::function<void()> quit)
{
    m_quit = std::move(quit);
}

void ProjectShell::say(const QString& message)
{
    m_window.statusBar()->showMessage(message, 5000);
}

} // namespace editor
