#ifndef COREVERSE_FFI_CPP_CV_FFI_PROJECT_HPP
#define COREVERSE_FFI_CPP_CV_FFI_PROJECT_HPP

#include <cstddef>
#include <cstdint>
#include <expected>
#include <functional>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

#include "cv-ffi/Platform.hpp"
#include "cv-ffi/Scene.hpp"
#include "cv-ffi/Vfs.hpp"

/// C++ wrapper over the `ffi_project_*` functions (engine/rust/crates/ffi/src/project.rs, backed by the
/// `project-system` crate): opening, creating and closing a project, its manifest, settings, per-platform build
/// configurations, the list of recent projects, starting the VFS for the open project, and the project events.
/// See docs/src/project-system.md and docs/src/ffi.md.
///
/// Conventions, the same as `cv_ffi::vfs` and `cv_ffi::platform`:
///  * A function that can fail returns `std::expected<T, Error>`. The error carries the *kind* of failure, the stable
///    `CV-PROJ-<CATEGORY>-<number>` code (for logs and support) and the message in words.
///  * Nothing here returns a raw pointer: every string and struct the Rust side hands out is copied and released
///    before the call returns.
///  * Text is UTF-8 (`std::string`, `std::string_view`). A string argument that contains a NUL is refused with
///    `ErrorKind::InvalidArgument` instead of being cut short at the NUL.
///
/// **One manager per process, no handle.** Call `Init()` once, then everything else; `Shutdown()` closes the open
/// project and drops the manager (`Init()` may then be called again). Before `Init()` every function fails with
/// `ErrorKind::NotInitialized`. The VFS is process-wide as well and can be started once (`StartVfs()`): to serve
/// another project the process has to restart (see the docs).
///
/// Thread safety: the Rust side serialises the calls with a lock, so any thread may call; the error slot is per
/// thread and is read inside each wrapper right after its call.
namespace cv_ffi::project {

/// The platforms of a project. Same type and numbering as `cv_ffi::platform::Platform` (and the
/// `FFI_PROJECT_PLATFORM_*` constants); "no platform" is `std::nullopt` in the optional fields below.
using cv_ffi::platform::Platform;

/// ECS or OOP; the same type `cv_ffi::scene::Scene::Create` takes.
using cv_ffi::scene::ObjectModel;

/// A set of platforms: bit *n* is the platform with number *n* (`Windows` = bit 0 ... `IOS` = bit 4).
using PlatformMask = std::uint32_t;

/// Every platform.
inline constexpr PlatformMask kAllPlatforms = 0b1'1111;

/// The mask with only `platform` set; 0 for `Platform::Unknown` or a number that is not a platform.
[[nodiscard]] constexpr PlatformMask ToMask(Platform platform) noexcept
{
    const auto number = static_cast<std::uint8_t>(platform);
    return number < 5U ? (PlatformMask{1} << number) : PlatformMask{0};
}

/// Whether `platform` is in `mask`.
[[nodiscard]] constexpr bool Contains(PlatformMask mask, Platform platform) noexcept
{
    return (mask & ToMask(platform)) != 0U;
}

/// How `Open()` treats the folder. Mirrors the `FFI_PROJECT_OPEN_*` bits; combine with `|`.
enum class OpenFlags : std::uint32_t {
    None = 0,
    /// A missing *tracked* folder (`Assets`, `Config`, `Mods`, `Packages`, `Source`) is an error, not a warning.
    StrictLayout = 1U << 0,
    /// Create every folder of the layout that is missing.
    CreateMissingRoots = 1U << 1,
    /// Do not refuse a project made for a newer engine or another major version.
    SkipEngineCheck = 1U << 2,
};

[[nodiscard]] constexpr OpenFlags operator|(OpenFlags lhs, OpenFlags rhs) noexcept
{
    return static_cast<OpenFlags>(static_cast<std::uint32_t>(lhs) | static_cast<std::uint32_t>(rhs));
}

[[nodiscard]] constexpr OpenFlags operator&(OpenFlags lhs, OpenFlags rhs) noexcept
{
    return static_cast<OpenFlags>(static_cast<std::uint32_t>(lhs) & static_cast<std::uint32_t>(rhs));
}

/// Which settings file: mirrors `FFI_PROJECT_SETTINGS_*`.
enum class SettingsKind : std::uint8_t {
    /// `Config/Project.json`: the settings of the project, the same for everyone.
    Project = 0,
    /// `Config/User.json`: one person's overrides, not in version control.
    User = 1,
    /// The user's values on top of the project's. Read-only: it cannot be saved.
    Effective = 2,
};

/// Mirrors `FFI_PROJECT_OPT_*` (the `optimization` field of a `Build.toml`).
enum class Optimization : std::uint8_t {
    Debug = 0,
    Release = 1,
    Dist = 2,
};

/// The kind of a failure: mirrors the `FFI_PROJECT_ERROR_*` constants. A number this library does not know is
/// `Unknown` (as is the Rust side's "no error", 255, which an `Error` never carries on purpose).
enum class ErrorKind : std::uint8_t {
    /// A null or non-UTF-8 argument, an unknown enum value, a NUL inside a string.
    InvalidArgument = 0,
    /// `Init()` was not called.
    NotInitialized = 1,
    /// `Init()` was called twice (`Shutdown()` first).
    AlreadyInitialized = 2,
    /// There is no open project.
    NoProjectOpen = 3,
    /// A value is not valid (a name, a target triple, a scene path, ...).
    InvalidField = 4,
    /// A file is malformed, or written by a newer format version.
    Format = 5,
    /// The folder is not a project (no or several `.coreproject` files).
    NotAProject = 6,
    /// The project is newer than this engine, or another major version.
    Engine = 7,
    /// The folder layout is wrong (strict layout, or a file where a folder belongs).
    Layout = 8,
    /// The place to create the project in is not empty or is in the way.
    AlreadyExists = 9,
    /// Starting the VFS failed or was refused (another project is already served).
    Vfs = 10,
    /// The file system failed.
    Io = 11,
    /// A bug: a panic was caught at the FFI boundary.
    Internal = 12,
    /// Anything else.
    Other = 13,
    Unknown = 255,
};

/// Why a call failed.
struct Error {
    ErrorKind kind = ErrorKind::Unknown;
    /// The stable `CV-PROJ-<CATEGORY>-<number>` code, e.g. `CV-PROJ-LOCATE-0001`; empty if the failure has none.
    std::string code;
    /// The reason in words.
    std::string message;

    /// `"<code>: <message>"`, or just the message when there is no code.
    [[nodiscard]] std::string ToString() const
    {
        return code.empty() ? message : code + ": " + message;
    }
};

template <typename T> using Result = std::expected<T, Error>;

/// What is known about the open project (`ffi_project_info`).
struct Info {
    /// The id: a UUID, lowercase and hyphenated. It survives renaming and moving the project.
    std::string id;
    std::string name;
    /// Empty if there is none.
    std::string description;
    std::optional<std::string> author;
    /// The engine version the project was made for, `major.minor.patch`.
    std::string engineVersion;
    /// RFC 3339; unset if unknown.
    std::optional<std::string> createdAt;
    /// The project folder, as it was opened (not made absolute).
    std::string rootDir;
    /// The `.coreproject` file.
    std::string manifestPath;
    /// The project was made for an older engine of the same major version (an upgrade is possible).
    bool engineOlder = false;
    /// The manifest was written at an older format version and was migrated while reading.
    bool manifestMigrated = false;
    std::uint32_t storedFormatVersion = 0;
    /// How many warnings `Warnings()` gives.
    std::size_t warningCount = 0;
    /// Chosen when the project was created.
    ObjectModel objectModel = ObjectModel::Ecs;
};

/// The values `Create()` needs and their defaults (those of `project_system::CreateOptions`).
struct CreateOptions {
    /// Also the folder name and the stem of the manifest file; must be a legal file name everywhere.
    std::string name;
    std::string description;
    std::optional<std::string> author;
    /// `major.minor.patch`; unset means the version of this engine.
    std::optional<std::string> engineVersion;
    /// The platforms that get a `Build/<Platform>/Build.toml`.
    PlatformMask platforms = kAllPlatforms;
    /// Allow a non-empty folder (nothing is deleted; the files the scaffold writes are replaced).
    bool overwrite = false;
    /// Cannot be changed later.
    ObjectModel objectModel = ObjectModel::Ecs;
};

/// The settings of a project (`SettingsKind::Project` / `User`) or the two put together (`Effective`).
struct Settings {
    /// A path inside `Assets/`, written with `/`; unset means no startup scene.
    std::optional<std::string> startupScene;
    std::optional<Platform> defaultPlatform;
    /// Names of packages in `Packages/`. Only the project settings have packages.
    std::vector<std::string> packages;
    /// Filled by `LoadSettings()`: the file exists (`false`: these are the defaults). Ignored when saving.
    bool exists = false;
};

/// A `Build/<Platform>/Build.toml`.
struct BuildConfig {
    Platform platform = Platform::Unknown;
    Optimization optimization = Optimization::Debug;
    std::string targetTriple;
    /// Relative to `Build/<Platform>/`, written with `/`.
    std::string outputDir;
    /// The name of the built product; unset means the project name.
    std::optional<std::string> outputName;
};

/// One entry of the list of recent projects.
struct RecentProject {
    std::string id;
    /// The name when the project was last opened.
    std::string name;
    /// The folder, as it was opened.
    std::string path;
    /// RFC 3339; unset if unknown.
    std::optional<std::string> lastOpened;
};

/// Mirrors `FFI_PROJECT_EVENT_*`. A number this library does not know is `Unknown`.
enum class EventKind : std::uint8_t {
    Created = 0,
    Opened = 1,
    Closed = 2,
    ManifestSaved = 3,
    SettingsSaved = 4,
    UserSettingsSaved = 5,
    BuildConfigSaved = 6,
    RecentsChanged = 7,
    Unknown = 255,
};

/// A project event. Events are published after the change, never for a failed operation.
struct Event {
    EventKind kind = EventKind::Unknown;
    /// The id of the project the event is about; empty for `RecentsChanged`.
    std::string projectId;
    /// Only for `BuildConfigSaved`: the platform of the file that was saved.
    std::optional<Platform> platform;
};

using EventHandler = std::function<void(const Event&)>;

// -- the manager ------------------------------------------------------------------------------------------

/// Creates the project manager of the process.
///
/// `recentsPath` is the file that keeps the list of recent projects (created when the list first changes). If it is
/// unset, `useDefaultRecents` decides: `true` is the standard place of the user
/// (`<config>/Coreverse/projects/recent-projects.json`, shared with the launcher; in memory only if that cannot be
/// found), `false` keeps the list in memory only.
///
/// Fails with `AlreadyInitialized` if the manager exists, and with `Format` or `Io` if the list file exists and cannot
/// be read (broken, or from a newer engine). In that case the caller may tell the user and call `Init()` again
/// with an unset `recentsPath` and `useDefaultRecents = false`.
[[nodiscard]] Result<void>
Init(std::optional<std::string_view> recentsPath = std::nullopt, bool useDefaultRecents = true);

/// Closes the open project (its `Closed` event is delivered) and drops the manager. Does nothing if there is none.
/// The VFS, if it was started, keeps running: it lives for the process.
void Shutdown();

// -- open, create, close ----------------------------------------------------------------------------------

/// Opens the project in `path` (the folder **or** its `.coreproject` file). The path is used as given: it is not made
/// absolute. A failed open leaves the project that is open now open.
[[nodiscard]] Result<void> Open(std::string_view path, OpenFlags flags = OpenFlags::None);

/// Creates a project in `<parent>/<options.name>` and opens it. Everything is checked before anything is written.
[[nodiscard]] Result<void> Create(std::string_view parent, const CreateOptions& options);

/// Closes the open project. `true` if one was open; `false` (not an error) if none was.
[[nodiscard]] Result<bool> Close();

/// Whether a project is open.
[[nodiscard]] Result<bool> IsOpen();

/// Why the list of recent projects could not be written the last time a project was opened or created, if it could not
/// (the project is open anyway). Unset when the last write worked.
[[nodiscard]] std::optional<std::string> RecentsErrorMessage();

// -- the open project -------------------------------------------------------------------------------------

[[nodiscard]] Result<Info> GetInfo();

/// The warnings of the last open or create, each `"<code>: <message>"` (for example
/// `"CV-PROJ-OPEN-0003: the Assets folder is missing: ..."`). Empty if there are none.
[[nodiscard]] Result<std::vector<std::string>> Warnings();

/// Writes a new description and/or author into the manifest and saves it. An unset argument leaves that value as it
/// is; an empty `author` removes the author. The name cannot be changed (it is the name of the folder).
[[nodiscard]] Result<void>
SaveManifest(std::optional<std::string_view> description, std::optional<std::string_view> author);

// -- settings ---------------------------------------------------------------------------------------------

/// Without the file the defaults come back with `exists = false`.
[[nodiscard]] Result<Settings> LoadSettings(SettingsKind kind);

/// Saves `Project` or `User` settings; the file is written whole (an unset scene means none, an unset platform means
/// none). `Effective` is refused. The user settings cannot hold packages.
[[nodiscard]] Result<void> SaveSettings(SettingsKind kind, const Settings& settings);

// -- build configurations ---------------------------------------------------------------------------------

/// The platforms that have a `Build.toml`.
[[nodiscard]] Result<PlatformMask> BuildPlatforms();

/// A platform without a file is an `Io` error.
[[nodiscard]] Result<BuildConfig> LoadBuildConfig(Platform platform);

/// Saves the `Build.toml` of `config.platform` (creating `Build/<Platform>/` if needed). The values are checked
/// (`InvalidField`): the target triple is 1 to 64 letters, digits, `_`, `-` or `.`; `outputDir` is relative, written
/// with `/` and has no `..`; `outputName`, if set, is a legal file name.
[[nodiscard]] Result<void> SaveBuildConfig(const BuildConfig& config);

// -- recent projects --------------------------------------------------------------------------------------

/// How many recent projects there are (0 before `Init()`).
[[nodiscard]] std::size_t RecentCount();

/// The recent project at `index` (0 is the newest).
[[nodiscard]] Result<RecentProject> GetRecent(std::size_t index);

/// All recent projects, newest first.
[[nodiscard]] Result<std::vector<RecentProject>> Recents();

/// Takes the project with this id out of the list (the project itself is not touched). `true` if it was in the list.
[[nodiscard]] Result<bool> ForgetRecent(std::string_view id);

[[nodiscard]] Result<void> ClearRecents();

/// Takes the projects whose folder is gone out of the list; returns how many.
[[nodiscard]] Result<std::size_t> PruneRecents();

// -- the virtual file system ------------------------------------------------------------------------------

/// Starts the VFS for the open project, through the project system, so the process remembers which project it serves.
/// Once per process: the same project in the same way again succeeds and does nothing; another project, or another
/// mode or archive, fails with `ErrorKind::Vfs` (`CV-PROJ-VFS-0003`). Use this *or* `cv_ffi::vfs::Init`, not both: the
/// latter does not tell the project system.
///
/// `archivePath` is only for `vfs::Mode::Release`. `createMissingRoots` creates the folders of the layout that are
/// missing before the VFS starts.
[[nodiscard]] Result<void>
StartVfs(vfs::Mode mode, std::optional<std::string_view> archivePath = std::nullopt, bool createMissingRoots = false);

// -- events -----------------------------------------------------------------------------------------------

/// Installs the handler that receives the project events (an empty function removes it). One handler for the process;
/// a second call replaces the first.
///
/// Events are delivered **after** the call that caused them has finished and released its lock, on the thread that made
/// the call, so the handler may call back into this namespace. It runs in the middle of a Rust call frame, so an
/// exception that leaves it is caught and dropped. Qt code that must touch widgets should forward the event to the UI
/// thread (a queued signal) instead of working in the handler.
void SetEventHandler(EventHandler handler);

} // namespace cv_ffi::project

#endif // COREVERSE_FFI_CPP_CV_FFI_PROJECT_HPP
