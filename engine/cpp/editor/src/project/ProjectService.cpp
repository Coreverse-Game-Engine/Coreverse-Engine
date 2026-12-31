#include "project/ProjectService.hpp"

#include <QDateTime>
#include <QDebug>
#include <QFileInfo>
#include <QMetaObject>
#include <string>
#include <utility>

#include <QThread>

namespace editor {

namespace proj = cv_ffi::project;

namespace {

/// The one ProjectService of the process (the manager and the event handler are process-wide).
// process-wide state, intentionally mutable
// NOLINTNEXTLINE(cppcoreguidelines-avoid-non-const-global-variables)
ProjectService* g_instance = nullptr;

QString FromUtf8(const std::string& text)
{
    return QString::fromStdString(text);
}

std::optional<std::string> ToUtf8(const std::optional<QString>& text)
{
    if (!text) {
        return std::nullopt;
    }
    return text->toStdString();
}

/// The text of an RFC 3339 time as a QDateTime; invalid if it is not one.
QDateTime ParseTime(const std::optional<std::string>& text)
{
    if (!text) {
        return {};
    }
    return QDateTime::fromString(FromUtf8(*text), Qt::ISODateWithMs);
}

} // namespace

QString ErrorText(const proj::Error& error)
{
    return FromUtf8(error.ToString());
}

ProjectService::ProjectService(QObject* parent) : QObject(parent), m_recents(new RecentProjectsModel(this))
{
    Q_ASSERT_X(g_instance == nullptr, "ProjectService", "there is one ProjectService per process");
    g_instance = this;
}

ProjectService::~ProjectService()
{
    shutdown();
    if (g_instance == this) {
        g_instance = nullptr;
    }
}

// -- the manager ------------------------------------------------------------------------------------------

proj::Result<void> ProjectService::initialize()
{
    return initialize(RecentsSetup{});
}

proj::Result<void> ProjectService::initialize(const RecentsSetup& recents)
{
    std::optional<std::string> file;
    bool useStandard = false;
    switch (recents.mode) {
        case RecentsMode::Standard:
            useStandard = true;
            break;
        case RecentsMode::MemoryOnly:
            break;
        case RecentsMode::File:
            if (recents.file.isEmpty()) {
                return std::unexpected(
                    proj::Error{
                        .kind = proj::ErrorKind::InvalidArgument,
                        .code = std::string{},
                        .message = "the file for the list of recent projects is empty",
                    }
                );
            }
            file = recents.file.toStdString();
            break;
    }

    m_recentsWarning.clear();
    auto initialized = proj::Init(file, useStandard);
    if (!initialized && useStandard &&
        (initialized.error().kind == proj::ErrorKind::Format || initialized.error().kind == proj::ErrorKind::Io)) {
        // Opening a project does not depend on the standard list: go on with a list in memory and say so.
        m_recentsWarning = ErrorText(initialized.error());
        initialized = proj::Init(std::nullopt, false);
    }
    if (!initialized) {
        return initialized;
    }

    m_initialized = true;
    proj::SetEventHandler([this](const proj::Event& event) { onEvent(event); });
    refreshRecents();
    return {};
}

void ProjectService::shutdown()
{
    if (!m_initialized) {
        return;
    }
    // Shutdown closes the open project and delivers its Closed event, so the handler must still be installed.
    proj::Shutdown();
    proj::SetEventHandler({});
    m_initialized = false;
    m_info.reset();
    m_warnings.clear();
    m_recents->setEntries({});
}

// -- open, create, close ----------------------------------------------------------------------------------

// These forward to the FFI today, but belong to the service object's interface.
// NOLINTBEGIN(readability-convert-member-functions-to-static)
proj::Result<void> ProjectService::open(const QString& path, proj::OpenFlags flags)
{
    return proj::Open(path.toStdString(), flags);
}

proj::Result<void> ProjectService::create(const QString& parentDir, const proj::CreateOptions& options)
{
    return proj::Create(parentDir.toStdString(), options);
}

proj::Result<bool> ProjectService::close()
{
    return proj::Close();
}

proj::Result<void> ProjectService::startVfs(cv_ffi::vfs::Mode mode, bool createMissingRoots, const QString& archivePath)
{
    std::optional<std::string> archive;
    if (!archivePath.isEmpty()) {
        archive = archivePath.toStdString();
    }
    return proj::StartVfs(mode, archive, createMissingRoots);
}

// -- the open project -------------------------------------------------------------------------------------

proj::Result<void>
ProjectService::saveManifest(const std::optional<QString>& description, const std::optional<QString>& author)
{
    return proj::SaveManifest(ToUtf8(description), ToUtf8(author));
}

proj::Result<proj::Settings> ProjectService::loadSettings(proj::SettingsKind kind)
{
    return proj::LoadSettings(kind);
}

proj::Result<void> ProjectService::saveSettings(proj::SettingsKind kind, const proj::Settings& settings)
{
    return proj::SaveSettings(kind, settings);
}

proj::Result<proj::PlatformMask> ProjectService::buildPlatforms()
{
    return proj::BuildPlatforms();
}

proj::Result<proj::BuildConfig> ProjectService::loadBuildConfig(proj::Platform platform)
{
    return proj::LoadBuildConfig(platform);
}

proj::Result<void> ProjectService::saveBuildConfig(const proj::BuildConfig& config)
{
    return proj::SaveBuildConfig(config);
}

// -- recent projects --------------------------------------------------------------------------------------

proj::Result<bool> ProjectService::forgetRecent(const QString& id)
{
    return proj::ForgetRecent(id.toStdString());
}

proj::Result<void> ProjectService::clearRecents()
{
    return proj::ClearRecents();
}

proj::Result<std::size_t> ProjectService::pruneRecents()
{
    return proj::PruneRecents();
}
// NOLINTEND(readability-convert-member-functions-to-static)

void ProjectService::refreshRecents()
{
    if (!m_initialized) {
        m_recents->setEntries({});
        return;
    }
    const auto recents = proj::Recents();
    if (!recents) {
        qWarning().noquote() << "project: cannot read the list of recent projects -" << ErrorText(recents.error());
        return;
    }
    QList<RecentProjectsModel::Entry> entries;
    entries.reserve(static_cast<qsizetype>(recents->size()));
    for (const proj::RecentProject& recent : *recents) {
        RecentProjectsModel::Entry entry;
        entry.id = FromUtf8(recent.id);
        entry.name = FromUtf8(recent.name);
        entry.path = FromUtf8(recent.path);
        entry.lastOpened = ParseTime(recent.lastOpened);
        entry.exists = QFileInfo::exists(entry.path);
        entries.push_back(std::move(entry));
    }
    m_recents->setEntries(std::move(entries));
}

// -- events -----------------------------------------------------------------------------------------------

void ProjectService::onEvent(const proj::Event& event)
{
    if (QThread::currentThread() == thread()) {
        dispatch(event);
        return;
    }
    // Another thread made the call that caused the event: signals are emitted on the service's thread. The context
    // object makes Qt drop the call if the service is gone by then.
    // only allocation failure can throw here; terminating is acceptable
    // NOLINTNEXTLINE(bugprone-exception-escape)
    QMetaObject::invokeMethod(this, [this, event] { dispatch(event); }, Qt::QueuedConnection);
}

void ProjectService::dispatch(const proj::Event& event)
{
    const QString id = FromUtf8(event.projectId);
    switch (event.kind) {
        case proj::EventKind::Created:
            emit projectCreated(id);
            break;
        case proj::EventKind::Opened:
            refreshInfo();
            refreshWarnings();
            emit projectOpened(id);
            break;
        case proj::EventKind::Closed:
            m_info.reset();
            m_warnings.clear();
            emit projectClosed(id);
            break;
        case proj::EventKind::ManifestSaved:
            refreshInfo();
            emit manifestSaved(id);
            break;
        case proj::EventKind::SettingsSaved:
            emit settingsSaved(id);
            break;
        case proj::EventKind::UserSettingsSaved:
            emit userSettingsSaved(id);
            break;
        case proj::EventKind::BuildConfigSaved:
            emit buildConfigSaved(id, event.platform ? static_cast<int>(*event.platform) : -1);
            break;
        case proj::EventKind::RecentsChanged:
            refreshRecents();
            emit recentProjectsChanged();
            break;
        case proj::EventKind::Unknown:
            break; // an event of a newer project system: nothing to do
    }
}

void ProjectService::refreshInfo()
{
    auto info = proj::GetInfo();
    if (!info) {
        // The project was closed in the meantime (another thread); its Closed event follows.
        qWarning().noquote() << "project: cannot read the project's information -" << ErrorText(info.error());
        m_info.reset();
        return;
    }
    m_info = std::move(*info);
}

void ProjectService::refreshWarnings()
{
    m_warnings.clear();
    const auto warnings = proj::Warnings();
    if (!warnings) {
        return;
    }
    for (const std::string& warning : *warnings) {
        m_warnings.push_back(FromUtf8(warning));
    }
}

} // namespace editor
