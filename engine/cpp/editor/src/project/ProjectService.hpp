#ifndef COREVERSE_EDITOR_PROJECT_PROJECTSERVICE_HPP
#define COREVERSE_EDITOR_PROJECT_PROJECTSERVICE_HPP

#include <QObject>
#include <QString>
#include <QStringList>
#include <cstddef>
#include <optional>

#include "cv-ffi/Project.hpp"
#include "cv-ffi/Vfs.hpp"
#include "project/RecentProjectsModel.hpp"

namespace editor {

/// "<code>: <message>" of a project error as text for a message box or the log (just the message if it has no code).
[[nodiscard]] QString ErrorText(const cv_ffi::project::Error& error);

/// The editor's one door to the project system (cv_ffi::project): it owns the process-wide project manager, keeps what
/// the editor needs to know about the open project (info, warnings) and the list of recent projects as a Qt model, and
/// turns the project events into Qt signals. Everything else in the editor - menus, dialogs, panels - talks to this
/// class and never to cv_ffi::project directly, so there is one place where a change is noticed.
///
/// **Calls and results.** The methods that can fail return the `cv_ffi::project::Result` of the wrapper (kind, stable
/// `CV-PROJ-*` code, message); `ErrorText()` makes text of one. Operations that change something do not signal their
/// own success: the project system publishes an *event* for it and the service turns the event into a signal - one path
/// for every way a change can happen, whoever made it.
///
/// **State follows events.** `info()`, `isOpen()` and `warnings()` are updated from the events *before* the signal is
/// emitted, so a slot that reads them sees the state the signal is about (`projectOpened` has the new `info()`;
/// `projectClosed` has none). The events of one call arrive in the order the project system publishes them, for
/// example `projectClosed` (the project that was open), `projectCreated`, `projectOpened`, `recentProjectsChanged` for
/// a create. A failed call publishes nothing.
///
/// **Threads.** Use the service from the thread it lives in (the GUI thread). The project system takes calls from any
/// thread, though, and delivers an event on the thread that made the call; one that arrives on another thread is queued
/// to the service's thread, so signals are always emitted there.
///
/// **One per process.** The project manager, the event handler and the VFS are process-wide, so there is exactly one
/// ProjectService; a second one is a programming error. Switching to another project while the VFS serves one is not
/// possible in the same process (see StartVfs in cv-ffi): the editor starts again for that.
class ProjectService : public QObject
{
    Q_OBJECT

public:
    /// Where the list of recent projects is kept.
    enum class RecentsMode {
        Standard,   ///< The user's standard list, shared with the launcher; if it cannot be read, a list in memory.
        MemoryOnly, ///< In memory only: nothing is read or written (tests).
        File,       ///< The file named in RecentsSetup::file (an unreadable file is an error).
    };

    struct RecentsSetup {
        RecentsMode mode = RecentsMode::Standard;
        QString file; ///< Only for RecentsMode::File.
    };

    explicit ProjectService(QObject* parent = nullptr);
    ~ProjectService() override;

    ProjectService(const ProjectService&) = delete;
    ProjectService& operator=(const ProjectService&) = delete;
    ProjectService(ProjectService&&) = delete;
    ProjectService& operator=(ProjectService&&) = delete;

    // -- the manager ---------------------------------------------------------------------------------------------

    /// Creates the project manager, installs the event handler and loads the list of recent projects. Fails with the
    /// project system's error (`AlreadyInitialized` if a manager exists). With RecentsMode::Standard an unreadable list
    /// is not an error: the service goes on with a list in memory and recentsWarning() says why.
    [[nodiscard]] cv_ffi::project::Result<void> initialize(const RecentsSetup& recents);
    /// The same with the standard list (RecentsMode::Standard).
    [[nodiscard]] cv_ffi::project::Result<void> initialize();

    /// Closes the open project (`projectClosed` is emitted), drops the manager and removes the event handler. Does
    /// nothing if the service is not initialized. The destructor calls it. The VFS, if it was started, keeps running.
    void shutdown();

    [[nodiscard]] bool isInitialized() const noexcept
    {
        return m_initialized;
    }

    /// Why the standard list of recent projects is not kept (empty if it is, or if another mode was asked for).
    [[nodiscard]] const QString& recentsWarning() const noexcept
    {
        return m_recentsWarning;
    }

    // -- open, create, close -------------------------------------------------------------------------------------

    [[nodiscard]] cv_ffi::project::Result<void>
    open(const QString& path, cv_ffi::project::OpenFlags flags = cv_ffi::project::OpenFlags::None);
    [[nodiscard]] cv_ffi::project::Result<void>
    create(const QString& parentDir, const cv_ffi::project::CreateOptions& options);
    /// `true` if a project was open.
    [[nodiscard]] cv_ffi::project::Result<bool> close();

    /// Starts the VFS for the open project (once per process; see cv_ffi::project::StartVfs).
    [[nodiscard]] cv_ffi::project::Result<void> startVfs(
        cv_ffi::vfs::Mode mode = cv_ffi::vfs::Mode::Development,
        bool createMissingRoots = false,
        const QString& archivePath = {}
    );

    // -- the open project ----------------------------------------------------------------------------------------

    [[nodiscard]] bool isOpen() const noexcept
    {
        return m_info.has_value();
    }

    /// What is known about the open project; unset when none is open.
    [[nodiscard]] const std::optional<cv_ffi::project::Info>& info() const noexcept
    {
        return m_info;
    }

    /// The warnings of the last open or create, each "<code>: <message>".
    [[nodiscard]] const QStringList& warnings() const noexcept
    {
        return m_warnings;
    }

    /// An unset argument leaves that value as it is; an empty author removes it.
    [[nodiscard]] cv_ffi::project::Result<void>
    saveManifest(const std::optional<QString>& description, const std::optional<QString>& author);

    [[nodiscard]] cv_ffi::project::Result<cv_ffi::project::Settings> loadSettings(cv_ffi::project::SettingsKind kind);
    [[nodiscard]] cv_ffi::project::Result<void>
    saveSettings(cv_ffi::project::SettingsKind kind, const cv_ffi::project::Settings& settings);

    [[nodiscard]] cv_ffi::project::Result<cv_ffi::project::PlatformMask> buildPlatforms();
    [[nodiscard]] cv_ffi::project::Result<cv_ffi::project::BuildConfig>
    loadBuildConfig(cv_ffi::project::Platform platform);
    [[nodiscard]] cv_ffi::project::Result<void> saveBuildConfig(const cv_ffi::project::BuildConfig& config);

    // -- recent projects -----------------------------------------------------------------------------------------

    /// The list of recent projects, newest first; owned by the service and kept up to date.
    [[nodiscard]] RecentProjectsModel* recentProjects() const noexcept
    {
        return m_recents;
    }

    /// `true` if the project was in the list. The project itself is not touched.
    [[nodiscard]] cv_ffi::project::Result<bool> forgetRecent(const QString& id);
    [[nodiscard]] cv_ffi::project::Result<void> clearRecents();
    /// Takes the projects whose folder is gone out of the list; returns how many.
    [[nodiscard]] cv_ffi::project::Result<std::size_t> pruneRecents();

public slots:
    /// Reads the list again and checks which folders exist. The list changes by events, but a folder can be deleted
    /// without one: call this when the list is about to be shown.
    void refreshRecents();

signals:
    void projectCreated(const QString& projectId);
    void projectOpened(const QString& projectId);
    void projectClosed(const QString& projectId);
    void manifestSaved(const QString& projectId);
    void settingsSaved(const QString& projectId);
    void userSettingsSaved(const QString& projectId);
    /// `platform` is the number of a `cv_ffi::project::Platform`.
    void buildConfigSaved(const QString& projectId, int platform);
    void recentProjectsChanged();

private:
    /// The handler registered with the project system. May run on any thread; hands the event to dispatch() on the
    /// service's own thread.
    void onEvent(const cv_ffi::project::Event& event);
    void dispatch(const cv_ffi::project::Event& event);

    void refreshInfo();
    void refreshWarnings();

    bool m_initialized = false;
    std::optional<cv_ffi::project::Info> m_info;
    QStringList m_warnings;
    QString m_recentsWarning;
    RecentProjectsModel* m_recents = nullptr; // owned by this (Qt parent)
};

} // namespace editor

#endif // COREVERSE_EDITOR_PROJECT_PROJECTSERVICE_HPP
