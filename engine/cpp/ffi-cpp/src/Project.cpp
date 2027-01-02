#include "cv-ffi/Project.hpp"

#include <initializer_list>
#include <memory>
#include <mutex>
#include <utility>

#include "ffi.h"

// The generated ffi.h only has the project functions when the `ffi` crate has its `project` module (the `ffi_project_*`
// surface over `project-system`). Say so once, instead of one error per missing name.
#ifndef FFI_PROJECT_ERROR_NONE
    #error                                                                                                             \
        "ffi.h has no ffi_project_* declarations: the ffi crate needs `pub mod project;` and the project-system dependency (see engine/rust/crates/ffi/src/project.rs)"
#endif

namespace cv_ffi::project {

namespace {

// The enums are passed to Rust as their raw byte, so every number must match the header.
static_assert(static_cast<std::uint8_t>(ErrorKind::InvalidArgument) == FFI_PROJECT_ERROR_INVALID_ARGUMENT);
static_assert(static_cast<std::uint8_t>(ErrorKind::NotInitialized) == FFI_PROJECT_ERROR_NOT_INITIALIZED);
static_assert(static_cast<std::uint8_t>(ErrorKind::AlreadyInitialized) == FFI_PROJECT_ERROR_ALREADY_INITIALIZED);
static_assert(static_cast<std::uint8_t>(ErrorKind::NoProjectOpen) == FFI_PROJECT_ERROR_NO_PROJECT_OPEN);
static_assert(static_cast<std::uint8_t>(ErrorKind::InvalidField) == FFI_PROJECT_ERROR_INVALID_FIELD);
static_assert(static_cast<std::uint8_t>(ErrorKind::Format) == FFI_PROJECT_ERROR_FORMAT);
static_assert(static_cast<std::uint8_t>(ErrorKind::NotAProject) == FFI_PROJECT_ERROR_NOT_A_PROJECT);
static_assert(static_cast<std::uint8_t>(ErrorKind::Engine) == FFI_PROJECT_ERROR_ENGINE);
static_assert(static_cast<std::uint8_t>(ErrorKind::Layout) == FFI_PROJECT_ERROR_LAYOUT);
static_assert(static_cast<std::uint8_t>(ErrorKind::AlreadyExists) == FFI_PROJECT_ERROR_ALREADY_EXISTS);
static_assert(static_cast<std::uint8_t>(ErrorKind::Vfs) == FFI_PROJECT_ERROR_VFS);
static_assert(static_cast<std::uint8_t>(ErrorKind::Io) == FFI_PROJECT_ERROR_IO);
static_assert(static_cast<std::uint8_t>(ErrorKind::Internal) == FFI_PROJECT_ERROR_INTERNAL);
static_assert(static_cast<std::uint8_t>(ErrorKind::Other) == FFI_PROJECT_ERROR_OTHER);
// "No error" is 255 on the Rust side and `ErrorKind::Unknown` is 255 here, which is what LastError() relies on.
static_assert(static_cast<std::uint8_t>(ErrorKind::Unknown) == FFI_PROJECT_ERROR_NONE);

static_assert(static_cast<std::uint8_t>(Platform::Windows) == FFI_PROJECT_PLATFORM_WINDOWS);
static_assert(static_cast<std::uint8_t>(Platform::Linux) == FFI_PROJECT_PLATFORM_LINUX);
static_assert(static_cast<std::uint8_t>(Platform::MacOS) == FFI_PROJECT_PLATFORM_MACOS);
static_assert(static_cast<std::uint8_t>(Platform::Android) == FFI_PROJECT_PLATFORM_ANDROID);
static_assert(static_cast<std::uint8_t>(Platform::IOS) == FFI_PROJECT_PLATFORM_IOS);

static_assert(static_cast<std::uint8_t>(Optimization::Debug) == FFI_PROJECT_OPT_DEBUG);
static_assert(static_cast<std::uint8_t>(Optimization::Release) == FFI_PROJECT_OPT_RELEASE);
static_assert(static_cast<std::uint8_t>(Optimization::Dist) == FFI_PROJECT_OPT_DIST);

static_assert(static_cast<std::uint8_t>(SettingsKind::Project) == FFI_PROJECT_SETTINGS_PROJECT);
static_assert(static_cast<std::uint8_t>(SettingsKind::User) == FFI_PROJECT_SETTINGS_USER);
static_assert(static_cast<std::uint8_t>(SettingsKind::Effective) == FFI_PROJECT_SETTINGS_EFFECTIVE);

static_assert(static_cast<std::uint8_t>(EventKind::Created) == FFI_PROJECT_EVENT_CREATED);
static_assert(static_cast<std::uint8_t>(EventKind::Opened) == FFI_PROJECT_EVENT_OPENED);
static_assert(static_cast<std::uint8_t>(EventKind::Closed) == FFI_PROJECT_EVENT_CLOSED);
static_assert(static_cast<std::uint8_t>(EventKind::ManifestSaved) == FFI_PROJECT_EVENT_MANIFEST_SAVED);
static_assert(static_cast<std::uint8_t>(EventKind::SettingsSaved) == FFI_PROJECT_EVENT_SETTINGS_SAVED);
static_assert(static_cast<std::uint8_t>(EventKind::UserSettingsSaved) == FFI_PROJECT_EVENT_USER_SETTINGS_SAVED);
static_assert(static_cast<std::uint8_t>(EventKind::BuildConfigSaved) == FFI_PROJECT_EVENT_BUILD_CONFIG_SAVED);
static_assert(static_cast<std::uint8_t>(EventKind::RecentsChanged) == FFI_PROJECT_EVENT_RECENTS_CHANGED);

static_assert(static_cast<std::uint32_t>(OpenFlags::StrictLayout) == FFI_PROJECT_OPEN_STRICT_LAYOUT);
static_assert(static_cast<std::uint32_t>(OpenFlags::CreateMissingRoots) == FFI_PROJECT_OPEN_CREATE_MISSING_ROOTS);
static_assert(static_cast<std::uint32_t>(OpenFlags::SkipEngineCheck) == FFI_PROJECT_OPEN_SKIP_ENGINE_CHECK);

// -- errors -----------------------------------------------------------------------------------------------

/// Copies a Rust-allocated string and frees it. Null becomes an empty string.
std::string TakeString(char* rustString)
{
    if (rustString == nullptr) {
        return {};
    }
    std::string result(rustString);
    ffi_free_string(rustString);
    return result;
}

/// Copies a possibly-null C string into an optional (the string is not freed: the caller owns it, as part of a struct
/// that has its own free function).
std::optional<std::string> OptionalString(const char* text)
{
    if (text == nullptr) {
        return std::nullopt;
    }
    return std::string(text);
}

ErrorKind ToErrorKind(std::uint8_t value) noexcept
{
    return value <= FFI_PROJECT_ERROR_OTHER ? static_cast<ErrorKind>(value) : ErrorKind::Unknown;
}

/// Reads the thread-local last-error slot (kind, message and the stable code) and frees what Rust allocated. Must be
/// called right after the failing `ffi_project_*` call, on the same thread, before another call overwrites the slot.
Error LastError()
{
    Error error;
    error.kind = ToErrorKind(ffi_project_last_error_code());
    error.message = TakeString(ffi_project_last_error_message());
    if (error.message.empty()) {
        error.message = "project: no error recorded (ffi_project_last_error_message returned null)";
    }
    error.code = TakeString(ffi_project_last_error_diagnostic());
    return error;
}

/// A failure that happened on this side of the boundary (before or after the call), not in Rust.
std::unexpected<Error> Failure(ErrorKind kind, std::string message)
{
    return std::unexpected(Error{.kind = kind, .code = std::string{}, .message = std::move(message)});
}

/// A call that returned `false` means "failed" if the error slot says so and "no" otherwise (the question the
/// function answers had the answer no): `ffi_project_close`, `_is_open` and `_recent_forget` work that way.
bool SlotHoldsError() noexcept
{
    return ffi_project_last_error_code() != FFI_PROJECT_ERROR_NONE;
}

/// A named argument, for the NUL check below.
using NamedText = std::pair<std::string_view, std::string_view>;

/// A C string cannot hold a NUL: refuse the argument rather than hand Rust a text cut short. Returns the error for the
/// first text that has one (an unset optional text is passed as an empty view).
std::optional<Error> FindNul(std::initializer_list<NamedText> texts)
{
    for (const auto& [argument, value] : texts) {
        if (value.contains('\0')) {
            return Error{
                .kind = ErrorKind::InvalidArgument,
                .code = std::string{},
                .message = std::string(argument) + " contains a NUL character, which a C string cannot hold",
            };
        }
    }
    return std::nullopt;
}

/// The text of an optional string, or an empty view.
std::string_view ViewOf(const std::optional<std::string>& text) noexcept
{
    return text ? std::string_view(*text) : std::string_view{};
}

// -- conversions ------------------------------------------------------------------------------------------

/// `std::nullopt` for "none" (255) and for a number that is not a platform.
std::optional<Platform> ToPlatform(std::uint8_t value) noexcept
{
    if (value > FFI_PROJECT_PLATFORM_IOS) {
        return std::nullopt;
    }
    return static_cast<Platform>(value);
}

std::uint8_t FromPlatform(const std::optional<Platform>& platform) noexcept
{
    return platform ? static_cast<std::uint8_t>(*platform) : static_cast<std::uint8_t>(FFI_PROJECT_PLATFORM_NONE);
}

EventKind ToEventKind(std::uint8_t value) noexcept
{
    return value <= FFI_PROJECT_EVENT_RECENTS_CHANGED ? static_cast<EventKind>(value) : EventKind::Unknown;
}

// -- guards that release what Rust allocated ----------------------------------------------------------------

class InfoGuard
{
public:
    InfoGuard() = default;
    InfoGuard(const InfoGuard&) = delete;
    InfoGuard& operator=(const InfoGuard&) = delete;
    InfoGuard(InfoGuard&&) = delete;
    InfoGuard& operator=(InfoGuard&&) = delete;
    ~InfoGuard()
    {
        ffi_project_info_free(&raw);
    }

    ::ProjectInfo raw{};
};

class SettingsGuard
{
public:
    SettingsGuard() = default;
    SettingsGuard(const SettingsGuard&) = delete;
    SettingsGuard& operator=(const SettingsGuard&) = delete;
    SettingsGuard(SettingsGuard&&) = delete;
    SettingsGuard& operator=(SettingsGuard&&) = delete;
    ~SettingsGuard()
    {
        ffi_project_settings_free(&raw);
    }

    ::SettingsInfo raw{};
};

class BuildConfigGuard
{
public:
    BuildConfigGuard() = default;
    BuildConfigGuard(const BuildConfigGuard&) = delete;
    BuildConfigGuard& operator=(const BuildConfigGuard&) = delete;
    BuildConfigGuard(BuildConfigGuard&&) = delete;
    BuildConfigGuard& operator=(BuildConfigGuard&&) = delete;
    ~BuildConfigGuard()
    {
        ffi_project_build_config_free(&raw);
    }

    ::BuildConfigInfo raw{};
};

class RecentGuard
{
public:
    RecentGuard() = default;
    RecentGuard(const RecentGuard&) = delete;
    RecentGuard& operator=(const RecentGuard&) = delete;
    RecentGuard(RecentGuard&&) = delete;
    RecentGuard& operator=(RecentGuard&&) = delete;
    ~RecentGuard()
    {
        ffi_project_recent_info_free(&raw);
    }

    ::RecentProjectInfo raw{};
};

// -- events -----------------------------------------------------------------------------------------------

// process-wide state, intentionally mutable
// NOLINTNEXTLINE(cppcoreguidelines-avoid-non-const-global-variables)
std::mutex g_handlerMutex;
// process-wide state, intentionally mutable
// NOLINTNEXTLINE(cppcoreguidelines-avoid-non-const-global-variables)
std::shared_ptr<const EventHandler> g_handler; // guarded by g_handlerMutex

extern "C" {

/// The one callback registered with Rust. It looks the C++ handler up on every event (so replacing or removing the
/// handler needs no new registration) and calls it *outside* the lock, so the handler may call SetEventHandler().
/// An exception must not unwind through the Rust frames below, so it is dropped here.
void CvProjectOnEvent(std::uint8_t kind, const char* projectId, std::uint8_t platform, void* /*userData*/)
{
    std::shared_ptr<const EventHandler> handler;
    {
        const std::scoped_lock lock(g_handlerMutex);
        handler = g_handler;
    }
    if (!handler || !*handler) {
        return;
    }
    try {
        Event event;
        event.kind = ToEventKind(kind);
        if (projectId != nullptr) {
            event.projectId = projectId;
        }
        event.platform = ToPlatform(platform);
        (*handler)(event);
    } catch (...) { // NOLINT(bugprone-empty-catch): see above, there is nowhere to report it
    }
}

} // extern "C"

} // namespace

// -- the manager ------------------------------------------------------------------------------------------

Result<void> Init(std::optional<std::string_view> recentsPath, bool useDefaultRecents)
{
    if (auto nul = FindNul({{"recentsPath", recentsPath.value_or(std::string_view{})}})) {
        return std::unexpected(std::move(*nul));
    }
    const std::string path(recentsPath.value_or(std::string_view{}));
    // SAFETY: `path` is NUL-terminated and outlives the call; null means "no explicit file".
    if (!ffi_project_init(recentsPath ? path.c_str() : nullptr, useDefaultRecents)) {
        return std::unexpected(LastError());
    }
    return {};
}

void Shutdown()
{
    ffi_project_shutdown();
}

// -- open, create, close ----------------------------------------------------------------------------------

Result<void> Open(std::string_view path, OpenFlags flags)
{
    if (auto nul = FindNul({{"path", path}})) {
        return std::unexpected(std::move(*nul));
    }
    const std::string pathStr(path);
    // SAFETY: `pathStr` is NUL-terminated and outlives the call.
    if (!ffi_project_open(pathStr.c_str(), static_cast<std::uint32_t>(flags))) {
        return std::unexpected(LastError());
    }
    return {};
}

Result<void> Create(std::string_view parent, const CreateOptions& options)
{
    if (auto nul = FindNul({
            {"parent", parent},
            {"name", options.name},
            {"description", options.description},
            {"author", ViewOf(options.author)},
            {"engineVersion", ViewOf(options.engineVersion)},
        })) {
        return std::unexpected(std::move(*nul));
    }
    const std::string parentStr(parent);
    // SAFETY: every string is NUL-terminated and outlives the call; the optional ones are null when unset.
    if (!ffi_project_create(
            parentStr.c_str(),
            options.name.c_str(),
            options.description.c_str(),
            options.author ? options.author->c_str() : nullptr,
            options.engineVersion ? options.engineVersion->c_str() : nullptr,
            options.platforms,
            options.overwrite,
            static_cast<std::uint8_t>(options.objectModel)
        )) {
        return std::unexpected(LastError());
    }
    return {};
}

Result<bool> Close()
{
    if (ffi_project_close()) {
        return true;
    }
    if (SlotHoldsError()) {
        return std::unexpected(LastError());
    }
    return false;
}

Result<bool> IsOpen()
{
    if (ffi_project_is_open()) {
        return true;
    }
    if (SlotHoldsError()) {
        return std::unexpected(LastError());
    }
    return false;
}

std::optional<std::string> RecentsErrorMessage()
{
    char* message = ffi_project_recents_error_message();
    if (message == nullptr) {
        return std::nullopt;
    }
    return TakeString(message);
}

// -- the open project -------------------------------------------------------------------------------------

Result<Info> GetInfo()
{
    InfoGuard guard;
    if (!ffi_project_info(&guard.raw)) {
        return std::unexpected(LastError());
    }
    const ::ProjectInfo& raw = guard.raw;
    Info info;
    info.id = raw.id != nullptr ? raw.id : "";
    info.name = raw.name != nullptr ? raw.name : "";
    info.description = raw.description != nullptr ? raw.description : "";
    info.author = OptionalString(raw.author);
    info.engineVersion = raw.engine_version != nullptr ? raw.engine_version : "";
    info.createdAt = OptionalString(raw.created_at);
    info.rootDir = raw.root_dir != nullptr ? raw.root_dir : "";
    info.manifestPath = raw.manifest_path != nullptr ? raw.manifest_path : "";
    info.engineOlder = raw.engine_older;
    info.manifestMigrated = raw.manifest_migrated;
    info.storedFormatVersion = raw.stored_format_version;
    info.warningCount = static_cast<std::size_t>(raw.warning_count);
    info.objectModel = static_cast<ObjectModel>(raw.object_model);
    return info;
}

Result<std::vector<std::string>> Warnings()
{
    std::uintptr_t count = 0;
    char** list = ffi_project_warnings(&count);
    if (list == nullptr) {
        // Null is also the answer "there are none": the error slot tells the two apart.
        if (SlotHoldsError()) {
            return std::unexpected(LastError());
        }
        return std::vector<std::string>{};
    }
    std::vector<std::string> warnings;
    warnings.reserve(static_cast<std::size_t>(count));
    for (std::uintptr_t index = 0; index < count; ++index) {
        const char* entry = list[index];
        warnings.emplace_back(entry != nullptr ? entry : "");
    }
    ffi_project_free_strings(list, count);
    return warnings;
}

Result<void> SaveManifest(std::optional<std::string_view> description, std::optional<std::string_view> author)
{
    if (auto nul = FindNul({
            {"description", description.value_or(std::string_view{})},
            {"author", author.value_or(std::string_view{})},
        })) {
        return std::unexpected(std::move(*nul));
    }
    const std::string descriptionStr(description.value_or(std::string_view{}));
    const std::string authorStr(author.value_or(std::string_view{}));
    // SAFETY: the strings are NUL-terminated and outlive the call; null leaves a value as it is.
    if (!ffi_project_save_manifest(
            description ? descriptionStr.c_str() : nullptr, author ? authorStr.c_str() : nullptr
        )) {
        return std::unexpected(LastError());
    }
    return {};
}

// -- settings ---------------------------------------------------------------------------------------------

Result<Settings> LoadSettings(SettingsKind kind)
{
    SettingsGuard guard;
    if (!ffi_project_settings_load(static_cast<std::uint8_t>(kind), &guard.raw)) {
        return std::unexpected(LastError());
    }
    const ::SettingsInfo& raw = guard.raw;
    Settings settings;
    settings.startupScene = OptionalString(raw.startup_scene);
    settings.defaultPlatform = ToPlatform(raw.default_platform);
    if (raw.packages != nullptr) {
        settings.packages.reserve(static_cast<std::size_t>(raw.package_count));
        for (std::uintptr_t index = 0; index < raw.package_count; ++index) {
            const char* entry = raw.packages[index];
            settings.packages.emplace_back(entry != nullptr ? entry : "");
        }
    }
    settings.exists = raw.exists;
    return settings;
}

Result<void> SaveSettings(SettingsKind kind, const Settings& settings)
{
    if (auto nul = FindNul({{"startupScene", ViewOf(settings.startupScene)}})) {
        return std::unexpected(std::move(*nul));
    }
    std::vector<const char*> packages;
    packages.reserve(settings.packages.size());
    for (const std::string& package : settings.packages) {
        if (auto nul = FindNul({{"packages[i]", package}})) {
            return std::unexpected(std::move(*nul));
        }
        packages.push_back(package.c_str());
    }
    // SAFETY: the strings are NUL-terminated and outlive the call; `packages` holds exactly `size()` valid pointers
    // (and is passed as null when empty, which the function accepts for a count of 0).
    if (!ffi_project_settings_save(
            static_cast<std::uint8_t>(kind),
            settings.startupScene ? settings.startupScene->c_str() : nullptr,
            FromPlatform(settings.defaultPlatform),
            packages.empty() ? nullptr : packages.data(),
            static_cast<std::uintptr_t>(packages.size())
        )) {
        return std::unexpected(LastError());
    }
    return {};
}

// -- build configurations ---------------------------------------------------------------------------------

Result<PlatformMask> BuildPlatforms()
{
    std::uint32_t mask = 0;
    if (!ffi_project_build_platforms(&mask)) {
        return std::unexpected(LastError());
    }
    return mask;
}

Result<BuildConfig> LoadBuildConfig(Platform platform)
{
    BuildConfigGuard guard;
    if (!ffi_project_build_config_load(static_cast<std::uint8_t>(platform), &guard.raw)) {
        return std::unexpected(LastError());
    }
    const ::BuildConfigInfo& raw = guard.raw;
    const std::optional<Platform> loadedPlatform = ToPlatform(raw.platform);
    if (!loadedPlatform) {
        return Failure(ErrorKind::Internal, "the build configuration names a platform this library does not know");
    }
    if (raw.optimization > FFI_PROJECT_OPT_DIST) {
        return Failure(
            ErrorKind::Internal, "the build configuration has an optimization level this library does not know"
        );
    }
    BuildConfig config;
    config.platform = *loadedPlatform;
    config.optimization = static_cast<Optimization>(raw.optimization);
    config.targetTriple = raw.target_triple != nullptr ? raw.target_triple : "";
    config.outputDir = raw.output_dir != nullptr ? raw.output_dir : "";
    config.outputName = OptionalString(raw.output_name);
    return config;
}

Result<void> SaveBuildConfig(const BuildConfig& config)
{
    if (auto nul = FindNul({
            {"targetTriple", config.targetTriple},
            {"outputDir", config.outputDir},
            {"outputName", ViewOf(config.outputName)},
        })) {
        return std::unexpected(std::move(*nul));
    }
    // SAFETY: the strings are NUL-terminated and outlive the call; `output_name` is null when unset.
    if (!ffi_project_build_config_save(
            static_cast<std::uint8_t>(config.platform),
            static_cast<std::uint8_t>(config.optimization),
            config.targetTriple.c_str(),
            config.outputDir.c_str(),
            config.outputName ? config.outputName->c_str() : nullptr
        )) {
        return std::unexpected(LastError());
    }
    return {};
}

// -- recent projects --------------------------------------------------------------------------------------

std::size_t RecentCount()
{
    return static_cast<std::size_t>(ffi_project_recent_count());
}

Result<RecentProject> GetRecent(std::size_t index)
{
    RecentGuard guard;
    if (!ffi_project_recent_get(static_cast<std::uintptr_t>(index), &guard.raw)) {
        return std::unexpected(LastError());
    }
    const ::RecentProjectInfo& raw = guard.raw;
    RecentProject entry;
    entry.id = raw.id != nullptr ? raw.id : "";
    entry.name = raw.name != nullptr ? raw.name : "";
    entry.path = raw.path != nullptr ? raw.path : "";
    entry.lastOpened = OptionalString(raw.last_opened);
    return entry;
}

Result<std::vector<RecentProject>> Recents()
{
    const std::size_t count = RecentCount();
    std::vector<RecentProject> entries;
    entries.reserve(count);
    for (std::size_t index = 0; index < count; ++index) {
        auto entry = GetRecent(index);
        if (!entry) {
            return std::unexpected(std::move(entry.error()));
        }
        entries.push_back(std::move(*entry));
    }
    return entries;
}

Result<bool> ForgetRecent(std::string_view id)
{
    if (auto nul = FindNul({{"id", id}})) {
        return std::unexpected(std::move(*nul));
    }
    const std::string idStr(id);
    // SAFETY: `idStr` is NUL-terminated and outlives the call.
    if (ffi_project_recent_forget(idStr.c_str())) {
        return true;
    }
    if (SlotHoldsError()) {
        return std::unexpected(LastError());
    }
    return false;
}

Result<void> ClearRecents()
{
    if (!ffi_project_recent_clear()) {
        return std::unexpected(LastError());
    }
    return {};
}

Result<std::size_t> PruneRecents()
{
    std::uintptr_t removed = 0;
    if (!ffi_project_recent_prune(&removed)) {
        return std::unexpected(LastError());
    }
    return static_cast<std::size_t>(removed);
}

// -- the virtual file system ------------------------------------------------------------------------------

Result<void> StartVfs(vfs::Mode mode, std::optional<std::string_view> archivePath, bool createMissingRoots)
{
    if (auto nul = FindNul({{"archivePath", archivePath.value_or(std::string_view{})}})) {
        return std::unexpected(std::move(*nul));
    }
    const std::string archive(archivePath.value_or(std::string_view{}));
    // SAFETY: `archive` is NUL-terminated and outlives the call; null means "no archive".
    if (!ffi_project_start_vfs(
            static_cast<std::uint8_t>(mode), archivePath ? archive.c_str() : nullptr, createMissingRoots
        )) {
        return std::unexpected(LastError());
    }
    return {};
}

// -- events -----------------------------------------------------------------------------------------------

void SetEventHandler(EventHandler handler)
{
    {
        const std::scoped_lock lock(g_handlerMutex);
        g_handler = handler ? std::make_shared<const EventHandler>(std::move(handler)) : nullptr;
    }
    // The same trampoline every time; an empty handler just makes it do nothing. (Rust keeps the callback across
    // Shutdown()/Init(), so there is nothing to re-register after those.)
    ffi_project_set_event_callback(&CvProjectOnEvent, nullptr);
}

} // namespace cv_ffi::project
