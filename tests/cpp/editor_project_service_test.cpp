// Editor milestone E3 proof: editor::ProjectService and editor::RecentProjectsModel (engine/cpp/editor/src/project)
// against the real project system through cv-ffi: the project events become Qt signals in the order the project system
// publishes them, the state the service keeps (info, warnings) is already current when a signal is emitted, a failed
// call signals nothing, an event that arrives on another thread is delivered on the service's thread, and the list of
// recent projects is a model that follows the events.
//
// It needs QtCore only (QCoreApplication, no display, no GPU) and keeps the list of recent projects in memory or in a
// file under the temporary directory, so it never touches the user's own list.
//
// Runs on the desktop platforms only (Linux, macOS, Windows).

#include <QCoreApplication>
#include <QDateTime>
#include <QDir>
#include <QFile>
#include <QList>
#include <QString>
#include <QStringList>
#include <QVariant>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <filesystem>
#include <gtest/gtest.h>
#include <optional>
#include <source_location>
#include <string>
#include <string_view>
#include <thread>
#include <utility>

#include <QThread>

#include "cv-test/Check.hpp"
#include "project/ProjectService.hpp"
#include "project/RecentProjectsModel.hpp"

namespace {

namespace project = cv_ffi::project;
namespace fs = std::filesystem;
using editor::ProjectService;
using editor::RecentProjectsModel;
using project::ErrorKind;
using project::Platform;

using cv_test::Check;

template <typename T>
void CheckError(
    const project::Result<T>& result,
    ErrorKind kind,
    std::string_view what,
    std::source_location where = std::source_location::current()
)
{
    SCOPED_TRACE(testing::Message() << where.file_name() << ':' << where.line());
    if (result.has_value()) {
        ADD_FAILURE() << what << " (it succeeded)";
        return;
    }
    if (result.error().kind != kind) {
        ADD_FAILURE() << what << " (kind " << static_cast<unsigned>(result.error().kind) << ", wanted "
                      << static_cast<unsigned>(kind) << ": " << result.error().ToString() << ')';
    }
}

std::string Utf8(const fs::path& path)
{
    const std::u8string text = path.u8string();
    return {reinterpret_cast<const char*>(text.data()), text.size()};
}

/// A fresh, empty folder under the temporary directory; removed by the destructor.
class TempDir
{
public:
    TempDir()
    {
        const auto stamp = std::chrono::steady_clock::now().time_since_epoch().count();
        m_path = fs::temp_directory_path() / ("cv-editor-service-test-" + std::to_string(stamp));
        fs::create_directories(m_path);
    }
    TempDir(const TempDir&) = delete;
    TempDir& operator=(const TempDir&) = delete;
    // only allocation failure can throw here; terminating is acceptable
    // NOLINTNEXTLINE(bugprone-exception-escape)
    ~TempDir()
    {
        std::error_code ignored;
        fs::remove_all(m_path, ignored);
    }

    [[nodiscard]] const fs::path& Path() const
    {
        return m_path;
    }

private:
    fs::path m_path;
};

/// Records every signal of the service as text ("opened:<id>"), and what the service's state looked like at the time.
class Recorder
{
public:
    explicit Recorder(ProjectService& service)
    {
        using S = ProjectService;
        QObject::connect(&service, &S::projectCreated, &service, [this](const QString& id) {
            m_log << "created:" + id;
        });
        QObject::connect(&service, &S::projectOpened, &service, [this, &service](const QString& id) {
            m_log << "opened:" + id;
            m_openedHadInfo =
                service.isOpen() && service.info().has_value() && QString::fromStdString(service.info()->id) == id;
        });
        QObject::connect(&service, &S::projectClosed, &service, [this, &service](const QString& id) {
            m_log << "closed:" + id;
            m_closedHadNoInfo = !service.isOpen() && !service.info().has_value();
        });
        QObject::connect(&service, &S::manifestSaved, &service, [this, &service](const QString& id) {
            m_log << "manifest:" + id;
            m_manifestDescription = service.info() ? QString::fromStdString(service.info()->description) : QString();
            m_manifestOnServiceThread = QThread::currentThread() == service.thread();
        });
        QObject::connect(&service, &S::settingsSaved, &service, [this](const QString& id) {
            m_log << "settings:" + id;
        });
        QObject::connect(&service, &S::userSettingsSaved, &service, [this](const QString& id) {
            m_log << "user-settings:" + id;
        });
        QObject::connect(&service, &S::buildConfigSaved, &service, [this](const QString& id, int platform) {
            m_log << "build:" + id + ":" + QString::number(platform);
        });
        QObject::connect(&service, &S::recentProjectsChanged, &service, [this] { m_log << QStringLiteral("recents"); });
    }

    /// Takes the signals recorded since the last call, as kinds without ids ("opened", "closed:", ...).
    [[nodiscard]] QStringList Take()
    {
        QStringList kinds;
        for (const QString& entry : m_log) {
            kinds << entry.section(':', 0, 0);
        }
        m_log.clear();
        return kinds;
    }

    [[nodiscard]] const QStringList& Raw() const
    {
        return m_log;
    }
    void Clear()
    {
        m_log.clear();
    }

    bool m_openedHadInfo = false;
    bool m_closedHadNoInfo = false;
    bool m_manifestOnServiceThread = false;
    QString m_manifestDescription;

private:
    QStringList m_log;
};

/// Counts the resets of a model.
struct ResetCounter {
    explicit ResetCounter(QAbstractItemModel& model)
    {
        QObject::connect(&model, &QAbstractItemModel::modelReset, &model, [this] { ++count; });
    }
    int count = 0;
};

QString NameAt(const RecentProjectsModel& model, int row)
{
    return model.index(row, 0).data(RecentProjectsModel::NameRole).toString();
}

// -- the tests ----------------------------------------------------------------------------------------------

void TestModel()
{
    RecentProjectsModel model;
    Check(model.rowCount() == 0, "a new model is empty");
    ResetCounter resets(model);

    RecentProjectsModel::Entry first;
    first.id = "id-1";
    first.name = "First";
    first.path = "/p/first";
    first.lastOpened = QDateTime::fromString("2026-12-19T12:00:00Z", Qt::ISODate);
    first.exists = true;
    RecentProjectsModel::Entry second;
    second.id = "id-2";
    second.name = "Second";
    second.path = "/p/second";
    second.exists = false;

    model.setEntries({first, second});
    Check(model.rowCount() == 2 && resets.count == 1, "setEntries replaces the list with one reset");
    Check(model.index(0, 0).data(Qt::DisplayRole).toString() == "First", "DisplayRole is the name");
    Check(model.index(0, 0).data(Qt::ToolTipRole).toString() == "/p/first", "ToolTipRole is the folder");
    Check(model.index(0, 0).data(RecentProjectsModel::IdRole).toString() == "id-1", "IdRole");
    Check(
        model.index(0, 0).data(RecentProjectsModel::LastOpenedRole).toDateTime().isValid(),
        "LastOpenedRole holds a time"
    );
    Check(
        !model.index(1, 0).data(RecentProjectsModel::LastOpenedRole).toDateTime().isValid(),
        "an unknown time is invalid"
    );
    Check(model.index(0, 0).data(RecentProjectsModel::ExistsRole).toBool(), "ExistsRole true");
    Check(!model.index(1, 0).data(RecentProjectsModel::ExistsRole).toBool(), "ExistsRole false");
    Check(!model.index(5, 0).data(Qt::DisplayRole).isValid(), "an index past the end gives no data");
    Check(model.rowCount(model.index(0, 0)) == 0, "a list has no children");
    Check(model.rowOfId("id-2") == 1 && model.rowOfId("nope") == -1, "rowOfId");
    Check(
        model.entryAt(1) != nullptr && model.entryAt(1)->name == "Second" && model.entryAt(2) == nullptr &&
            model.entryAt(-1) == nullptr,
        "entryAt"
    );

    model.setEntries({first, second});
    Check(resets.count == 1, "an equal list changes nothing (no reset)");
    model.setEntries({second});
    Check(model.rowCount() == 1 && resets.count == 2 && NameAt(model, 0) == "Second", "a different list resets");

    const QHash<int, QByteArray> names = model.roleNames();
    Check(
        names.value(RecentProjectsModel::IdRole) == "id" && names.value(RecentProjectsModel::PathRole) == "path" &&
            names.value(RecentProjectsModel::ExistsRole) == "exists",
        "role names for views"
    );
}

void TestBeforeInit()
{
    ProjectService service;
    Check(!service.isInitialized() && !service.isOpen() && !service.info().has_value(), "a new service is idle");
    Check(
        service.recentProjects() != nullptr && service.recentProjects()->rowCount() == 0,
        "its model exists and is empty"
    );
    CheckError(service.open("anywhere"), ErrorKind::NotInitialized, "open before initialize fails");
    service.shutdown();       // harmless
    service.refreshRecents(); // harmless
}

void TestInitialize(const TempDir& temp)
{
    ProjectService service;
    // A file for the list that cannot be read is an error, not a silent fallback.
    const fs::path broken = temp.Path() / "broken-recents.json";
    {
        QFile file(QString::fromStdString(Utf8(broken)));
        Check(file.open(QIODevice::WriteOnly), "write the broken list file");
        file.write("this is not a list of recent projects");
    }
    ProjectService::RecentsSetup fileSetup;
    fileSetup.mode = ProjectService::RecentsMode::File;
    fileSetup.file = QString::fromStdString(Utf8(broken));
    const auto failed = service.initialize(fileSetup);
    Check(!failed.has_value(), "an unreadable list file fails initialize");
    Check(!service.isInitialized(), "and the service stays uninitialized");

    ProjectService::RecentsSetup emptyFile;
    emptyFile.mode = ProjectService::RecentsMode::File;
    CheckError(service.initialize(emptyFile), ErrorKind::InvalidArgument, "File mode without a file is refused");

    ProjectService::RecentsSetup memory;
    memory.mode = ProjectService::RecentsMode::MemoryOnly;
    Check(service.initialize(memory).has_value(), "initialize with a list in memory succeeds");
    Check(service.isInitialized() && service.recentsWarning().isEmpty(), "initialized, no warning");
    CheckError(service.initialize(memory), ErrorKind::AlreadyInitialized, "a second initialize fails");
    service.shutdown();
    Check(!service.isInitialized(), "shutdown un-initializes");
}

/// Everything that needs an open project, in one service, in the order it happens.
void TestLifecycle(const TempDir& temp)
{
    ProjectService service;
    ProjectService::RecentsSetup memory;
    memory.mode = ProjectService::RecentsMode::MemoryOnly;
    Check(service.initialize(memory).has_value(), "initialize");
    Recorder recorder(service);
    ResetCounter resets(*service.recentProjects());
    const QString parent = QString::fromStdString(Utf8(temp.Path()));

    // -- create ---------------------------------------------------------------------------------------------
    project::CreateOptions options;
    options.name = "My Game";
    options.description = "A test project";
    options.author = "Ada";
    options.platforms = project::ToMask(Platform::Linux) | project::ToMask(Platform::Windows);
    const auto created = service.create(parent, options);
    Check(created.has_value(), "create succeeds");
    if (!created) {
        std::fprintf(stderr, "  %s\n", editor::ErrorText(created.error()).toStdString().c_str());
        return;
    }
    const QStringList createKinds = recorder.Take();
    Check(createKinds == QStringList({"created", "opened", "recents"}), "create signals created, opened, recents");
    Check(recorder.m_openedHadInfo, "projectOpened sees the new info()");
    Check(service.isOpen() && service.info() && service.info()->name == "My Game", "the project is open");
    Check(service.warnings().isEmpty(), "a fresh project has no warnings");
    // the test has already established that the value exists
    // NOLINTNEXTLINE(bugprone-unchecked-optional-access)
    const QString id = QString::fromStdString(service.info()->id);
    // the test has already established that the value exists
    // NOLINTNEXTLINE(bugprone-unchecked-optional-access)
    const std::string root = service.info()->rootDir;

    auto* model = service.recentProjects();
    Check(model->rowCount() == 1, "the new project is in the recent list");
    Check(NameAt(*model, 0) == "My Game", "its name");
    Check(model->index(0, 0).data(RecentProjectsModel::IdRole).toString() == id, "its id");
    Check(
        model->index(0, 0).data(RecentProjectsModel::PathRole).toString() == QString::fromStdString(root), "its folder"
    );
    Check(model->index(0, 0).data(RecentProjectsModel::ExistsRole).toBool(), "its folder exists");
    Check(model->index(0, 0).data(RecentProjectsModel::LastOpenedRole).toDateTime().isValid(), "it has a time");
    Check(resets.count >= 1, "the model announced the change");

    // -- a failed call signals nothing ------------------------------------------------------------------------
    const QString nowhere = QString::fromStdString(Utf8(temp.Path() / "no-such-folder"));
    const auto failedOpen = service.open(nowhere);
    Check(!failedOpen.has_value(), "opening a folder that is not there fails");
    Check(recorder.Take().isEmpty(), "a failed open signals nothing");
    // the test has already established that the value exists
    // NOLINTNEXTLINE(bugprone-unchecked-optional-access)
    Check(service.isOpen() && QString::fromStdString(service.info()->id) == id, "and leaves the open project open");
    project::CreateOptions again = options; // the folder exists and is not empty
    Check(!service.create(parent, again).has_value(), "creating over an existing project fails");
    Check(recorder.Take().isEmpty(), "a failed create signals nothing");

    // -- close, open ------------------------------------------------------------------------------------------
    const auto closed = service.close();
    Check(closed.has_value() && *closed, "close closes");
    Check(recorder.Take() == QStringList({"closed"}), "close signals closed");
    Check(recorder.m_closedHadNoInfo, "projectClosed sees no info()");
    Check(!service.isOpen(), "nothing is open");
    const auto closedAgain = service.close();
    Check(
        closedAgain.has_value() && !*closedAgain && recorder.Take().isEmpty(),
        "closing nothing is false and signals nothing"
    );

    Check(service.open(QString::fromStdString(root)).has_value(), "open succeeds");
    const QStringList openKinds = recorder.Take();
    Check(!openKinds.isEmpty() && openKinds.first() == "opened", "open signals opened first");
    // the test has already established that the value exists
    // NOLINTNEXTLINE(bugprone-unchecked-optional-access)
    Check(service.isOpen() && QString::fromStdString(service.info()->id) == id, "the same project is open again");
    Check(model->rowCount() == 1, "a project appears once in the recent list");

    // -- the manifest -----------------------------------------------------------------------------------------
    recorder.Clear();
    Check(service.saveManifest(QString("New description"), std::nullopt).has_value(), "saveManifest succeeds");
    Check(recorder.Take() == QStringList({"manifest"}), "saveManifest signals manifest");
    Check(recorder.m_manifestDescription == "New description", "manifestSaved sees the new description in info()");
    Check(service.info() && service.info()->description == "New description", "info() is current");

    // -- settings and build configurations --------------------------------------------------------------------
    project::Settings settings;
    settings.startupScene = "Scenes/Main.scene";
    settings.defaultPlatform = Platform::Linux;
    Check(service.saveSettings(project::SettingsKind::Project, settings).has_value(), "project settings save");
    Check(recorder.Take() == QStringList({"settings"}), "project settings signal settings");
    project::Settings user;
    user.defaultPlatform = Platform::Windows;
    Check(service.saveSettings(project::SettingsKind::User, user).has_value(), "user settings save");
    Check(recorder.Take() == QStringList({"user-settings"}), "user settings signal user-settings");
    const auto loaded = service.loadSettings(project::SettingsKind::Effective);
    Check(loaded.has_value() && loaded->defaultPlatform == Platform::Windows, "effective settings load");
    CheckError(
        service.saveSettings(project::SettingsKind::Effective, settings),
        ErrorKind::InvalidArgument,
        "effective settings cannot be saved"
    );
    Check(recorder.Take().isEmpty(), "and signal nothing");

    const auto mask = service.buildPlatforms();
    Check(mask.has_value() && project::Contains(*mask, Platform::Linux), "build platforms");
    auto config = service.loadBuildConfig(Platform::Linux);
    Check(config.has_value(), "a build configuration loads");
    if (config) {
        config->optimization = project::Optimization::Release;
        Check(service.saveBuildConfig(*config).has_value(), "a build configuration saves");
        const QStringList raw = recorder.Raw();
        Check(
            raw.size() == 1 && raw.first() == "build:" + id + ":" + QString::number(static_cast<int>(Platform::Linux)),
            "buildConfigSaved carries the platform"
        );
        recorder.Clear();
    }

    // -- an event from another thread is delivered on the service's thread -------------------------------------
    recorder.m_manifestOnServiceThread = false;
    std::thread other([] { (void)project::SaveManifest(std::string_view("From another thread"), std::nullopt); });
    other.join();
    Check(recorder.Raw().isEmpty(), "an event from another thread is queued, not delivered at once");
    QCoreApplication::processEvents();
    Check(recorder.Take() == QStringList({"manifest"}), "it is delivered when the service's event loop runs");
    Check(recorder.m_manifestOnServiceThread, "on the service's thread");
    Check(service.info() && service.info()->description == "From another thread", "and info() is current");

    // -- recent projects: exists, prune, forget, clear ---------------------------------------------------------
    project::CreateOptions doomed;
    doomed.name = "Doomed";
    doomed.platforms = project::ToMask(Platform::Linux);
    const fs::path doomedParent = temp.Path() / "other";
    fs::create_directories(doomedParent);
    Check(
        service.create(QString::fromStdString(Utf8(doomedParent)), doomed).has_value(), "a second project is created"
    );
    const QStringList secondKinds = recorder.Take();
    Check(
        secondKinds == QStringList({"closed", "created", "opened", "recents"}),
        "a create over an open project signals closed first"
    );
    Check(model->rowCount() == 2 && NameAt(*model, 0) == "Doomed" && NameAt(*model, 1) == "My Game", "newest first");

    Check(service.open(QString::fromStdString(root)).has_value(), "go back to the first project");
    recorder.Clear();
    std::error_code ignored;
    fs::remove_all(doomedParent / "Doomed", ignored);
    const auto missingRows = [&] {
        int missing = 0;
        for (int row = 0; row < model->rowCount(); ++row) {
            if (!model->index(row, 0).data(RecentProjectsModel::ExistsRole).toBool()) {
                ++missing;
            }
        }
        return missing;
    };
    Check(missingRows() == 0, "the model does not know the folder is gone yet");
    service.refreshRecents();
    Check(missingRows() == 1, "refreshRecents notices exactly the deleted folder");

    const auto pruned = service.pruneRecents();
    Check(pruned.has_value() && *pruned == 1, "pruneRecents drops the missing one");
    Check(recorder.Take() == QStringList({"recents"}), "and signals recents");
    Check(model->rowCount() == 1 && NameAt(*model, 0) == "My Game", "the model followed");

    const auto forgot = service.forgetRecent(id);
    Check(forgot.has_value() && *forgot && model->rowCount() == 0, "forgetRecent removes the entry from the model");
    Check(recorder.Take() == QStringList({"recents"}), "and signals recents");
    const auto forgotAgain = service.forgetRecent(id);
    Check(
        forgotAgain.has_value() && !*forgotAgain && recorder.Take().isEmpty(),
        "forgetting what is not there is false and signals nothing"
    );
    Check(service.isOpen(), "forgetting a recent project does not close it");

    // -- shutdown closes the project and signals --------------------------------------------------------------
    service.shutdown();
    Check(recorder.Take() == QStringList({"closed"}), "shutdown signals closed");
    Check(!service.isOpen() && !service.isInitialized() && model->rowCount() == 0, "and leaves nothing behind");
}

void TestRecentsFile(const TempDir& temp)
{
    const QString file = QString::fromStdString(Utf8(temp.Path() / "recents.json"));
    const QString parent = QString::fromStdString(Utf8(temp.Path()));
    ProjectService::RecentsSetup setup;
    setup.mode = ProjectService::RecentsMode::File;
    setup.file = file;
    {
        ProjectService service;
        Check(service.initialize(setup).has_value(), "initialize with a file");
        project::CreateOptions options;
        options.name = "Remembered";
        options.platforms = project::ToMask(Platform::Linux);
        Check(service.create(parent, options).has_value(), "create");
        Check(QFile::exists(file), "the list was written to the file");
        // The destructor shuts the manager down: the service can be created again.
    }
    {
        ProjectService service;
        Check(service.initialize(setup).has_value(), "a new service initializes again");
        Check(
            service.recentProjects()->rowCount() == 1 && NameAt(*service.recentProjects(), 0) == "Remembered",
            "the list is loaded from the file"
        );
        Check(!service.isOpen(), "no project is open yet");
    }
}

} // namespace

class EditorProjectService : public testing::Test
{
protected:
    TempDir temp;
};

TEST_F(EditorProjectService, Model)
{
    TestModel();
}

TEST_F(EditorProjectService, BeforeInit)
{
    TestBeforeInit();
}

TEST_F(EditorProjectService, Initialize)
{
    TestInitialize(temp);
}

TEST_F(EditorProjectService, Lifecycle)
{
    TestLifecycle(temp);
}

TEST_F(EditorProjectService, RecentsFile)
{
    TestRecentsFile(temp);
}
