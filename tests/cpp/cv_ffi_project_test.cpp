// Editor milestone E1 proof: cv-ffi's project wrappers (cv_ffi::project::*) against the real Rust library --
// Init/Shutdown, create/open/close, the manifest, project and user settings, build configurations, the list of
// recent projects, starting the VFS, and the project events, including the failure paths: the stable CV-PROJ-* code
// and the kind of each error, an argument that holds a NUL, and a failure that must not poison the next call.
//
// It uses the real file system under the temporary directory (the project system is built for that) and keeps the
// list of recent projects in memory, so it never touches the user's own list. The VFS can be started once per
// process, so everything that starts it is in this one binary, in one place (TestVfs), and last.
//
// Runs on the desktop platforms only (Linux, macOS, Windows).

#include <algorithm>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <gtest/gtest.h>
#include <iterator>
#include <optional>
#include <source_location>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "cv-ffi/Project.hpp"
#include "cv-ffi/Vfs.hpp"
#include "cv-test/Check.hpp"

namespace {

namespace project = cv_ffi::project;
namespace fs = std::filesystem;
using project::ErrorKind;
using project::EventKind;
using project::Platform;

using cv_test::Check;

/// printf-style text for a failure message.
template <typename... Args> std::string CvTestFormat(const char* format, Args... args)
{
    const int size = std::snprintf(nullptr, 0, format, args...);
    std::string text(size > 0 ? static_cast<std::size_t>(size) + 1 : 1, '\0');
    std::snprintf(text.data(), text.size(), format, args...);
    text.pop_back();
    return text;
}

/// The error of a result that must have failed: kind and the prefix of the stable code.
template <typename T>
void CheckError(
    const project::Result<T>& result,
    ErrorKind kind,
    std::string_view codePrefix,
    std::string_view what,
    std::source_location where = std::source_location::current()
)
{
    SCOPED_TRACE(testing::Message() << where.file_name() << ':' << where.line());
    if (result.has_value()) {
        ADD_FAILURE() << CvTestFormat("FAIL: %.*s (it succeeded)\n", static_cast<int>(what.size()), what.data());
        return;
    }
    const project::Error& error = result.error();
    if (error.kind != kind) {
        ADD_FAILURE() << CvTestFormat(
            "FAIL: %.*s (kind %u, wanted %u: %s)\n",
            static_cast<int>(what.size()),
            what.data(),
            static_cast<unsigned>(error.kind),
            static_cast<unsigned>(kind),
            error.ToString().c_str()
        );
    }
    if (!codePrefix.empty() && !error.code.starts_with(codePrefix)) {
        ADD_FAILURE() << CvTestFormat(
            "FAIL: %.*s (code '%s', wanted prefix '%.*s')\n",
            static_cast<int>(what.size()),
            what.data(),
            error.code.c_str(),
            static_cast<int>(codePrefix.size()),
            codePrefix.data()
        );
    }
    Check(!error.message.empty(), "an error has a message");
}

/// A path as UTF-8 text (what the FFI takes), also on Windows where `string()` would use the ANSI code page.
std::string Utf8(const fs::path& path)
{
    const std::u8string text = path.u8string();
    return {reinterpret_cast<const char*>(text.data()), text.size()};
}

/// The other way round: UTF-8 text from the FFI as a path (on Windows `fs::path(std::string)` would use the ANSI code
/// page).
fs::path FromUtf8(std::string_view text)
{
    return {std::u8string(text.begin(), text.end())};
}

/// A fresh, empty folder under the temporary directory; removed by the destructor.
class TempDir
{
public:
    TempDir()
    {
        const auto stamp = std::chrono::steady_clock::now().time_since_epoch().count();
        m_path = fs::temp_directory_path() / ("cv-ffi-project-test-" + std::to_string(stamp));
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

    /// A new empty sub-folder.
    [[nodiscard]] fs::path Sub(std::string_view name) const
    {
        fs::path path = m_path / FromUtf8(name);
        fs::create_directories(path);
        return path;
    }

private:
    fs::path m_path;
};

/// Records the events, and calls back into the wrapper from the handler (the events promise that this is allowed).
struct Recorder {
    std::vector<project::Event> events;
    std::vector<bool> openSeenFromHandler;

    void Install()
    {
        project::SetEventHandler([this](const project::Event& event) {
            events.push_back(event);
            if (event.kind == EventKind::Opened) {
                const auto open = project::IsOpen();
                openSeenFromHandler.push_back(open.has_value() && *open);
            }
        });
    }

    [[nodiscard]] std::vector<EventKind> Kinds() const
    {
        std::vector<EventKind> kinds;
        std::ranges::transform(events, std::back_inserter(kinds), [](const project::Event& event) {
            return event.kind;
        });
        return kinds;
    }
};

bool HasWarning(const std::vector<std::string>& warnings, std::string_view codePrefix)
{
    return std::ranges::any_of(warnings, [&](const std::string& w) { return w.starts_with(codePrefix); });
}

// -- the tests ----------------------------------------------------------------------------------------------

void TestBeforeInit()
{
    CheckError(project::Open("anywhere"), ErrorKind::NotInitialized, "CV-PROJ-FFI-0002", "Open before Init fails");
    CheckError(project::IsOpen(), ErrorKind::NotInitialized, "CV-PROJ-FFI-0002", "IsOpen before Init fails");
    CheckError(project::GetInfo(), ErrorKind::NotInitialized, "CV-PROJ-FFI-0002", "GetInfo before Init fails");
    Check(project::RecentCount() == 0, "no recent projects before Init");
    project::Shutdown(); // harmless without a manager
}

void TestInitTwiceAndNoProject()
{
    // In-memory list of recent projects: this test must never read or write the user's own list.
    const auto init = project::Init(std::nullopt, false);
    Check(init.has_value(), "Init succeeds");
    CheckError(
        project::Init(std::nullopt, false), ErrorKind::AlreadyInitialized, "CV-PROJ-FFI-0003", "a second Init fails"
    );

    const auto open = project::IsOpen();
    Check(open.has_value() && !*open, "no project is open after Init");
    CheckError(project::GetInfo(), ErrorKind::NoProjectOpen, "CV-PROJ-STATE", "GetInfo without a project fails");
    CheckError(project::Warnings(), ErrorKind::NoProjectOpen, "CV-PROJ-STATE", "Warnings without a project fails");
    CheckError(
        project::LoadSettings(project::SettingsKind::Project), ErrorKind::NoProjectOpen, "", "settings need a project"
    );
    CheckError(project::BuildPlatforms(), ErrorKind::NoProjectOpen, "", "build platforms need a project");
    const auto close = project::Close();
    Check(close.has_value() && !*close, "Close without a project is `false`, not an error");
    Check(!project::RecentsErrorMessage().has_value(), "no recents error yet");
}

void TestArguments()
{
    const std::string withNul("a\0b", 3);
    CheckError(project::Open(withNul), ErrorKind::InvalidArgument, "", "a path with a NUL is refused");
    project::CreateOptions options;
    options.name = "x";
    options.description = withNul;
    CheckError(
        project::Create("parent", options), ErrorKind::InvalidArgument, "", "a description with a NUL is refused"
    );
    CheckError(project::ForgetRecent(withNul), ErrorKind::InvalidArgument, "", "an id with a NUL is refused");
    CheckError(
        project::SaveManifest(std::nullopt, std::string_view(withNul)),
        ErrorKind::InvalidArgument,
        "",
        "an author with a NUL"
    );
    // The refusal happens on the C++ side, so it carries no CV-PROJ code but must not poison the next call.
    const auto open = project::IsOpen();
    Check(open.has_value(), "a call after a refused argument works");
}

void TestCreateAndInfo(const TempDir& temp, Recorder& recorder)
{
    recorder.Install();

    project::CreateOptions options;
    options.name = "My Game";
    options.description = "A test project";
    options.author = "Ada";
    options.platforms = project::ToMask(Platform::Windows) | project::ToMask(Platform::Linux);
    options.objectModel = project::ObjectModel::Oop;
    const auto created = project::Create(Utf8(temp.Path()), options);
    Check(created.has_value(), "Create succeeds");
    if (!created) {
        std::fprintf(stderr, "  %s\n", created.error().ToString().c_str());
        return;
    }

    const std::vector<EventKind> expected{EventKind::Created, EventKind::Opened, EventKind::RecentsChanged};
    Check(recorder.Kinds() == expected, "Create publishes Created, Opened, RecentsChanged in that order");
    Check(
        recorder.openSeenFromHandler.size() == 1 && recorder.openSeenFromHandler[0],
        "a handler may call back (IsOpen inside Opened)"
    );

    const auto open = project::IsOpen();
    Check(open.has_value() && *open, "the created project is open");

    const auto info = project::GetInfo();
    Check(info.has_value(), "GetInfo succeeds");
    if (!info) {
        return;
    }
    Check(info->name == "My Game", "name");
    Check(info->description == "A test project", "description");
    Check(info->objectModel == project::ObjectModel::Oop, "the object model chosen at creation");
    Check(info->author == std::optional<std::string>("Ada"), "author");
    Check(!info->engineVersion.empty(), "engine version");
    Check(info->createdAt.has_value(), "a created project has a creation time");
    Check(info->manifestPath.ends_with("My Game.coreproject"), "the manifest is <name>.coreproject");
    Check(info->rootDir.contains("My Game"), "the root folder carries the name");
    Check(!info->engineOlder && !info->manifestMigrated, "a fresh project is neither older nor migrated");
    Check(info->warningCount == 0, "a fresh project has no warnings");
    Check(info->id.size() == 36, "the id is a hyphenated UUID");
    Check(
        recorder.events.size() >= 2 && recorder.events[0].projectId == info->id &&
            recorder.events[1].projectId == info->id,
        "the events carry the project id"
    );
    Check(recorder.events.size() >= 3 && recorder.events[2].projectId.empty(), "RecentsChanged has no project id");

    const auto warnings = project::Warnings();
    Check(warnings.has_value() && warnings->empty(), "Warnings is empty for a fresh project");
    Check(fs::exists(temp.Path() / "My Game" / "My Game.coreproject"), "the manifest is on disk");
    Check(fs::is_directory(temp.Path() / "My Game" / "Assets"), "the layout is on disk");

    // A name that is not a legal file name is refused before anything is written.
    project::CreateOptions bad;
    bad.name = "bad/name";
    CheckError(
        project::Create(Utf8(temp.Path()), bad),
        ErrorKind::InvalidField,
        "CV-PROJ-FIELD",
        "an illegal project name is refused"
    );
    // A folder that exists and is not empty is refused.
    CheckError(
        project::Create(Utf8(temp.Path()), options),
        ErrorKind::AlreadyExists,
        "CV-PROJ-CREATE",
        "an existing project folder is refused"
    );
    const auto still = project::GetInfo();
    Check(still.has_value() && still->id == info->id, "a failed create leaves the open project open");
}

void TestUnicodeProject(const TempDir& temp)
{
    project::CreateOptions options;
    options.name = "Oyun \xC3\x87\x61l\xC4\xB1\xC5\x9Fmas\xC4\xB1"; // "Oyun Çalışması"
    options.platforms = project::ToMask(Platform::Linux);
    const auto created = project::Create(Utf8(temp.Path()), options);
    Check(created.has_value(), "a project with non-ASCII characters in its name is created");
    const auto info = project::GetInfo();
    Check(info.has_value() && info->name == options.name, "the non-ASCII name comes back unchanged");
    if (info) {
        const auto reopened = project::Open(info->rootDir);
        Check(reopened.has_value(), "the non-ASCII project can be opened again");
    }
}

void TestManifest()
{
    const auto saved = project::SaveManifest("New description", "Grace");
    Check(saved.has_value(), "SaveManifest succeeds");
    auto info = project::GetInfo();
    Check(
        info.has_value() && info->description == "New description" &&
            info->author == std::optional<std::string>("Grace"),
        "the manifest values changed"
    );

    Check(project::SaveManifest(std::nullopt, "").has_value(), "an empty author removes it");
    info = project::GetInfo();
    Check(
        info.has_value() && !info->author.has_value() && info->description == "New description",
        "no author, and the description is untouched"
    );
}

void TestSettings(Recorder& recorder)
{
    const auto defaults = project::LoadSettings(project::SettingsKind::Project);
    Check(defaults.has_value(), "project settings load");

    project::Settings settings;
    settings.startupScene = "Scenes/Main.scene";
    settings.defaultPlatform = Platform::Linux;
    settings.packages = {"core-ui", "physics"};
    recorder.events.clear();
    Check(project::SaveSettings(project::SettingsKind::Project, settings).has_value(), "project settings save");
    Check(
        recorder.Kinds() == std::vector<EventKind>{EventKind::SettingsSaved},
        "saving project settings publishes SettingsSaved"
    );

    auto loaded = project::LoadSettings(project::SettingsKind::Project);
    Check(loaded.has_value() && loaded->exists, "the settings file exists now");
    Check(
        loaded && loaded->startupScene == settings.startupScene &&
            loaded->defaultPlatform == settings.defaultPlatform && loaded->packages == settings.packages,
        "project settings round trip"
    );

    project::Settings user;
    user.startupScene = "Scenes/Sandbox.scene";
    user.defaultPlatform = Platform::Windows;
    recorder.events.clear();
    Check(project::SaveSettings(project::SettingsKind::User, user).has_value(), "user settings save");
    Check(
        recorder.Kinds() == std::vector<EventKind>{EventKind::UserSettingsSaved},
        "saving user settings publishes UserSettingsSaved"
    );

    const auto effective = project::LoadSettings(project::SettingsKind::Effective);
    Check(
        effective.has_value() && effective->startupScene == user.startupScene &&
            effective->defaultPlatform == user.defaultPlatform,
        "the user's values win in the effective settings"
    );
    Check(effective && effective->packages == settings.packages, "the packages stay the project's");

    // Refusals.
    project::Settings badScene;
    badScene.startupScene = "../outside.scene";
    CheckError(
        project::SaveSettings(project::SettingsKind::Project, badScene),
        ErrorKind::InvalidField,
        "CV-PROJ-FIELD",
        "a scene path that leaves Assets is refused"
    );
    project::Settings userWithPackages;
    userWithPackages.packages = {"core-ui"};
    CheckError(
        project::SaveSettings(project::SettingsKind::User, userWithPackages),
        ErrorKind::InvalidArgument,
        "CV-PROJ-FFI",
        "user settings cannot have packages"
    );
    CheckError(
        project::SaveSettings(project::SettingsKind::Effective, settings),
        ErrorKind::InvalidArgument,
        "CV-PROJ-FFI",
        "effective settings cannot be saved"
    );
}

void TestBuildConfigs(Recorder& recorder)
{
    const auto mask = project::BuildPlatforms();
    Check(
        mask.has_value() && *mask == (project::ToMask(Platform::Windows) | project::ToMask(Platform::Linux)),
        "the project has the two platforms it was created with"
    );
    Check(
        mask && project::Contains(*mask, Platform::Linux) && !project::Contains(*mask, Platform::MacOS), "Contains()"
    );

    auto config = project::LoadBuildConfig(Platform::Linux);
    Check(config.has_value(), "the Linux build configuration loads");
    if (!config) {
        return;
    }
    Check(config->platform == Platform::Linux, "its platform");
    Check(config->optimization == project::Optimization::Debug, "a new configuration is debug");
    Check(!config->targetTriple.empty() && !config->outputDir.empty(), "it has a triple and an output folder");

    const auto missing = project::LoadBuildConfig(Platform::MacOS);
    Check(
        !missing.has_value() && !missing.error().message.empty(), "a platform without a Build.toml fails with a message"
    );

    config->optimization = project::Optimization::Release;
    config->outputName = "MyGame";
    recorder.events.clear();
    Check(project::SaveBuildConfig(*config).has_value(), "the build configuration saves");
    Check(
        recorder.events.size() == 1 && recorder.events[0].kind == EventKind::BuildConfigSaved &&
            recorder.events[0].platform == Platform::Linux,
        "BuildConfigSaved names the platform"
    );
    const auto reloaded = project::LoadBuildConfig(Platform::Linux);
    Check(
        reloaded.has_value() && reloaded->optimization == project::Optimization::Release &&
            reloaded->outputName == std::optional<std::string>("MyGame"),
        "the build configuration round trips"
    );

    project::BuildConfig bad = *config;
    bad.targetTriple = "bad triple!";
    CheckError(
        project::SaveBuildConfig(bad),
        ErrorKind::InvalidField,
        "CV-PROJ-FIELD",
        "a target triple with a space and a bang is refused"
    );
    bad = *config;
    bad.outputDir = "../escape";
    CheckError(
        project::SaveBuildConfig(bad),
        ErrorKind::InvalidField,
        "CV-PROJ-FIELD",
        "an output folder that leaves Build/<Platform> is refused"
    );
}

void TestOpenAndLayout(const TempDir& temp, Recorder& recorder)
{
    const auto info = project::GetInfo();
    if (!info) {
        Check(false, "GetInfo before TestOpenAndLayout");
        return;
    }
    const std::string root = info->rootDir;

    // Not a project: an empty folder.
    const fs::path empty = temp.Sub("empty-folder");
    CheckError(
        project::Open(Utf8(empty)),
        ErrorKind::NotAProject,
        "CV-PROJ-LOCATE-0001",
        "a folder without a manifest is not a project"
    );
    const auto stillOpen = project::GetInfo();
    Check(stillOpen.has_value() && stillOpen->id == info->id, "a failed open leaves the open project open");

    // Close and open again, from the folder and from the manifest file.
    recorder.events.clear();
    const auto closed = project::Close();
    Check(closed.has_value() && *closed, "Close closes");
    Check(recorder.Kinds() == std::vector<EventKind>{EventKind::Closed}, "Close publishes Closed");
    const auto isOpen = project::IsOpen();
    Check(isOpen.has_value() && !*isOpen, "nothing is open after Close");

    recorder.events.clear();
    Check(project::Open(root).has_value(), "Open by folder");
    const std::vector<EventKind> openKinds{EventKind::Opened, EventKind::RecentsChanged};
    Check(
        recorder.Kinds() == openKinds || recorder.Kinds() == std::vector<EventKind>{EventKind::Opened},
        "Open publishes Opened (and RecentsChanged when the list changed)"
    );
    Check(project::Open(info->manifestPath).has_value(), "Open by the .coreproject file");

    // A missing tracked folder: a warning, an error when strict, created on request.
    const fs::path assets = FromUtf8(root) / "Assets";
    std::error_code ignored;
    fs::remove_all(assets, ignored);
    CheckError(
        project::Open(root, project::OpenFlags::StrictLayout),
        ErrorKind::Layout,
        "CV-PROJ-LAYOUT",
        "a missing tracked folder is an error when strict"
    );
    Check(project::Open(root).has_value(), "a missing tracked folder does not stop a normal open");
    const auto warnings = project::Warnings();
    Check(
        warnings.has_value() && HasWarning(*warnings, "CV-PROJ-OPEN-0003"),
        "the missing folder is a warning with its code"
    );
    const auto withWarning = project::GetInfo();
    Check(
        withWarning.has_value() && withWarning->warningCount == (warnings ? warnings->size() : 0U) &&
            withWarning->warningCount >= 1,
        "warningCount matches Warnings()"
    );
    Check(
        project::Open(root, project::OpenFlags::CreateMissingRoots).has_value(), "Open can create the missing folders"
    );
    Check(fs::is_directory(assets), "the folder is back");
    const auto clean = project::Warnings();
    Check(clean.has_value() && clean->empty(), "no warnings once the folder is back");
    Check(
        project::Open(root, project::OpenFlags::StrictLayout | project::OpenFlags::SkipEngineCheck).has_value(),
        "flags combine"
    );
}

void TestRecents(const TempDir& temp)
{
    const auto info = project::GetInfo();
    if (!info) {
        Check(false, "GetInfo before TestRecents");
        return;
    }
    const auto entries = project::Recents();
    Check(entries.has_value() && !entries->empty(), "the opened projects are in the list");
    if (entries && !entries->empty()) {
        Check(project::RecentCount() == entries->size(), "RecentCount matches Recents()");
        const project::RecentProject& newest = entries->front();
        Check(
            newest.id == info->id && newest.path == info->rootDir,
            "the open project is the newest entry, once, by id and folder"
        );
        Check(
            std::ranges::count_if(*entries, [&](const project::RecentProject& e) { return e.id == info->id; }) == 1,
            "a project appears once"
        );
        Check(newest.lastOpened.has_value(), "the entry has a time");
    }
    CheckError(
        project::GetRecent(project::RecentCount()),
        ErrorKind::InvalidArgument,
        "CV-PROJ-FFI-0001",
        "an index past the end is refused"
    );

    // A second project that is then deleted from the disk: PruneRecents drops exactly that one.
    const fs::path other = temp.Sub("other");
    project::CreateOptions options;
    options.name = "Doomed";
    options.platforms = project::ToMask(Platform::Linux);
    Check(project::Create(Utf8(other), options).has_value(), "a second project is created");
    const std::size_t before = project::RecentCount();
    const auto doomed = project::GetInfo();
    Check(project::Open(info->rootDir).has_value(), "go back to the first project");
    std::error_code ignored;
    fs::remove_all(other / "Doomed", ignored);
    const auto pruned = project::PruneRecents();
    Check(pruned.has_value() && *pruned == 1, "PruneRecents drops the project whose folder is gone");
    Check(project::RecentCount() == before - 1, "and the count shrinks by one");

    if (doomed) {
        const auto forgotten = project::ForgetRecent(doomed->id);
        Check(
            forgotten.has_value() && !*forgotten, "a project that is not in the list is not forgotten (false, no error)"
        );
    }
    const auto forget = project::ForgetRecent(info->id);
    Check(forget.has_value() && *forget, "ForgetRecent removes an entry");
    const auto again = project::ForgetRecent(info->id);
    Check(again.has_value() && !*again, "and a second time says false");
    const auto stillOpen = project::IsOpen();
    Check(stillOpen.has_value() && *stillOpen, "forgetting a recent project does not close it");

    Check(project::ClearRecents().has_value(), "ClearRecents succeeds");
    Check(project::RecentCount() == 0, "the list is empty");
    Check(!project::RecentsErrorMessage().has_value(), "the in-memory list never fails to write");
}

void TestEventHandler(const TempDir& temp)
{
    // An empty handler removes it.
    int calls = 0;
    project::SetEventHandler([&calls](const project::Event&) { ++calls; });
    project::SetEventHandler({});
    const auto info = project::GetInfo();
    if (info) {
        Check(project::Open(info->rootDir).has_value(), "Open with no handler installed");
    }
    Check(calls == 0, "a removed handler is not called");

    // An exception leaving a handler must not take the process down or fail the call.
    // tests a non-std exception
    // NOLINTNEXTLINE(bugprone-std-exception-baseclass)
    project::SetEventHandler([](const project::Event&) { throw 42; });
    if (info) {
        Check(project::Open(info->rootDir).has_value(), "Open still succeeds when the handler throws");
    }
    project::SetEventHandler({});
    static_cast<void>(temp);
}

void TestVfs(const TempDir& temp)
{
    const auto info = project::GetInfo();
    if (!info) {
        Check(false, "GetInfo before TestVfs");
        return;
    }
    // Release without an archive fails and records nothing, so the start below can still succeed.
    CheckError(
        project::StartVfs(cv_ffi::vfs::Mode::Release),
        ErrorKind::Vfs,
        "CV-PROJ-VFS",
        "release mode without an archive fails"
    );

    Check(project::StartVfs(cv_ffi::vfs::Mode::Development).has_value(), "the VFS starts for the open project");
    Check(
        project::StartVfs(cv_ffi::vfs::Mode::Development).has_value(), "the same start again succeeds and does nothing"
    );

    // The VFS now serves the project's folder: a file written there is readable through Root::Assets.
    {
        std::ofstream out(FromUtf8(info->rootDir) / "Assets" / "hello.txt", std::ios::binary);
        out << "hello from the project";
    }
    const auto text = cv_ffi::vfs::ReadToString(cv_ffi::vfs::Root::Assets, "hello.txt");
    Check(text.has_value() && *text == "hello from the project", "the VFS reads the project's Assets folder");

    // Another project cannot be served: the process remembers which one it serves.
    project::CreateOptions options;
    options.name = "Second";
    options.platforms = project::ToMask(Platform::Linux);
    const fs::path parent = temp.Sub("second-parent");
    Check(project::Create(Utf8(parent), options).has_value(), "a second project is created");
    CheckError(
        project::StartVfs(cv_ffi::vfs::Mode::Development),
        ErrorKind::Vfs,
        "CV-PROJ-VFS-0003",
        "the VFS refuses to serve a second project"
    );
}

void TestShutdown()
{
    project::Shutdown();
    CheckError(project::IsOpen(), ErrorKind::NotInitialized, "CV-PROJ-FFI-0002", "after Shutdown the manager is gone");
    project::Shutdown(); // twice is harmless
    Check(project::Init(std::nullopt, false).has_value(), "Init works again after Shutdown");
    const auto open = project::IsOpen();
    Check(open.has_value() && !*open, "and nothing is open");
    project::Shutdown();
}

} // namespace

/// No manager before and after every test, also when the whole binary runs in one process.
class CvFfiProject : public testing::Test
{
protected:
    void TearDown() override
    {
        project::SetEventHandler({});
        project::Shutdown();
    }

    TempDir temp;
    Recorder recorder;
};

/// With an initialized manager that keeps the list of recent projects in memory.
class CvFfiProjectInitialized : public CvFfiProject
{
protected:
    void SetUp() override
    {
        ASSERT_TRUE(project::Init(std::nullopt, false).has_value());
    }
};

/// With "My Game" created, open, and its events recorded: what the tests of an open project work on.
class CvFfiOpenProject : public CvFfiProjectInitialized
{
protected:
    void SetUp() override
    {
        CvFfiProjectInitialized::SetUp();
        TestCreateAndInfo(temp, recorder);
    }
};

TEST_F(CvFfiProject, BeforeInit)
{
    TestBeforeInit();
}

TEST_F(CvFfiProject, InitTwiceAndNoProject)
{
    TestInitTwiceAndNoProject();
}

TEST_F(CvFfiProjectInitialized, Arguments)
{
    TestArguments();
}

TEST_F(CvFfiProjectInitialized, CreateAndInfo)
{
    TestCreateAndInfo(temp, recorder);
}

TEST_F(CvFfiProjectInitialized, UnicodeProject)
{
    TestUnicodeProject(temp);
}

TEST_F(CvFfiOpenProject, Manifest)
{
    TestManifest();
}

TEST_F(CvFfiOpenProject, Settings)
{
    TestSettings(recorder);
}

TEST_F(CvFfiOpenProject, BuildConfigs)
{
    TestBuildConfigs(recorder);
}

TEST_F(CvFfiOpenProject, OpenAndLayout)
{
    TestOpenAndLayout(temp, recorder);
}

TEST_F(CvFfiOpenProject, Recents)
{
    TestRecents(temp);
}

TEST_F(CvFfiOpenProject, EventHandler)
{
    TestEventHandler(temp);
}

TEST_F(CvFfiOpenProject, Vfs)
{
    static bool done = false;
    if (done) {
        GTEST_SKIP() << "the VFS serves one project for the life of the process";
    }
    done = true;
    TestVfs(temp);
}

TEST_F(CvFfiProjectInitialized, Shutdown)
{
    TestShutdown();
}
