//! Project FFI surface: opening, creating and closing a Coreverse project, its manifest, settings, build
//! configurations, the list of recent projects, starting the VFS for it, and the project events, all backed by the
//! `project-system` crate.
//!
//! ## One manager per process
//! Like the VFS, the project belongs to the process: a single [`project_system::ProjectManager`] lives behind these
//! functions. [`ffi_project_init`] creates it (on the real file system, with the list of recent projects stored in a
//! file you choose, or in the standard place for the user, or nowhere); [`ffi_project_shutdown`] closes the project and
//! drops it. Every other function fails with [`FFI_PROJECT_ERROR_NOT_INITIALIZED`] before `ffi_project_init`. There is
//! no handle to pass around.
//!
//! ## Error reporting: thread-local last error
//! Same convention as the `vfs` and `platform` modules. A failing call returns `false` (or null / `SIZE_MAX`-like
//! values where documented); [`ffi_project_last_error_code`] says which *kind* of failure (the `FFI_PROJECT_ERROR_*`
//! constants), [`ffi_project_last_error_message`] says why in words, and [`ffi_project_last_error_diagnostic`] gives the
//! stable `CV-PROJ-<CATEGORY>-<number>` code (for logs and for support) of the error, if it has one. They read a
//! `thread_local!` slot that every `ffi_project_*` call first clears and then fills only on its own failure, so check
//! them right after the call that failed. The code is [`FFI_PROJECT_ERROR_NONE`] (`255`) when the most recent call
//! succeeded. Malformed arguments (a null or non-UTF-8 pointer, an unknown enum byte, a flag this side does not know)
//! are [`FFI_PROJECT_ERROR_INVALID_ARGUMENT`].
//!
//! ## Strings, structs and ownership
//! Text crosses as null-terminated UTF-8. Everything this module *returns* is owned by the caller and has its own free
//! function: [`ffi_project_info_free`], [`ffi_project_recent_info_free`], [`ffi_project_settings_free`],
//! [`ffi_project_build_config_free`], [`ffi_project_free_strings`], and [`crate::ffi_free_string`] for a single string.
//! Every struct is filled by the call, must be released with its free function, and is safe to free twice (the free
//! functions null the pointers). A string field that is *optional* is null when the value is not set.
//!
//! ## Enums as `u8`, flags as `u32`
//! Platforms, optimisation levels, settings kinds and event kinds are `u8` constants (`FFI_PROJECT_*`); a platform
//! that is not set is `FFI_PROJECT_PLATFORM_NONE` (`255`). Sets of platforms are bit masks (bit *n* is the platform
//! with number *n*; [`FFI_PROJECT_PLATFORMS_ALL`] is every platform). Options of `ffi_project_open` are bits of a `u32`.
//!
//! ## Events
//! [`ffi_project_set_event_callback`] registers one callback. Events are collected while a call runs and delivered
//! **after the call has finished and released its lock**, on the thread that made the call, so the callback may call
//! back into `ffi_project_*` functions. The project id it receives is valid only during the callback. See
//! `project_system::events` for what is published when.
//!
//! ## Thread safety
//! The functions may be called from any thread; they are serialised by a lock. Last-error slots are per thread.

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_void};
use std::os::raw::c_char;
use std::sync::{Arc, Mutex, MutexGuard};

use camino::Utf8Path;
use event::{EventBus, Subscription};
use fs::{FileSystem, OsFileSystem};
use project_system::{
    BuildConfig, BuildConfigSaved, CreateOptions, ManifestSaved, OpenOptions, OptimizationLevel,
    Platform, ProjectClosed, ProjectCreated, ProjectError, ProjectId, ProjectManager,
    ProjectOpened, ProjectSettings, RecentProjectsChanged, SettingsSaved, StartVfsOptions,
    UserSettings, UserSettingsSaved, VfsMode,
};

// -- constants ----------------------------------------------------------------------------------------------

/// [`ffi_project_last_error_code`]: the most recent call succeeded (or none has been made yet).
pub const FFI_PROJECT_ERROR_NONE: u8 = 255;
/// [`ffi_project_last_error_code`]: a null or non-UTF-8 pointer, an unknown enum byte or flag, or an out pointer that
/// was null.
pub const FFI_PROJECT_ERROR_INVALID_ARGUMENT: u8 = 0;
/// [`ffi_project_last_error_code`]: `ffi_project_init` has not been called.
pub const FFI_PROJECT_ERROR_NOT_INITIALIZED: u8 = 1;
/// [`ffi_project_last_error_code`]: `ffi_project_init` was already called.
pub const FFI_PROJECT_ERROR_ALREADY_INITIALIZED: u8 = 2;
/// [`ffi_project_last_error_code`]: the call needs an open project and none is open.
pub const FFI_PROJECT_ERROR_NO_PROJECT_OPEN: u8 = 3;
/// [`ffi_project_last_error_code`]: a value is not valid (a bad name, scene path, target triple, ...).
pub const FFI_PROJECT_ERROR_INVALID_FIELD: u8 = 4;
/// [`ffi_project_last_error_code`]: a file is damaged, too big, not text, or from a newer engine than this one reads.
pub const FFI_PROJECT_ERROR_FORMAT: u8 = 5;
/// [`ffi_project_last_error_code`]: the path is not a project (no manifest, several manifests, not a manifest file).
pub const FFI_PROJECT_ERROR_NOT_A_PROJECT: u8 = 6;
/// [`ffi_project_last_error_code`]: the project was made for a newer engine, or another major version.
pub const FFI_PROJECT_ERROR_ENGINE: u8 = 7;
/// [`ffi_project_last_error_code`]: a folder of the project layout is missing (strict) or is a file.
pub const FFI_PROJECT_ERROR_LAYOUT: u8 = 8;
/// [`ffi_project_last_error_code`]: the folder of a new project exists and is not empty, or is a file.
pub const FFI_PROJECT_ERROR_ALREADY_EXISTS: u8 = 9;
/// [`ffi_project_last_error_code`]: the virtual file system refused, or already runs for another project.
pub const FFI_PROJECT_ERROR_VFS: u8 = 10;
/// [`ffi_project_last_error_code`]: the file system failed (not found, permission, ...), or the user's folders cannot
/// be found.
pub const FFI_PROJECT_ERROR_IO: u8 = 11;
/// [`ffi_project_last_error_code`]: a panic was caught at the boundary; a bug.
pub const FFI_PROJECT_ERROR_INTERNAL: u8 = 12;
/// [`ffi_project_last_error_code`]: any other error of the project system.
pub const FFI_PROJECT_ERROR_OTHER: u8 = 13;

/// Platform number: Windows (the order of `project_system::Platform::ALL`).
pub const FFI_PROJECT_PLATFORM_WINDOWS: u8 = 0;
/// Platform number: Linux.
pub const FFI_PROJECT_PLATFORM_LINUX: u8 = 1;
/// Platform number: macOS.
pub const FFI_PROJECT_PLATFORM_MACOS: u8 = 2;
/// Platform number: Android.
pub const FFI_PROJECT_PLATFORM_ANDROID: u8 = 3;
/// Platform number: iOS.
pub const FFI_PROJECT_PLATFORM_IOS: u8 = 4;
/// A platform that is not set.
pub const FFI_PROJECT_PLATFORM_NONE: u8 = 255;
/// A mask of every platform.
pub const FFI_PROJECT_PLATFORMS_ALL: u32 = 0b1_1111;

/// Optimisation level: debug.
pub const FFI_PROJECT_OPT_DEBUG: u8 = 0;
/// Optimisation level: release.
pub const FFI_PROJECT_OPT_RELEASE: u8 = 1;
/// Optimisation level: dist.
pub const FFI_PROJECT_OPT_DIST: u8 = 2;

/// [`ffi_project_open`] flag: a missing folder that the project keeps in version control is an error.
pub const FFI_PROJECT_OPEN_STRICT_LAYOUT: u32 = 1;
/// [`ffi_project_open`] flag: create the folders of the layout that are missing.
pub const FFI_PROJECT_OPEN_CREATE_MISSING_ROOTS: u32 = 1 << 1;
/// [`ffi_project_open`] flag: do not refuse a project made for a newer engine or another major version.
pub const FFI_PROJECT_OPEN_SKIP_ENGINE_CHECK: u32 = 1 << 2;
/// Every flag this side knows.
const OPEN_FLAGS_KNOWN: u32 = 0b111;

/// Settings kind: the settings of the project (`Config/Project.json`).
pub const FFI_PROJECT_SETTINGS_PROJECT: u8 = 0;
/// Settings kind: the settings of the user on this project (`Config/User.json`).
pub const FFI_PROJECT_SETTINGS_USER: u8 = 1;
/// Settings kind (loading only): the settings that apply, the user's on top of the project's.
pub const FFI_PROJECT_SETTINGS_EFFECTIVE: u8 = 2;

/// Event kind: a project was created.
pub const FFI_PROJECT_EVENT_CREATED: u8 = 0;
/// Event kind: a project became the current one.
pub const FFI_PROJECT_EVENT_OPENED: u8 = 1;
/// Event kind: a project stopped being the current one.
pub const FFI_PROJECT_EVENT_CLOSED: u8 = 2;
/// Event kind: the manifest was saved.
pub const FFI_PROJECT_EVENT_MANIFEST_SAVED: u8 = 3;
/// Event kind: `Config/Project.json` was saved.
pub const FFI_PROJECT_EVENT_SETTINGS_SAVED: u8 = 4;
/// Event kind: `Config/User.json` was saved.
pub const FFI_PROJECT_EVENT_USER_SETTINGS_SAVED: u8 = 5;
/// Event kind: a `Build.toml` was saved; the platform number is passed too.
pub const FFI_PROJECT_EVENT_BUILD_CONFIG_SAVED: u8 = 6;
/// Event kind: the list of recent projects changed; the project id is null.
pub const FFI_PROJECT_EVENT_RECENTS_CHANGED: u8 = 7;

// -- the last error -----------------------------------------------------------------------------------------

#[derive(Debug)]
struct Failure {
    code: u8,
    message: String,
    /// The `CV-PROJ-...` code, if the failure is an error of the project system or of this boundary.
    diagnostic: Option<String>,
}

impl Failure {
    fn argument(message: impl Into<String>) -> Self {
        Self {
            code: FFI_PROJECT_ERROR_INVALID_ARGUMENT,
            message: message.into(),
            diagnostic: Some("CV-PROJ-FFI-0001".into()),
        }
    }

    fn not_initialized() -> Self {
        Self {
            code: FFI_PROJECT_ERROR_NOT_INITIALIZED,
            message: "ffi_project_init was not called".into(),
            diagnostic: Some("CV-PROJ-FFI-0002".into()),
        }
    }

    fn already_initialized() -> Self {
        Self {
            code: FFI_PROJECT_ERROR_ALREADY_INITIALIZED,
            message: "ffi_project_init was already called (use ffi_project_shutdown first)".into(),
            diagnostic: Some("CV-PROJ-FFI-0003".into()),
        }
    }

    fn internal(message: String) -> Self {
        Self {
            code: FFI_PROJECT_ERROR_INTERNAL,
            message: format!("internal error: panic caught at the FFI boundary: {message}"),
            diagnostic: Some("CV-PROJ-FFI-0004".into()),
        }
    }
}

/// The kind of failure of a project system error, from the category of its stable code.
fn error_kind(error: &ProjectError) -> u8 {
    match error.code().category {
        "FIELD" => FFI_PROJECT_ERROR_INVALID_FIELD,
        "FORMAT" => FFI_PROJECT_ERROR_FORMAT,
        "LOCATE" => FFI_PROJECT_ERROR_NOT_A_PROJECT,
        "ENGINE" => FFI_PROJECT_ERROR_ENGINE,
        "LAYOUT" => FFI_PROJECT_ERROR_LAYOUT,
        "CREATE" => FFI_PROJECT_ERROR_ALREADY_EXISTS,
        "VFS" => FFI_PROJECT_ERROR_VFS,
        "STATE" => FFI_PROJECT_ERROR_NO_PROJECT_OPEN,
        "SYSTEM" => FFI_PROJECT_ERROR_IO,
        _ => FFI_PROJECT_ERROR_OTHER,
    }
}

impl From<ProjectError> for Failure {
    fn from(error: ProjectError) -> Self {
        Self {
            code: error_kind(&error),
            message: error.to_string(),
            diagnostic: Some(error.code().to_string()),
        }
    }
}

thread_local! {
    static LAST_ERROR: RefCell<Option<Failure>> = const { RefCell::new(None) };
}

fn set_last_error(failure: Failure) {
    LAST_ERROR.with(|slot| *slot.borrow_mut() = Some(failure));
}

fn clear_last_error() {
    LAST_ERROR.with(|slot| *slot.borrow_mut() = None);
}

/// A C string from text; a NUL inside the text (which a C string cannot hold) becomes U+FFFD instead of losing the
/// whole text.
fn c_string(text: &str) -> *mut c_char {
    CString::new(text.replace('\0', "\u{FFFD}")).map_or(std::ptr::null_mut(), CString::into_raw)
}

fn optional_c_string(text: Option<&str>) -> *mut c_char {
    text.map_or(std::ptr::null_mut(), c_string)
}

/// Frees a string this module made and nulls the pointer.
unsafe fn free_c_string(slot: &mut *mut c_char) {
    if !slot.is_null() {
        // SAFETY: every non-null pointer in the structs of this module comes from `CString::into_raw` in
        // `c_string`, and the slot is nulled right after, so it is freed once.
        drop(unsafe { CString::from_raw(*slot) });
        *slot = std::ptr::null_mut();
    }
}

/// An array of strings as the caller will free it: a boxed slice of `CString` pointers.
fn c_string_array(items: &[String]) -> (*mut *mut c_char, usize) {
    if items.is_empty() {
        return (std::ptr::null_mut(), 0);
    }
    let strings: Vec<*mut c_char> = items.iter().map(|item| c_string(item)).collect();
    let len = strings.len();
    (
        Box::into_raw(strings.into_boxed_slice()).cast::<*mut c_char>(),
        len,
    )
}

#[unsafe(no_mangle)]
/// The kind of the most recent failure of an `ffi_project_*` call on this thread: one of the `FFI_PROJECT_ERROR_*`
/// constants, [`FFI_PROJECT_ERROR_NONE`] if the most recent call succeeded.
pub extern "C" fn ffi_project_last_error_code() -> u8 {
    LAST_ERROR.with(|slot| {
        slot.borrow()
            .as_ref()
            .map_or(FFI_PROJECT_ERROR_NONE, |f| f.code)
    })
}

#[unsafe(no_mangle)]
/// The message of the most recent failure on this thread, or null if there is none. Free it with
/// [`crate::ffi_free_string`].
pub extern "C" fn ffi_project_last_error_message() -> *mut c_char {
    LAST_ERROR.with(|slot| {
        slot.borrow()
            .as_ref()
            .map_or(std::ptr::null_mut(), |f| c_string(&f.message))
    })
}

#[unsafe(no_mangle)]
/// The stable `CV-PROJ-<CATEGORY>-<number>` code of the most recent failure on this thread (for example
/// `CV-PROJ-LOCATE-0001`), or null if there is none. Free it with [`crate::ffi_free_string`].
pub extern "C" fn ffi_project_last_error_diagnostic() -> *mut c_char {
    LAST_ERROR.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|f| f.diagnostic.as_deref())
            .map_or(std::ptr::null_mut(), c_string)
    })
}

// -- the state ----------------------------------------------------------------------------------------------

struct State {
    manager: ProjectManager,
    /// Keeps the handlers on the bus alive.
    _subscriptions: Vec<Subscription>,
    /// Why the list of recent projects could not be written the last time, if it could not.
    recents_error: Option<String>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn lock_state() -> MutexGuard<'static, Option<State>> {
    STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct Pending {
    kind: u8,
    project: Option<String>,
    platform: u8,
}

static QUEUE: Mutex<Vec<Pending>> = Mutex::new(Vec::new());

fn push_event(kind: u8, project: Option<String>, platform: u8) {
    QUEUE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(Pending {
            kind,
            project,
            platform,
        });
}

/// The callback of [`ffi_project_set_event_callback`].
type EventCallback =
    extern "C" fn(kind: u8, project_id: *const c_char, platform: u8, user_data: *mut c_void);

#[derive(Clone, Copy)]
struct Callback {
    function: EventCallback,
    /// A pointer is not `Send`; it is only ever handed back to the callback, so it travels as a number.
    user_data: usize,
}

static CALLBACK: Mutex<Option<Callback>> = Mutex::new(None);

/// Delivers what the call that just finished published. Called with no lock held.
fn dispatch_events() {
    let pending = std::mem::take(
        &mut *QUEUE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    if pending.is_empty() {
        return;
    }
    let callback = *CALLBACK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(callback) = callback else { return };
    for event in pending {
        let id = event.project.as_deref().map(c_string);
        let pointer = id.unwrap_or(std::ptr::null_mut());
        (callback.function)(
            event.kind,
            pointer,
            event.platform,
            callback.user_data as *mut c_void,
        );
        if !pointer.is_null() {
            // SAFETY: `pointer` was made by `c_string` just above and is not used after the callback returns.
            drop(unsafe { CString::from_raw(pointer) });
        }
    }
}

/// Runs the body of an `ffi_project_*` function: clears the last error, records a failure, delivers the events of the
/// call after the body (and its locks) are done, and turns a panic into an internal error.
fn run<T>(body: impl FnOnce() -> Result<T, Failure>) -> Option<T> {
    clear_last_error();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(body));
    let result = match outcome {
        Ok(Ok(value)) => Some(value),
        Ok(Err(failure)) => {
            set_last_error(failure);
            None
        }
        Err(payload) => {
            set_last_error(Failure::internal(crate::platform_run::panic_message(
                payload.as_ref(),
            )));
            None
        }
    };
    // A panic inside a delivery must not cross the boundary either.
    let _ = std::panic::catch_unwind(dispatch_events);
    result
}

/// Runs `body` on the manager of the process.
fn with_state<T>(body: impl FnOnce(&mut State) -> Result<T, Failure>) -> Result<T, Failure> {
    let mut guard = lock_state();
    let state = guard.as_mut().ok_or_else(Failure::not_initialized)?;
    body(state)
}

// -- arguments ----------------------------------------------------------------------------------------------

unsafe fn required_str<'a>(ptr: *const c_char, name: &str) -> Result<&'a str, Failure> {
    if ptr.is_null() {
        return Err(Failure::argument(format!("{name} was null")));
    }
    // SAFETY: the caller guarantees a null-terminated string that lives for the call.
    unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .map_err(|_| Failure::argument(format!("{name} was not valid UTF-8")))
}

unsafe fn optional_str<'a>(ptr: *const c_char, name: &str) -> Result<Option<&'a str>, Failure> {
    if ptr.is_null() {
        Ok(None)
    } else {
        // SAFETY: forwarded from the caller's contract.
        unsafe { required_str(ptr, name) }.map(Some)
    }
}

fn required_out<'a, T>(ptr: *mut T, name: &str) -> Result<&'a mut T, Failure> {
    // SAFETY: the caller guarantees that a non-null pointer is valid and writable for the call.
    unsafe { ptr.as_mut() }.ok_or_else(|| Failure::argument(format!("{name} was null")))
}

use crate::scene::{model_from_number, model_number};

fn platform_from(number: u8) -> Result<Platform, Failure> {
    Platform::ALL
        .get(usize::from(number))
        .copied()
        .ok_or_else(|| {
            Failure::argument(format!("platform number {number} is not a platform (0-4)"))
        })
}

fn optional_platform(number: u8) -> Result<Option<Platform>, Failure> {
    if number == FFI_PROJECT_PLATFORM_NONE {
        Ok(None)
    } else {
        platform_from(number).map(Some)
    }
}

fn platform_number(platform: Platform) -> u8 {
    Platform::ALL
        .iter()
        .position(|p| *p == platform)
        .and_then(|index| u8::try_from(index).ok())
        .unwrap_or(FFI_PROJECT_PLATFORM_NONE)
}

fn platforms_from_mask(mask: u32) -> Result<Vec<Platform>, Failure> {
    if mask & !FFI_PROJECT_PLATFORMS_ALL != 0 {
        return Err(Failure::argument(format!(
            "platform mask {mask:#x} has bits that are not platforms"
        )));
    }
    Ok(Platform::ALL
        .iter()
        .enumerate()
        .filter(|(index, _)| mask & (1 << index) != 0)
        .map(|(_, platform)| *platform)
        .collect())
}

fn open_options(flags: u32) -> Result<OpenOptions, Failure> {
    if flags & !OPEN_FLAGS_KNOWN != 0 {
        return Err(Failure::argument(format!(
            "open flags {flags:#x} has bits this side does not know"
        )));
    }
    Ok(OpenOptions::default()
        .with_strict_layout(flags & FFI_PROJECT_OPEN_STRICT_LAYOUT != 0)
        .with_create_missing_roots(flags & FFI_PROJECT_OPEN_CREATE_MISSING_ROOTS != 0)
        .with_check_engine_version(flags & FFI_PROJECT_OPEN_SKIP_ENGINE_CHECK == 0))
}

fn optimization_number(level: OptimizationLevel) -> u8 {
    match level {
        OptimizationLevel::Debug => FFI_PROJECT_OPT_DEBUG,
        OptimizationLevel::Release => FFI_PROJECT_OPT_RELEASE,
        OptimizationLevel::Dist => FFI_PROJECT_OPT_DIST,
    }
}

fn optimization_from(number: u8) -> Result<OptimizationLevel, Failure> {
    match number {
        FFI_PROJECT_OPT_DEBUG => Ok(OptimizationLevel::Debug),
        FFI_PROJECT_OPT_RELEASE => Ok(OptimizationLevel::Release),
        FFI_PROJECT_OPT_DIST => Ok(OptimizationLevel::Dist),
        other => Err(Failure::argument(format!(
            "optimization byte {other} is not 0 (debug), 1 (release) or 2 (dist)"
        ))),
    }
}

// -- init and shutdown --------------------------------------------------------------------------------------

/// Creates the project manager of the process.
///
/// * `recents_path`: the file that keeps the list of recent projects (created when the list first changes). If null,
///   `use_default_recents` decides: `true` is the standard place for the current user (`<config>/Coreverse/projects/
///   recent-projects.json`; if that cannot be found the list is kept in memory only), `false` keeps the list in memory
///   only.
///
/// Returns `false` if the manager already exists ([`FFI_PROJECT_ERROR_ALREADY_INITIALIZED`]) or if the list file exists
/// and cannot be read (broken, or from a newer engine: [`FFI_PROJECT_ERROR_FORMAT`] or [`FFI_PROJECT_ERROR_IO`]); in
/// the second case the caller may tell the user and call again with a null path and `use_default_recents = false`.
///
/// # Safety
/// `recents_path` must be null or a valid null-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_init(
    recents_path: *const c_char,
    use_default_recents: bool,
) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let explicit = unsafe { optional_str(recents_path, "recents_path") }?;
        let mut guard = lock_state();
        if guard.is_some() {
            return Err(Failure::already_initialized());
        }
        let bus = EventBus::new();
        let mut subscriptions = Vec::new();
        subscribe_all(&bus, &mut subscriptions);
        let fs: Arc<dyn FileSystem> = Arc::new(OsFileSystem);
        let mut manager = ProjectManager::new(fs).with_event_bus(bus);
        let path = match explicit {
            Some(path) => Some(path.to_owned()),
            None if use_default_recents => project_system::default_recent_projects_path()
                .ok()
                .map(|p| p.into_string()),
            None => None,
        };
        if let Some(path) = path {
            manager = manager.with_recents_file(path)?;
        }
        *guard = Some(State {
            manager,
            _subscriptions: subscriptions,
            recents_error: None,
        });
        Ok(())
    })
    .is_some()
}

/// Closes the current project (its `ProjectClosed` event is delivered) and drops the manager; `ffi_project_init` may
/// be called again. Does nothing if the manager does not exist. The virtual file system, if it was started, keeps
/// running: it lives for the process.
#[unsafe(no_mangle)]
pub extern "C" fn ffi_project_shutdown() {
    let _ = run(|| {
        let mut guard = lock_state();
        if let Some(state) = guard.as_mut() {
            state.manager.close();
        }
        *guard = None;
        Ok(())
    });
}

macro_rules! forward {
    ($bus:expr, $subscriptions:expr, $ty:ty, |$e:ident| ($kind:expr, $id:expr, $platform:expr)) => {
        $subscriptions.push($bus.subscribe::<$ty, _>(move |$e| push_event($kind, $id, $platform)));
    };
}

fn subscribe_all(bus: &EventBus, subscriptions: &mut Vec<Subscription>) {
    let none = FFI_PROJECT_PLATFORM_NONE;
    forward!(bus, subscriptions, ProjectCreated, |e| (
        FFI_PROJECT_EVENT_CREATED,
        Some(e.project.to_string()),
        none
    ));
    forward!(bus, subscriptions, ProjectOpened, |e| (
        FFI_PROJECT_EVENT_OPENED,
        Some(e.project.to_string()),
        none
    ));
    forward!(bus, subscriptions, ProjectClosed, |e| (
        FFI_PROJECT_EVENT_CLOSED,
        Some(e.project.to_string()),
        none
    ));
    forward!(bus, subscriptions, ManifestSaved, |e| (
        FFI_PROJECT_EVENT_MANIFEST_SAVED,
        Some(e.project.to_string()),
        none
    ));
    forward!(bus, subscriptions, SettingsSaved, |e| (
        FFI_PROJECT_EVENT_SETTINGS_SAVED,
        Some(e.project.to_string()),
        none
    ));
    forward!(bus, subscriptions, UserSettingsSaved, |e| (
        FFI_PROJECT_EVENT_USER_SETTINGS_SAVED,
        Some(e.project.to_string()),
        none
    ));
    forward!(bus, subscriptions, BuildConfigSaved, |e| (
        FFI_PROJECT_EVENT_BUILD_CONFIG_SAVED,
        Some(e.project.to_string()),
        platform_number(e.platform)
    ));
    forward!(bus, subscriptions, RecentProjectsChanged, |_e| (
        FFI_PROJECT_EVENT_RECENTS_CHANGED,
        None,
        none
    ));
}

/// Registers the function that receives the project events, or removes it (`callback` null). Only one callback exists;
/// a new one replaces the old. It may be set before `ffi_project_init`. The callback is called as
/// `callback(kind, project_id, platform, user_data)`: `kind` is an `FFI_PROJECT_EVENT_*`, `project_id` is the id of the
/// project as text (null for `FFI_PROJECT_EVENT_RECENTS_CHANGED`, valid only during the call), `platform` is the
/// platform number for `FFI_PROJECT_EVENT_BUILD_CONFIG_SAVED` and `FFI_PROJECT_PLATFORM_NONE` otherwise, and
/// `user_data` is what was given here. The callback runs on the thread that made the call that caused the event,
/// after the call released its lock; it may call `ffi_project_*` functions.
#[unsafe(no_mangle)]
// The function type is written out here (not through the `EventCallback` alias) because cbindgen only turns an
// `Option<extern "C" fn ...>` into a nullable C function pointer when it sees the type itself.
pub extern "C" fn ffi_project_set_event_callback(
    callback: Option<
        extern "C" fn(kind: u8, project_id: *const c_char, platform: u8, user_data: *mut c_void),
    >,
    user_data: *mut c_void,
) {
    let _ = run(|| {
        *CALLBACK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            callback.map(|function| Callback {
                function,
                user_data: user_data as usize,
            });
        Ok(())
    });
}

// -- open, create, close ------------------------------------------------------------------------------------

fn finish_open(state: &mut State, recents_error: Option<ProjectError>) {
    state.recents_error = recents_error.map(|e| e.to_string());
}

/// Opens the project at `path` (its folder, or its `.coreproject` file) and makes it the current one; the project
/// that was open is closed only after the new one was read, so on a failure it stays open. `flags` is a combination of
/// the `FFI_PROJECT_OPEN_*` bits, or 0.
///
/// If the project opened but the list of recent projects could not be written, the call still succeeds; see
/// [`ffi_project_recents_error_message`].
///
/// # Safety
/// `path` must be a valid null-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_open(path: *const c_char, flags: u32) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let path = unsafe { required_str(path, "path") }?;
        let options = open_options(flags)?;
        with_state(|state| {
            let opened = state.manager.open(Utf8Path::new(path), &options)?;
            let recents_error = opened.recents_error;
            finish_open(state, recents_error);
            Ok(())
        })
    })
    .is_some()
}

/// Creates a project in `<parent>/<name>` and makes it the current one.
///
/// `description`, `author` and `engine_version` may be null (no description, no author, this engine). `engine_version`
/// is `major.minor.patch`. `platforms` is a mask of the platforms that get a `Build/<Platform>/Build.toml`
/// ([`FFI_PROJECT_PLATFORMS_ALL`] for all, 0 for none). Without `overwrite` a project folder that exists and is not
/// empty is refused ([`FFI_PROJECT_ERROR_ALREADY_EXISTS`]); nothing is ever deleted. `object_model` is one of the
/// `FFI_OBJECT_MODEL_*` constants and is fixed from now on.
///
/// # Safety
/// `parent` and `name` must be valid null-terminated strings; `description`, `author` and `engine_version` must be null
/// or valid null-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_create(
    parent: *const c_char,
    name: *const c_char,
    description: *const c_char,
    author: *const c_char,
    engine_version: *const c_char,
    platforms: u32,
    overwrite: bool,
    object_model: u8,
) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let (parent, name, description, author, engine_version) = unsafe {
            (
                required_str(parent, "parent")?,
                required_str(name, "name")?,
                optional_str(description, "description")?,
                optional_str(author, "author")?,
                optional_str(engine_version, "engine_version")?,
            )
        };
        let mut options = CreateOptions::new(name)
            .with_platforms(platforms_from_mask(platforms)?)
            .with_overwrite(overwrite)
            .with_object_model(model_from_number(object_model).ok_or_else(|| {
                Failure::argument(format!("{object_model} is not an object model"))
            })?);
        if let Some(description) = description {
            options = options.with_description(description);
        }
        if let Some(author) = author {
            options = options.with_author(author);
        }
        if let Some(version) = engine_version {
            options = options.with_engine_version(project_system::parse_engine_version(version)?);
        }
        with_state(|state| {
            let opened = state.manager.create(Utf8Path::new(parent), &options)?;
            let recents_error = opened.recents_error;
            finish_open(state, recents_error);
            Ok(())
        })
    })
    .is_some()
}

/// Closes the current project. Returns `true` if a project was open and is now closed; `false` with no error if none
/// was open, and `false` with an error if the manager does not exist.
#[unsafe(no_mangle)]
pub extern "C" fn ffi_project_close() -> bool {
    run(|| with_state(|state| Ok(state.manager.close().is_some()))).unwrap_or(false)
}

/// Whether a project is open. `false` if the manager does not exist (and then the last error says so).
#[unsafe(no_mangle)]
pub extern "C" fn ffi_project_is_open() -> bool {
    run(|| with_state(|state| Ok(state.manager.current().is_some()))).unwrap_or(false)
}

/// Why the list of recent projects could not be written the last time a project was opened or created through this
/// module, or null if it could. Free it with [`crate::ffi_free_string`].
#[unsafe(no_mangle)]
pub extern "C" fn ffi_project_recents_error_message() -> *mut c_char {
    run(|| with_state(|state| Ok(optional_c_string(state.recents_error.as_deref()))))
        .unwrap_or(std::ptr::null_mut())
}

// -- the current project ------------------------------------------------------------------------------------

/// What [`ffi_project_info`] says about the current project. Release it with [`ffi_project_info_free`].
#[repr(C)]
pub struct ProjectInfo {
    /// The id (a UUID as text).
    pub id: *mut c_char,
    /// The name.
    pub name: *mut c_char,
    /// The description (empty if there is none).
    pub description: *mut c_char,
    /// The author; null if there is none.
    pub author: *mut c_char,
    /// The engine version the project was made for (`major.minor.patch`).
    pub engine_version: *mut c_char,
    /// When it was created (RFC 3339); null if unknown.
    pub created_at: *mut c_char,
    /// The project folder, as it was opened.
    pub root_dir: *mut c_char,
    /// The `.coreproject` file.
    pub manifest_path: *mut c_char,
    /// The project was made for an older engine than this one (an upgrade is possible).
    pub engine_older: bool,
    /// The manifest was written at an older format version and was migrated while reading.
    pub manifest_migrated: bool,
    /// The format version the manifest was written at.
    pub stored_format_version: u32,
    /// How many warnings [`ffi_project_warnings`] gives.
    pub warning_count: usize,
    /// The object model of the project, one of the `FFI_OBJECT_MODEL_*` constants.
    pub object_model: u8,
}

/// Fills `out` with what is known about the current project ([`FFI_PROJECT_ERROR_NO_PROJECT_OPEN`] if none is open).
/// Release `out` with [`ffi_project_info_free`].
///
/// # Safety
/// `out` must point to writable memory for a [`ProjectInfo`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_info(out: *mut ProjectInfo) -> bool {
    run(|| {
        let out = required_out(out, "out")?;
        with_state(|state| {
            let project = state.manager.current().ok_or(ProjectError::NoProjectOpen)?;
            let manifest = project.manifest();
            let report = project.report();
            *out = ProjectInfo {
                id: c_string(&manifest.id().to_string()),
                name: c_string(manifest.name()),
                description: c_string(manifest.description()),
                author: optional_c_string(manifest.author()),
                engine_version: c_string(&manifest.engine_version().to_string()),
                created_at: optional_c_string(manifest.created_at()),
                root_dir: c_string(project.root_dir().as_str()),
                manifest_path: c_string(project.manifest_path().as_str()),
                engine_older: report.engine_older,
                manifest_migrated: report.manifest_migrated,
                stored_format_version: report.stored_format_version,
                warning_count: report.warnings.len(),
                object_model: model_number(manifest.object_model()),
            };
            Ok(())
        })
    })
    .is_some()
}

/// Releases what [`ffi_project_info`] filled in. Safe on a zeroed struct and when called twice; null is ignored.
///
/// # Safety
/// `info` must be null or point to a [`ProjectInfo`] filled by [`ffi_project_info`] or zeroed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_info_free(info: *mut ProjectInfo) {
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: forwarded from the caller's contract.
        let Some(info) = (unsafe { info.as_mut() }) else {
            return;
        };
        // SAFETY: each pointer is null or from `c_string`, and is nulled by the call.
        unsafe {
            free_c_string(&mut info.id);
            free_c_string(&mut info.name);
            free_c_string(&mut info.description);
            free_c_string(&mut info.author);
            free_c_string(&mut info.engine_version);
            free_c_string(&mut info.created_at);
            free_c_string(&mut info.root_dir);
            free_c_string(&mut info.manifest_path);
        }
    });
}

/// The warnings of the last open or create of the current project, as strings `"<code>: <message>"` (for example
/// `"CV-PROJ-OPEN-0003: the Assets folder is missing: ..."`). `out_count` receives the number; the result is null when
/// there are none (check [`ffi_project_last_error_code`] to tell that from a failure). Free the array with
/// [`ffi_project_free_strings`].
///
/// # Safety
/// `out_count` must point to a writable `usize`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_warnings(out_count: *mut usize) -> *mut *mut c_char {
    run(|| {
        let out_count = required_out(out_count, "out_count")?;
        with_state(|state| {
            let project = state.manager.current().ok_or(ProjectError::NoProjectOpen)?;
            let warnings: Vec<String> = project
                .report()
                .warnings
                .iter()
                .map(|w| format!("{}: {w}", w.to_diagnostic().code.as_string()))
                .collect();
            let (array, count) = c_string_array(&warnings);
            *out_count = count;
            Ok(array)
        })
    })
    .unwrap_or(std::ptr::null_mut())
}

/// Frees an array of strings returned by this module, and the strings in it. Null is ignored.
///
/// # Safety
/// `strings` must be null or an array of exactly `count` strings returned by this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_free_strings(strings: *mut *mut c_char, count: usize) {
    let _ = std::panic::catch_unwind(|| {
        if strings.is_null() {
            return;
        }
        // SAFETY: the array is a `Box<[*mut c_char]>` of `count` elements made by `c_string_array`, each element a
        // `CString::into_raw` pointer, per the contract above.
        let boxed = unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(strings, count)) };
        for pointer in boxed.iter() {
            if !pointer.is_null() {
                // SAFETY: see above.
                drop(unsafe { CString::from_raw(*pointer) });
            }
        }
    });
}

/// Writes a new description and/or author into the manifest of the current project and saves it. A null argument
/// leaves that value as it is; an empty `author` removes the author. The name cannot be changed (it is the name of
/// the folder).
///
/// # Safety
/// `description` and `author` must be null or valid null-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_save_manifest(
    description: *const c_char,
    author: *const c_char,
) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let (description, author) = unsafe {
            (
                optional_str(description, "description")?,
                optional_str(author, "author")?,
            )
        };
        with_state(|state| {
            let project = state
                .manager
                .current_mut()
                .ok_or(ProjectError::NoProjectOpen)?;
            let mut manifest = project.manifest().clone();
            if let Some(description) = description {
                manifest = manifest.with_description(description)?;
            }
            if let Some(author) = author {
                manifest = manifest.with_author(author)?;
            }
            *project.manifest_mut() = manifest;
            state.manager.save_manifest()?;
            Ok(())
        })
    })
    .is_some()
}

// -- the virtual file system --------------------------------------------------------------------------------

/// Starts the process-wide virtual file system for the current project (see `project_system::Project::start_vfs`).
/// `mode` is 0 (development: every root loose) or 1 (release: the packed roots come from the archive); `archive_path`
/// is required for release and ignored for development (null is fine then). With `create_missing_roots` the missing
/// folders of the layout are created first.
///
/// The VFS can be started once per process: the same project again in the same way succeeds and does nothing; another
/// project, or another mode, fails with [`FFI_PROJECT_ERROR_VFS`] (`CV-PROJ-VFS-0003`). `ffi_vfs_init` starts the VFS
/// too, but without telling the project system, so use one or the other.
///
/// # Safety
/// `archive_path` must be null or a valid null-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_start_vfs(
    mode: u8,
    archive_path: *const c_char,
    create_missing_roots: bool,
) -> bool {
    run(|| {
        let mode = VfsMode::from_u8(mode).ok_or_else(|| {
            Failure::argument(format!(
                "mode byte {mode} is not a valid VfsMode (0 = Development, 1 = Release)"
            ))
        })?;
        // SAFETY: forwarded from the caller's contract.
        let archive = unsafe { optional_str(archive_path, "archive_path") }?;
        let mut options = match mode {
            VfsMode::Development => StartVfsOptions::development(),
            VfsMode::Release => StartVfsOptions::release(archive.unwrap_or("")),
        };
        if mode == VfsMode::Release && archive.is_none() {
            options.archive_path = None;
        }
        options = options.with_create_missing_roots(create_missing_roots);
        with_state(|state| {
            let fs = Arc::clone(state.manager.fs());
            let project = state.manager.current().ok_or(ProjectError::NoProjectOpen)?;
            project.start_vfs(fs, &options)?;
            Ok(())
        })
    })
    .is_some()
}

// -- the recent projects ------------------------------------------------------------------------------------

/// One entry of the list of recent projects. Release it with [`ffi_project_recent_info_free`].
#[repr(C)]
pub struct RecentProjectInfo {
    /// The id (a UUID as text).
    pub id: *mut c_char,
    /// The name when it was last opened.
    pub name: *mut c_char,
    /// The folder, as it was opened.
    pub path: *mut c_char,
    /// When it was last opened (RFC 3339); null if unknown.
    pub last_opened: *mut c_char,
}

/// How many recent projects there are (newest first). 0 if the manager does not exist.
#[unsafe(no_mangle)]
pub extern "C" fn ffi_project_recent_count() -> usize {
    run(|| with_state(|state| Ok(state.manager.recents().len()))).unwrap_or(0)
}

/// Fills `out` with the recent project at `index` (0 is the newest). An index past the end is
/// [`FFI_PROJECT_ERROR_INVALID_ARGUMENT`]. Release `out` with [`ffi_project_recent_info_free`].
///
/// # Safety
/// `out` must point to writable memory for a [`RecentProjectInfo`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_recent_get(index: usize, out: *mut RecentProjectInfo) -> bool {
    run(|| {
        let out = required_out(out, "out")?;
        with_state(|state| {
            let entry = state
                .manager
                .recents()
                .entries()
                .get(index)
                .ok_or_else(|| {
                    Failure::argument(format!("recent project index {index} is past the end"))
                })?;
            *out = RecentProjectInfo {
                id: c_string(&entry.id.to_string()),
                name: c_string(&entry.name),
                path: c_string(entry.path.as_str()),
                last_opened: optional_c_string(entry.last_opened.as_deref()),
            };
            Ok(())
        })
    })
    .is_some()
}

/// Releases what [`ffi_project_recent_get`] filled in. Safe on a zeroed struct and when called twice; null is ignored.
///
/// # Safety
/// `info` must be null or point to a [`RecentProjectInfo`] filled by [`ffi_project_recent_get`] or zeroed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_recent_info_free(info: *mut RecentProjectInfo) {
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: forwarded from the caller's contract.
        let Some(info) = (unsafe { info.as_mut() }) else {
            return;
        };
        // SAFETY: each pointer is null or from `c_string`, and is nulled by the call.
        unsafe {
            free_c_string(&mut info.id);
            free_c_string(&mut info.name);
            free_c_string(&mut info.path);
            free_c_string(&mut info.last_opened);
        }
    });
}

/// Takes the project with this id out of the list of recent projects (the project itself is not touched). Returns
/// `true` if it was in the list; `false` with no error if not; `false` with an error if the list could not be written
/// (the entry is gone from memory either way).
///
/// # Safety
/// `id` must be a valid null-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_recent_forget(id: *const c_char) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let id = unsafe { required_str(id, "id") }?;
        let id = ProjectId::parse(id)
            .map_err(|_| Failure::argument(format!("`{id}` is not a project id")))?;
        with_state(|state| Ok(state.manager.forget_recent(id)?))
    })
    .unwrap_or(false)
}

/// Empties the list of recent projects.
#[unsafe(no_mangle)]
pub extern "C" fn ffi_project_recent_clear() -> bool {
    run(|| with_state(|state| Ok(state.manager.clear_recents()?))).is_some()
}

/// Takes the projects whose folder is gone out of the list of recent projects. `out_removed` receives how many.
///
/// # Safety
/// `out_removed` must point to a writable `usize`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_recent_prune(out_removed: *mut usize) -> bool {
    run(|| {
        let out_removed = required_out(out_removed, "out_removed")?;
        with_state(|state| {
            *out_removed = state.manager.prune_recents()?.len();
            Ok(())
        })
    })
    .is_some()
}

// -- settings -----------------------------------------------------------------------------------------------

/// Settings, as [`ffi_project_settings_load`] gives them. Release with [`ffi_project_settings_free`].
#[repr(C)]
pub struct SettingsInfo {
    /// The startup scene (a path inside `Assets`); null if not set.
    pub startup_scene: *mut c_char,
    /// The default platform number, or `FFI_PROJECT_PLATFORM_NONE`.
    pub default_platform: u8,
    /// The packages (names); null when there are none. Only the project settings have packages.
    pub packages: *mut *mut c_char,
    /// How many packages.
    pub package_count: usize,
    /// Whether the settings file exists (`false`: these are the defaults).
    pub exists: bool,
}

/// Loads settings of the current project into `out`. `kind` is `FFI_PROJECT_SETTINGS_PROJECT`, `_USER` or
/// `_EFFECTIVE` (the user's on top of the project's). Without the file the defaults come back with `exists = false`.
/// Release `out` with [`ffi_project_settings_free`].
///
/// # Safety
/// `out` must point to writable memory for a [`SettingsInfo`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_settings_load(kind: u8, out: *mut SettingsInfo) -> bool {
    run(|| {
        let out = required_out(out, "out")?;
        with_state(|state| {
            let fs = Arc::clone(state.manager.fs());
            let project = state.manager.current().ok_or(ProjectError::NoProjectOpen)?;
            let (scene, platform, packages, exists): (
                Option<String>,
                Option<Platform>,
                Vec<String>,
                bool,
            ) = match kind {
                FFI_PROJECT_SETTINGS_PROJECT => {
                    let read = project.load_settings(&*fs)?;
                    (
                        read.settings.startup_scene,
                        read.settings.default_platform,
                        read.settings.packages,
                        read.exists,
                    )
                }
                FFI_PROJECT_SETTINGS_USER => {
                    let read = project.load_user_settings(&*fs)?;
                    (
                        read.settings.startup_scene,
                        read.settings.default_platform,
                        Vec::new(),
                        read.exists,
                    )
                }
                FFI_PROJECT_SETTINGS_EFFECTIVE => {
                    let settings = project.load_effective_settings(&*fs)?;
                    let exists = fs.exists(&project.settings_path())
                        || fs.exists(&project.user_settings_path());
                    (
                        settings.startup_scene,
                        settings.default_platform,
                        settings.packages,
                        exists,
                    )
                }
                other => {
                    return Err(Failure::argument(format!(
                        "settings kind {other} is not 0 (project), 1 (user) or 2 (effective)"
                    )));
                }
            };
            let (array, count) = c_string_array(&packages);
            *out = SettingsInfo {
                startup_scene: optional_c_string(scene.as_deref()),
                default_platform: platform.map_or(FFI_PROJECT_PLATFORM_NONE, platform_number),
                packages: array,
                package_count: count,
                exists,
            };
            Ok(())
        })
    })
    .is_some()
}

/// Releases what [`ffi_project_settings_load`] filled in. Safe on a zeroed struct and when called twice.
///
/// # Safety
/// `info` must be null or point to a [`SettingsInfo`] filled by [`ffi_project_settings_load`] or zeroed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_settings_free(info: *mut SettingsInfo) {
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: forwarded from the caller's contract.
        let Some(info) = (unsafe { info.as_mut() }) else {
            return;
        };
        // SAFETY: see `ffi_project_info_free`; the array is from `c_string_array`.
        unsafe {
            free_c_string(&mut info.startup_scene);
            ffi_project_free_strings(info.packages, info.package_count);
        }
        info.packages = std::ptr::null_mut();
        info.package_count = 0;
    });
}

/// Saves settings of the current project: `kind` is `FFI_PROJECT_SETTINGS_PROJECT` or `_USER`. The file is written
/// whole: a null `startup_scene` means no startup scene, `FFI_PROJECT_PLATFORM_NONE` no default platform. `packages`
/// (`package_count` strings) belong to the project settings; for the user settings `package_count` must be 0.
///
/// # Safety
/// `startup_scene` must be null or a valid string; `packages` must point to `package_count` valid strings (it may be
/// null when `package_count` is 0).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_settings_save(
    kind: u8,
    startup_scene: *const c_char,
    default_platform: u8,
    packages: *const *const c_char,
    package_count: usize,
) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let scene = unsafe { optional_str(startup_scene, "startup_scene") }?.map(str::to_owned);
        let platform = optional_platform(default_platform)?;
        let mut names = Vec::with_capacity(package_count.min(project_system::MAX_PACKAGES));
        if package_count > 0 {
            if packages.is_null() {
                return Err(Failure::argument(
                    "packages was null but package_count was not 0",
                ));
            }
            if package_count > project_system::MAX_PACKAGES {
                return Err(Failure::argument(format!(
                    "{package_count} packages, the limit is {}",
                    project_system::MAX_PACKAGES
                )));
            }
            for index in 0..package_count {
                // SAFETY: the caller guarantees `package_count` valid entries.
                let entry = unsafe { *packages.add(index) };
                // SAFETY: forwarded from the caller's contract.
                names.push(unsafe { required_str(entry, "packages[i]") }?.to_owned());
            }
        }
        match kind {
            FFI_PROJECT_SETTINGS_PROJECT => with_state(|state| {
                state.manager.save_settings(&ProjectSettings {
                    startup_scene: scene,
                    default_platform: platform,
                    packages: names,
                })?;
                Ok(())
            }),
            FFI_PROJECT_SETTINGS_USER => {
                if !names.is_empty() {
                    return Err(Failure::argument(
                        "the user settings have no packages (package_count must be 0)",
                    ));
                }
                with_state(|state| {
                    state.manager.save_user_settings(&UserSettings {
                        startup_scene: scene,
                        default_platform: platform,
                    })?;
                    Ok(())
                })
            }
            other => Err(Failure::argument(format!(
                "settings kind {other} is not 0 (project) or 1 (user)"
            ))),
        }
    })
    .is_some()
}

// -- build configurations -----------------------------------------------------------------------------------

/// A `Build.toml`, as [`ffi_project_build_config_load`] gives it. Release with [`ffi_project_build_config_free`].
#[repr(C)]
pub struct BuildConfigInfo {
    /// The platform number.
    pub platform: u8,
    /// The optimisation level (`FFI_PROJECT_OPT_*`).
    pub optimization: u8,
    /// The target triple.
    pub target_triple: *mut c_char,
    /// The output folder, relative to `Build/<Platform>/`.
    pub output_dir: *mut c_char,
    /// The name of the built product; null if the project name is used.
    pub output_name: *mut c_char,
}

/// The platforms that have a `Build.toml`, as a mask in `out_mask`.
///
/// # Safety
/// `out_mask` must point to a writable `u32`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_build_platforms(out_mask: *mut u32) -> bool {
    run(|| {
        let out_mask = required_out(out_mask, "out_mask")?;
        with_state(|state| {
            let fs = Arc::clone(state.manager.fs());
            let project = state.manager.current().ok_or(ProjectError::NoProjectOpen)?;
            *out_mask = project
                .build_platforms(&*fs)
                .into_iter()
                .fold(0u32, |mask, platform| {
                    mask | (1 << platform_number(platform))
                });
            Ok(())
        })
    })
    .is_some()
}

/// Loads the `Build.toml` of a platform of the current project into `out`. A platform without a file is
/// [`FFI_PROJECT_ERROR_IO`]. Release `out` with [`ffi_project_build_config_free`].
///
/// # Safety
/// `out` must point to writable memory for a [`BuildConfigInfo`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_build_config_load(
    platform: u8,
    out: *mut BuildConfigInfo,
) -> bool {
    run(|| {
        let out = required_out(out, "out")?;
        let platform = platform_from(platform)?;
        with_state(|state| {
            let fs = Arc::clone(state.manager.fs());
            let project = state.manager.current().ok_or(ProjectError::NoProjectOpen)?;
            let config = project.load_build_config(&*fs, platform)?;
            *out = BuildConfigInfo {
                platform: platform_number(config.platform),
                optimization: optimization_number(config.optimization),
                target_triple: c_string(&config.target_triple),
                output_dir: c_string(&config.output_dir),
                output_name: optional_c_string(config.output_name.as_deref()),
            };
            Ok(())
        })
    })
    .is_some()
}

/// Releases what [`ffi_project_build_config_load`] filled in. Safe on a zeroed struct and when called twice.
///
/// # Safety
/// `info` must be null or point to a [`BuildConfigInfo`] filled by [`ffi_project_build_config_load`] or zeroed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_build_config_free(info: *mut BuildConfigInfo) {
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: forwarded from the caller's contract.
        let Some(info) = (unsafe { info.as_mut() }) else {
            return;
        };
        // SAFETY: each pointer is null or from `c_string`, and is nulled by the call.
        unsafe {
            free_c_string(&mut info.target_triple);
            free_c_string(&mut info.output_dir);
            free_c_string(&mut info.output_name);
        }
    });
}

/// Saves the `Build.toml` of a platform of the current project (creating `Build/<Platform>/` if needed). The values
/// are checked ([`FFI_PROJECT_ERROR_INVALID_FIELD`]): the target triple is 1 to 64 letters, digits, `_`, `-` or `.`;
/// `output_dir` is relative and written with `/`, without `..`; `output_name`, if given, is a legal file name.
///
/// # Safety
/// `target_triple` and `output_dir` must be valid null-terminated strings; `output_name` must be null or valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_project_build_config_save(
    platform: u8,
    optimization: u8,
    target_triple: *const c_char,
    output_dir: *const c_char,
    output_name: *const c_char,
) -> bool {
    run(|| {
        let platform = platform_from(platform)?;
        let optimization = optimization_from(optimization)?;
        // SAFETY: forwarded from the caller's contract.
        let (triple, dir, name) = unsafe {
            (
                required_str(target_triple, "target_triple")?,
                required_str(output_dir, "output_dir")?,
                optional_str(output_name, "output_name")?,
            )
        };
        let config = BuildConfig {
            platform,
            target_triple: triple.to_owned(),
            optimization,
            output_dir: dir.to_owned(),
            output_name: name.map(str::to_owned),
        };
        with_state(|state| {
            state.manager.save_build_config(&config)?;
            Ok(())
        })
    })
    .is_some()
}

// -- tests --------------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::FFI_OBJECT_MODEL_ECS;

    fn c(text: &str) -> CString {
        CString::new(text).unwrap()
    }

    fn take(pointer: *mut c_char) -> Option<String> {
        if pointer.is_null() {
            return None;
        }
        // SAFETY: every pointer given here was just returned by this module.
        let text = unsafe { CStr::from_ptr(pointer) }
            .to_str()
            .unwrap()
            .to_owned();
        // SAFETY: as above, and it is freed once.
        unsafe { crate::ffi_free_string(pointer) };
        Some(text)
    }

    fn error_code() -> u8 {
        ffi_project_last_error_code()
    }

    fn error_diagnostic() -> Option<String> {
        take(ffi_project_last_error_diagnostic())
    }

    #[test]
    fn error_kinds_follow_the_stable_codes() {
        let error = ProjectError::NoProjectOpen;
        assert_eq!(error_kind(&error), FFI_PROJECT_ERROR_NO_PROJECT_OPEN);
        let error = ProjectError::DirectoryNotEmpty("p".into());
        assert_eq!(error_kind(&error), FFI_PROJECT_ERROR_ALREADY_EXISTS);
        let error = ProjectError::ManifestNotFound("p".into());
        assert_eq!(error_kind(&error), FFI_PROJECT_ERROR_NOT_A_PROJECT);
        let failure = Failure::from(error);
        assert_eq!(failure.diagnostic.as_deref(), Some("CV-PROJ-LOCATE-0001"));
    }

    #[test]
    fn masks_flags_and_enums_are_checked() {
        assert_eq!(platforms_from_mask(0).unwrap(), Vec::<Platform>::new());
        assert_eq!(
            platforms_from_mask(FFI_PROJECT_PLATFORMS_ALL).unwrap(),
            Platform::ALL.to_vec()
        );
        assert_eq!(platforms_from_mask(0b10).unwrap(), vec![Platform::Linux]);
        assert!(platforms_from_mask(1 << 5).is_err());
        assert!(platforms_from_mask(u32::MAX).is_err());
        for platform in Platform::ALL {
            assert_eq!(platform_from(platform_number(platform)).unwrap(), platform);
        }
        assert!(platform_from(5).is_err());
        assert!(platform_from(FFI_PROJECT_PLATFORM_NONE).is_err());
        assert_eq!(optional_platform(FFI_PROJECT_PLATFORM_NONE).unwrap(), None);
        assert!(open_options(0b1000).is_err());
        let options =
            open_options(FFI_PROJECT_OPEN_STRICT_LAYOUT | FFI_PROJECT_OPEN_SKIP_ENGINE_CHECK)
                .unwrap();
        assert!(
            options.strict_layout && !options.check_engine_version && !options.create_missing_roots
        );
        for level in [
            OptimizationLevel::Debug,
            OptimizationLevel::Release,
            OptimizationLevel::Dist,
        ] {
            assert_eq!(
                optimization_from(optimization_number(level)).unwrap(),
                level
            );
        }
        assert!(optimization_from(3).is_err());
    }

    #[test]
    fn strings_survive_an_interior_nul_and_arrays_free_cleanly() {
        let pointer = c_string("a\0b");
        assert_eq!(take(pointer).as_deref(), Some("a\u{FFFD}b"));
        assert!(c_string_array(&[]).0.is_null());
        let (array, count) = c_string_array(&["x".to_owned(), "y".to_owned()]);
        assert_eq!(count, 2);
        // SAFETY: `array` and `count` come from `c_string_array`.
        unsafe { ffi_project_free_strings(array, count) };
        // SAFETY: null is documented as ignored.
        unsafe { ffi_project_free_strings(std::ptr::null_mut(), 0) };
    }

    static EVENTS: Mutex<Vec<(u8, Option<String>, u8)>> = Mutex::new(Vec::new());

    extern "C" fn record_event(kind: u8, id: *const c_char, platform: u8, user_data: *mut c_void) {
        assert_eq!(user_data as usize, 0xABCD);
        // SAFETY: `id` is null or a valid string for the duration of the callback.
        let id =
            (!id.is_null()).then(|| unsafe { CStr::from_ptr(id) }.to_str().unwrap().to_owned());
        EVENTS.lock().unwrap().push((kind, id, platform));
    }

    fn events() -> Vec<(u8, Option<String>, u8)> {
        std::mem::take(&mut *EVENTS.lock().unwrap())
    }

    /// The whole surface in one test: the manager is process-wide, so one test walks through it in order.
    #[test]
    #[cfg_attr(miri, ignore = "uses the real disk and the real clock")]
    fn the_whole_surface_works_in_one_process() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().to_str().unwrap().to_owned();
        let recents = format!("{base}/cfg/recent-projects.json");

        // SAFETY (the whole test): every pointer is a valid C string made here, an out struct on the stack, or null
        // where the function documents null.
        unsafe {
            // Before init everything says so.
            assert!(!ffi_project_is_open());
            assert_eq!(error_code(), FFI_PROJECT_ERROR_NOT_INITIALIZED);
            assert_eq!(error_diagnostic().as_deref(), Some("CV-PROJ-FFI-0002"));
            assert!(!ffi_project_open(c(&base).as_ptr(), 0));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_NOT_INITIALIZED);
            assert_eq!(ffi_project_recent_count(), 0);
            ffi_project_shutdown();
            assert_eq!(
                error_code(),
                FFI_PROJECT_ERROR_NONE,
                "a shutdown without a manager is not an error"
            );

            ffi_project_set_event_callback(Some(record_event), 0xABCD as *mut c_void);

            // A broken recents file is an error the caller can handle.
            std::fs::create_dir_all(format!("{base}/cfg")).unwrap();
            std::fs::write(&recents, "{ not json").unwrap();
            assert!(!ffi_project_init(c(&recents).as_ptr(), false));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_FORMAT);
            assert!(error_diagnostic().unwrap().starts_with("CV-PROJ-FORMAT-"));
            std::fs::remove_file(&recents).unwrap();

            assert!(ffi_project_init(c(&recents).as_ptr(), false));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_NONE);
            assert!(!ffi_project_init(std::ptr::null(), false));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_ALREADY_INITIALIZED);

            // Nothing open yet.
            assert!(!ffi_project_is_open());
            assert_eq!(error_code(), FFI_PROJECT_ERROR_NONE);
            assert!(!ffi_project_close(), "nothing to close, and no error");
            assert_eq!(error_code(), FFI_PROJECT_ERROR_NONE);
            let mut info: ProjectInfo = std::mem::zeroed();
            assert!(!ffi_project_info(&raw mut info));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_NO_PROJECT_OPEN);
            assert_eq!(error_diagnostic().as_deref(), Some("CV-PROJ-STATE-0001"));

            // Bad arguments.
            assert!(!ffi_project_open(std::ptr::null(), 0));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_INVALID_ARGUMENT);
            assert!(!ffi_project_open(c(&base).as_ptr(), 1 << 20));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_INVALID_ARGUMENT);
            assert!(!ffi_project_info(std::ptr::null_mut()));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_INVALID_ARGUMENT);
            let bad_utf8 = [0xffu8, 0xfe, 0];
            assert!(!ffi_project_open(bad_utf8.as_ptr().cast(), 0));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_INVALID_ARGUMENT);

            // Create.
            let name = c("Ffi Game");
            let desc = c("Made through the FFI");
            let author = c("Ada");
            let version = c("0.1.0");
            assert!(!ffi_project_create(
                c(&base).as_ptr(),
                c("a/b").as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                FFI_PROJECT_PLATFORMS_ALL,
                false,
                FFI_OBJECT_MODEL_ECS,
            ));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_INVALID_FIELD);
            assert!(!ffi_project_create(
                c(&base).as_ptr(),
                name.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                c("1.2").as_ptr(),
                FFI_PROJECT_PLATFORMS_ALL,
                false,
                FFI_OBJECT_MODEL_ECS,
            ));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_INVALID_FIELD);
            assert!(!ffi_project_create(
                c(&base).as_ptr(),
                name.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                1 << 9,
                false,
                FFI_OBJECT_MODEL_ECS,
            ));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_INVALID_ARGUMENT);
            assert!(events().is_empty(), "failed calls publish nothing");

            assert!(ffi_project_create(
                c(&base).as_ptr(),
                name.as_ptr(),
                desc.as_ptr(),
                author.as_ptr(),
                version.as_ptr(),
                0b11, // Windows and Linux
                false,
                FFI_OBJECT_MODEL_ECS,
            ));
            assert!(ffi_project_is_open());
            let seen = events();
            let kinds: Vec<u8> = seen.iter().map(|e| e.0).collect();
            assert_eq!(
                kinds,
                [
                    FFI_PROJECT_EVENT_CREATED,
                    FFI_PROJECT_EVENT_OPENED,
                    FFI_PROJECT_EVENT_RECENTS_CHANGED
                ]
            );
            assert_eq!(seen[0].1, seen[1].1);
            assert!(seen[2].1.is_none());

            // Creating the same project again is refused.
            assert!(!ffi_project_create(
                c(&base).as_ptr(),
                name.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                false,
                FFI_OBJECT_MODEL_ECS,
            ));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_ALREADY_EXISTS);
            assert_eq!(error_diagnostic().as_deref(), Some("CV-PROJ-CREATE-0001"));
            assert!(
                ffi_project_is_open(),
                "a failed create leaves the project open"
            );

            // Info.
            assert!(ffi_project_info(&raw mut info));
            assert_eq!(CStr::from_ptr(info.name).to_str().unwrap(), "Ffi Game");
            assert_eq!(
                CStr::from_ptr(info.description).to_str().unwrap(),
                "Made through the FFI"
            );
            assert_eq!(CStr::from_ptr(info.author).to_str().unwrap(), "Ada");
            assert_eq!(
                CStr::from_ptr(info.engine_version).to_str().unwrap(),
                "0.1.0"
            );
            assert!(!info.created_at.is_null());
            assert!(
                CStr::from_ptr(info.root_dir)
                    .to_str()
                    .unwrap()
                    .ends_with("Ffi Game")
            );
            assert!(
                CStr::from_ptr(info.manifest_path)
                    .to_str()
                    .unwrap()
                    .ends_with("Ffi Game.coreproject")
            );
            assert_eq!(info.stored_format_version, 1);
            assert!(!info.manifest_migrated);
            let created_id = CStr::from_ptr(info.id).to_str().unwrap().to_owned();
            assert_eq!(seen[0].1.as_deref(), Some(created_id.as_str()));
            ffi_project_info_free(&raw mut info);
            assert!(info.name.is_null());
            ffi_project_info_free(&raw mut info);
            ffi_project_info_free(std::ptr::null_mut());

            // The manifest.
            assert!(ffi_project_save_manifest(
                c("Changed").as_ptr(),
                c("").as_ptr()
            ));
            assert!(ffi_project_info(&raw mut info));
            assert_eq!(
                CStr::from_ptr(info.description).to_str().unwrap(),
                "Changed"
            );
            assert!(info.author.is_null(), "an empty author removes the author");
            ffi_project_info_free(&raw mut info);
            assert!(!ffi_project_save_manifest(
                c("bell\u{7}").as_ptr(),
                std::ptr::null()
            ));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_INVALID_FIELD);
            assert!(
                events()
                    .iter()
                    .any(|e| e.0 == FFI_PROJECT_EVENT_MANIFEST_SAVED)
            );

            // Settings: project, user, effective.
            let mut settings: SettingsInfo = std::mem::zeroed();
            assert!(ffi_project_settings_load(
                FFI_PROJECT_SETTINGS_PROJECT,
                &raw mut settings
            ));
            assert!(
                settings.exists && settings.startup_scene.is_null() && settings.package_count == 0
            );
            assert_eq!(settings.default_platform, FFI_PROJECT_PLATFORM_NONE);
            ffi_project_settings_free(&raw mut settings);
            let scene = c("Scenes/Main.scene");
            let packages = [c("core-ui"), c("physics")];
            let package_ptrs: Vec<*const c_char> = packages.iter().map(|p| p.as_ptr()).collect();
            assert!(ffi_project_settings_save(
                FFI_PROJECT_SETTINGS_PROJECT,
                scene.as_ptr(),
                FFI_PROJECT_PLATFORM_LINUX,
                package_ptrs.as_ptr(),
                2
            ));
            assert!(ffi_project_settings_save(
                FFI_PROJECT_SETTINGS_USER,
                std::ptr::null(),
                FFI_PROJECT_PLATFORM_WINDOWS,
                std::ptr::null(),
                0
            ));
            assert!(ffi_project_settings_load(
                FFI_PROJECT_SETTINGS_EFFECTIVE,
                &raw mut settings
            ));
            assert_eq!(
                CStr::from_ptr(settings.startup_scene).to_str().unwrap(),
                "Scenes/Main.scene"
            );
            assert_eq!(
                settings.default_platform, FFI_PROJECT_PLATFORM_WINDOWS,
                "the user's platform wins"
            );
            assert_eq!(settings.package_count, 2);
            assert_eq!(
                CStr::from_ptr(*settings.packages.add(1)).to_str().unwrap(),
                "physics"
            );
            ffi_project_settings_free(&raw mut settings);
            assert!(settings.packages.is_null());
            assert!(!ffi_project_settings_save(
                FFI_PROJECT_SETTINGS_USER,
                std::ptr::null(),
                FFI_PROJECT_PLATFORM_NONE,
                package_ptrs.as_ptr(),
                1
            ));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_INVALID_ARGUMENT);
            assert!(!ffi_project_settings_save(
                FFI_PROJECT_SETTINGS_PROJECT,
                c("../up").as_ptr(),
                FFI_PROJECT_PLATFORM_NONE,
                std::ptr::null(),
                0
            ));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_INVALID_FIELD);
            assert!(!ffi_project_settings_load(9, &raw mut settings));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_INVALID_ARGUMENT);

            // Build configurations.
            let mut mask = 0u32;
            assert!(ffi_project_build_platforms(&raw mut mask));
            assert_eq!(mask, 0b11);
            let mut build: BuildConfigInfo = std::mem::zeroed();
            assert!(ffi_project_build_config_load(
                FFI_PROJECT_PLATFORM_LINUX,
                &raw mut build
            ));
            assert_eq!(
                CStr::from_ptr(build.target_triple).to_str().unwrap(),
                "x86_64-unknown-linux-gnu"
            );
            assert_eq!(build.optimization, FFI_PROJECT_OPT_DEBUG);
            assert!(build.output_name.is_null());
            ffi_project_build_config_free(&raw mut build);
            assert!(ffi_project_build_config_save(
                FFI_PROJECT_PLATFORM_ANDROID,
                FFI_PROJECT_OPT_RELEASE,
                c("aarch64-linux-android").as_ptr(),
                c("out").as_ptr(),
                c("Game").as_ptr()
            ));
            assert!(ffi_project_build_platforms(&raw mut mask));
            assert_eq!(mask, 0b1011, "Windows, Linux and the new Android");
            assert!(ffi_project_build_config_load(
                FFI_PROJECT_PLATFORM_ANDROID,
                &raw mut build
            ));
            assert_eq!(build.optimization, FFI_PROJECT_OPT_RELEASE);
            assert_eq!(CStr::from_ptr(build.output_name).to_str().unwrap(), "Game");
            ffi_project_build_config_free(&raw mut build);
            assert!(!ffi_project_build_config_load(
                FFI_PROJECT_PLATFORM_IOS,
                &raw mut build
            ));
            assert_eq!(
                error_code(),
                FFI_PROJECT_ERROR_IO,
                "iOS has no Build.toml in this project"
            );
            assert!(!ffi_project_build_config_save(
                FFI_PROJECT_PLATFORM_LINUX,
                FFI_PROJECT_OPT_DEBUG,
                c("x").as_ptr(),
                c("../escape").as_ptr(),
                std::ptr::null()
            ));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_INVALID_FIELD);
            assert!(!ffi_project_build_config_save(
                7,
                0,
                c("x").as_ptr(),
                c("d").as_ptr(),
                std::ptr::null()
            ));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_INVALID_ARGUMENT);
            assert!(!ffi_project_build_config_save(
                FFI_PROJECT_PLATFORM_LINUX,
                9,
                c("x").as_ptr(),
                c("d").as_ptr(),
                std::ptr::null()
            ));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_INVALID_ARGUMENT);
            let saves: Vec<(u8, u8)> = events()
                .iter()
                .filter(|e| e.0 == FFI_PROJECT_EVENT_BUILD_CONFIG_SAVED)
                .map(|e| (e.0, e.2))
                .collect();
            assert_eq!(
                saves,
                [(
                    FFI_PROJECT_EVENT_BUILD_CONFIG_SAVED,
                    FFI_PROJECT_PLATFORM_ANDROID
                )]
            );

            // The VFS: only the refusals (the VFS can start once per process, and other tests may use it).
            assert!(!ffi_project_start_vfs(7, std::ptr::null(), false));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_INVALID_ARGUMENT);
            assert!(!ffi_project_start_vfs(1, std::ptr::null(), false));
            assert_eq!(
                error_code(),
                FFI_PROJECT_ERROR_VFS,
                "release needs an archive"
            );
            assert!(error_diagnostic().unwrap().starts_with("CV-PROJ-VFS-"));

            // A second project: opening replaces the first; the list has both.
            let second = c("Second");
            assert!(ffi_project_create(
                c(&base).as_ptr(),
                second.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                false,
                FFI_OBJECT_MODEL_ECS,
            ));
            let kinds: Vec<u8> = events().iter().map(|e| e.0).collect();
            assert_eq!(
                kinds,
                [
                    FFI_PROJECT_EVENT_CLOSED,
                    FFI_PROJECT_EVENT_CREATED,
                    FFI_PROJECT_EVENT_OPENED,
                    FFI_PROJECT_EVENT_RECENTS_CHANGED
                ]
            );
            assert!(ffi_project_open(
                c(&format!("{base}/Ffi Game")).as_ptr(),
                FFI_PROJECT_OPEN_STRICT_LAYOUT
            ));
            let kinds: Vec<u8> = events().iter().map(|e| e.0).collect();
            assert_eq!(
                kinds,
                [
                    FFI_PROJECT_EVENT_CLOSED,
                    FFI_PROJECT_EVENT_OPENED,
                    FFI_PROJECT_EVENT_RECENTS_CHANGED
                ]
            );
            assert!(!ffi_project_open(c(&format!("{base}/nowhere")).as_ptr(), 0));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_IO);
            assert!(ffi_project_is_open());
            assert!(events().is_empty());

            // Warnings: a fresh clone has no `Build`, `Cache`, ... which is normal; remove a tracked folder.
            let mut count = 99usize;
            let none = ffi_project_warnings(&raw mut count);
            assert!(none.is_null() && count == 0);
            assert_eq!(error_code(), FFI_PROJECT_ERROR_NONE);
            std::fs::remove_dir_all(format!("{base}/Second/Mods")).unwrap();
            assert!(ffi_project_open(c(&format!("{base}/Second")).as_ptr(), 0));
            let warnings = ffi_project_warnings(&raw mut count);
            assert_eq!(count, 1);
            let text = CStr::from_ptr(*warnings).to_str().unwrap().to_owned();
            assert!(text.starts_with("CV-PROJ-OPEN-0003: "), "{text}");
            ffi_project_free_strings(warnings, count);
            events();

            // Recents: newest first, persisted in the file, forget / prune / clear.
            assert_eq!(ffi_project_recent_count(), 2);
            let mut entry: RecentProjectInfo = std::mem::zeroed();
            assert!(ffi_project_recent_get(0, &raw mut entry));
            assert_eq!(CStr::from_ptr(entry.name).to_str().unwrap(), "Second");
            assert!(!entry.last_opened.is_null());
            let second_id = CStr::from_ptr(entry.id).to_str().unwrap().to_owned();
            ffi_project_recent_info_free(&raw mut entry);
            assert!(!ffi_project_recent_get(2, &raw mut entry));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_INVALID_ARGUMENT);
            assert!(
                std::fs::read_to_string(&recents)
                    .unwrap()
                    .contains("Ffi Game")
            );
            assert!(ffi_project_recents_error_message().is_null());

            std::fs::remove_dir_all(format!("{base}/Ffi Game")).unwrap();
            let mut removed = 0usize;
            assert!(ffi_project_recent_prune(&raw mut removed));
            assert_eq!(removed, 1);
            assert_eq!(ffi_project_recent_count(), 1);
            assert!(!ffi_project_recent_forget(c("not-a-uuid").as_ptr()));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_INVALID_ARGUMENT);
            assert!(ffi_project_recent_forget(c(&second_id).as_ptr()));
            assert!(!ffi_project_recent_forget(c(&second_id).as_ptr()));
            assert_eq!(error_code(), FFI_PROJECT_ERROR_NONE);
            assert_eq!(ffi_project_recent_count(), 0);
            assert!(ffi_project_recent_clear());
            events();

            // Close, shut down, and start again from the file.
            assert!(ffi_project_close());
            assert!(!ffi_project_is_open());
            assert_eq!(
                events().iter().map(|e| e.0).collect::<Vec<_>>(),
                [FFI_PROJECT_EVENT_CLOSED]
            );
            ffi_project_shutdown();
            assert!(!ffi_project_is_open());
            assert_eq!(error_code(), FFI_PROJECT_ERROR_NOT_INITIALIZED);

            // The callback can be removed.
            ffi_project_set_event_callback(None, std::ptr::null_mut());
            assert!(ffi_project_init(c(&recents).as_ptr(), false));
            assert!(ffi_project_create(
                c(&base).as_ptr(),
                c("Silent").as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                false,
                FFI_OBJECT_MODEL_ECS,
            ));
            assert!(events().is_empty());
            ffi_project_shutdown();
        }
    }
}
