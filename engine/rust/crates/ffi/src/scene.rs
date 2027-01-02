//! Scene FFI surface: one C ABI over [`object_system::Scene`], so C++ works with an ECS and an OOP project in
//! exactly the same way (milestone O10 of the OOP plan).
//!
//! # Handles
//! A [`SceneHandle`] owns a scene and the type registry used to read and write its components. C++ gets one from
//! [`ffi_scene_create`] (an empty scene that knows the standard components) or from Rust game code, which
//! registers its own components on the concrete scene and hands it over with [`SceneHandle::into_raw`].
//! Release it with [`ffi_scene_destroy`]. A handle is **not** thread safe: one thread at a time.
//!
//! # Objects
//! An object is a `uint64_t`: the slot in the low half, the generation in the high half. [`FFI_OBJECT_NONE`]
//! stands for "no object" (no parent, nothing found). An id of a destroyed object is refused.
//!
//! # Components
//! A component is named by its type path (`object_system::Transform`) and crosses as JSON text. The type has to be
//! registered in the handle. [`ffi_scene_component_set`] replaces the whole value in place, so the order of the
//! components (which an OOP scene runs its behaviours in) does not change. Unknown fields are refused.
//!
//! # Errors
//! Every function that returns `bool` returns `false` on failure, every function that returns a string returns
//! null. [`ffi_scene_last_error_code`] and [`ffi_scene_last_error_message`] then say why (per thread; each
//! `ffi_scene_*` call clears the slot first). A refused operation changes nothing.

use std::cell::RefCell;
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::panic::{AssertUnwindSafe, catch_unwind};

use ecs::World;
use object_system::{
    FrameContext, ObjectDesc, ObjectId, ObjectModel, ObjectUuid, Scene, SceneData, SceneDataError,
    SceneError, Transform, apply, capture, register_standard_components,
};
use oop::OopScene;
use reflection::{TypeKey, TypeRegistry};
use serialization::json::{self, JsonOptions};
use serialization::{ReadOptions, from_value_dyn_with, to_value};

/// [`ObjectModel::Ecs`].
pub const FFI_OBJECT_MODEL_ECS: u8 = 0;
/// [`ObjectModel::Oop`].
pub const FFI_OBJECT_MODEL_OOP: u8 = 1;

/// "No object".
pub const FFI_OBJECT_NONE: u64 = u64::MAX;

/// The last call succeeded.
pub const FFI_SCENE_ERROR_NONE: u8 = 255;
/// A null or non-UTF-8 argument, or an unknown enum value.
pub const FFI_SCENE_ERROR_INVALID_ARGUMENT: u8 = 0;
/// The object does not exist.
pub const FFI_SCENE_ERROR_UNKNOWN_OBJECT: u8 = 1;
/// The persistent id is taken or nil.
pub const FFI_SCENE_ERROR_UUID: u8 = 2;
/// The new parent is the object itself or one of its descendants.
pub const FFI_SCENE_ERROR_HIERARCHY_CYCLE: u8 = 3;
/// The component type is not registered in the scene.
pub const FFI_SCENE_ERROR_NOT_REGISTERED: u8 = 4;
/// The object already has a component of this type.
pub const FFI_SCENE_ERROR_COMPONENT_EXISTS: u8 = 5;
/// The object has no component of this type.
pub const FFI_SCENE_ERROR_COMPONENT_MISSING: u8 = 6;
/// The component is in use right now.
pub const FFI_SCENE_ERROR_COMPONENT_BUSY: u8 = 7;
/// The JSON is not a valid component or scene.
pub const FFI_SCENE_ERROR_INVALID_DATA: u8 = 8;
/// The scene's model does not offer the operation.
pub const FFI_SCENE_ERROR_UNSUPPORTED: u8 = 9;
/// A bug: a panic was caught at the boundary.
pub const FFI_SCENE_ERROR_INTERNAL: u8 = 10;

/// The number of a model on the C side.
pub(crate) const fn model_number(model: ObjectModel) -> u8 {
    match model {
        ObjectModel::Ecs => FFI_OBJECT_MODEL_ECS,
        ObjectModel::Oop => FFI_OBJECT_MODEL_OOP,
    }
}

/// The model with this number.
pub(crate) const fn model_from_number(number: u8) -> Option<ObjectModel> {
    match number {
        FFI_OBJECT_MODEL_ECS => Some(ObjectModel::Ecs),
        FFI_OBJECT_MODEL_OOP => Some(ObjectModel::Oop),
        _ => None,
    }
}

/// A scene as C++ holds it: the scene, the registry of its component types and the clock of its updates.
pub struct SceneHandle {
    scene: Box<dyn Scene>,
    registry: TypeRegistry,
    frame: FrameContext,
}

impl SceneHandle {
    /// A handle for a scene made in Rust. `registry` holds every component type C++ may read or write; the same
    /// types have to be registered in `scene`.
    #[must_use]
    pub fn new(scene: Box<dyn Scene>, registry: TypeRegistry) -> Self {
        Self {
            scene,
            registry,
            frame: FrameContext::default(),
        }
    }

    /// Gives the handle to C++, which releases it with [`ffi_scene_destroy`].
    #[must_use]
    pub fn into_raw(self) -> *mut Self {
        Box::into_raw(Box::new(self))
    }

    /// An empty scene of `model` with the standard components.
    fn empty(model: ObjectModel) -> Result<Self, Failure> {
        let scene: Box<dyn Scene> = match model {
            ObjectModel::Ecs => {
                let mut world = World::new();
                register_standard_components(&mut world)?;
                Box::new(world)
            }
            ObjectModel::Oop => {
                let mut scene = OopScene::new();
                register_standard_components(&mut scene)?;
                Box::new(scene)
            }
        };
        let mut registry = TypeRegistry::new();
        registry
            .register::<Transform>()
            .map_err(|error| Failure::new(FFI_SCENE_ERROR_INTERNAL, error.to_string()))?;
        Ok(Self::new(scene, registry))
    }

    /// The key of the registered component type `path`.
    fn key(&self, path: &str) -> Result<TypeKey, Failure> {
        self.registry
            .get_by_path(path)
            .map(|registration| registration.info().key())
            .ok_or_else(|| {
                SceneError::ComponentNotRegistered {
                    type_path: path.to_owned(),
                }
                .into()
            })
    }

    /// Builds a component of the type `path` from JSON text.
    fn component_from_json(
        &self,
        path: &str,
        text: &str,
    ) -> Result<Box<dyn reflection::Reflect>, Failure> {
        // An unknown type is "not registered", not bad data.
        self.key(path)?;
        let value = json::from_str(text, &JsonOptions::default()).map_err(Failure::data)?;
        let options = ReadOptions::default().with_strict(true);
        from_value_dyn_with(&self.registry, path, &value, &options)
            .map(|loaded| loaded.value)
            .map_err(Failure::data)
    }
}

/// Why a call failed.
struct Failure {
    code: u8,
    message: String,
}

impl Failure {
    fn new(code: u8, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn argument(message: impl Into<String>) -> Self {
        Self::new(FFI_SCENE_ERROR_INVALID_ARGUMENT, message)
    }

    fn data(error: impl std::fmt::Display) -> Self {
        Self::new(FFI_SCENE_ERROR_INVALID_DATA, error.to_string())
    }
}

impl From<SceneError> for Failure {
    fn from(error: SceneError) -> Self {
        let code = match &error {
            SceneError::UnknownObject { .. } => FFI_SCENE_ERROR_UNKNOWN_OBJECT,
            SceneError::DuplicateUuid { .. } | SceneError::NilUuid => FFI_SCENE_ERROR_UUID,
            SceneError::HierarchyCycle { .. } => FFI_SCENE_ERROR_HIERARCHY_CYCLE,
            SceneError::ComponentNotRegistered { .. } => FFI_SCENE_ERROR_NOT_REGISTERED,
            SceneError::ComponentExists { .. } => FFI_SCENE_ERROR_COMPONENT_EXISTS,
            SceneError::ComponentMissing { .. } => FFI_SCENE_ERROR_COMPONENT_MISSING,
            SceneError::ComponentBusy { .. } => FFI_SCENE_ERROR_COMPONENT_BUSY,
            SceneError::InvalidComponent { .. } => FFI_SCENE_ERROR_INVALID_DATA,
            SceneError::Unsupported { .. } => FFI_SCENE_ERROR_UNSUPPORTED,
            _ => FFI_SCENE_ERROR_INTERNAL,
        };
        Self::new(code, error.to_string())
    }
}

impl From<SceneDataError> for Failure {
    fn from(error: SceneDataError) -> Self {
        match error {
            SceneDataError::Scene(error) => error.into(),
            other => Self::data(other),
        }
    }
}

thread_local! {
    static LAST_ERROR: RefCell<Option<Failure>> = const { RefCell::new(None) };
}

/// Runs the body of one call: clears the last error, records a failure or a panic.
fn run<T>(body: impl FnOnce() -> Result<T, Failure>) -> Option<T> {
    LAST_ERROR.with(|slot| *slot.borrow_mut() = None);
    let result = catch_unwind(AssertUnwindSafe(body)).unwrap_or_else(|payload| {
        Err(Failure::new(
            FFI_SCENE_ERROR_INTERNAL,
            crate::platform_run::panic_message(payload.as_ref()),
        ))
    });
    match result {
        Ok(value) => Some(value),
        Err(failure) => {
            LAST_ERROR.with(|slot| *slot.borrow_mut() = Some(failure));
            None
        }
    }
}

/// # Safety
/// `scene` is null or a live handle that no other call uses right now.
unsafe fn handle<'a>(scene: *mut SceneHandle) -> Result<&'a mut SceneHandle, Failure> {
    // SAFETY: forwarded from the caller's contract.
    unsafe { scene.as_mut() }.ok_or_else(|| Failure::argument("scene was null"))
}

/// # Safety
/// `ptr` is null or a NUL-terminated string that lives for the call.
unsafe fn text<'a>(ptr: *const c_char, name: &str) -> Result<&'a str, Failure> {
    if ptr.is_null() {
        return Err(Failure::argument(format!("{name} was null")));
    }
    // SAFETY: forwarded from the caller's contract.
    unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .map_err(|_| Failure::argument(format!("{name} was not valid UTF-8")))
}

/// # Safety
/// `ptr` is null or writable.
unsafe fn write<T>(ptr: *mut T, value: T, name: &str) -> Result<(), Failure> {
    if ptr.is_null() {
        return Err(Failure::argument(format!("{name} was null")));
    }
    // SAFETY: non-null, and writable by the caller's contract.
    unsafe { ptr.write(value) };
    Ok(())
}

/// A string for the caller, released with `ffi_free_string`.
fn owned(text: &str) -> Result<*mut c_char, Failure> {
    CString::new(text)
        .map(CString::into_raw)
        .map_err(|_| Failure::data("the text contains a NUL character"))
}

fn pack(id: ObjectId) -> u64 {
    (u64::from(id.generation()) << 32) | u64::from(id.index())
}

fn unpack(id: u64) -> ObjectId {
    ObjectId::new(id as u32, (id >> 32) as u32)
}

fn optional(id: u64) -> Option<ObjectId> {
    (id != FFI_OBJECT_NONE).then(|| unpack(id))
}

/// Writes up to `capacity` ids to `out` and the number there are to `out_count`.
///
/// # Safety
/// `out` is null with `capacity` 0, or writable for `capacity` ids; `out_count` is null or writable.
unsafe fn write_ids(
    ids: &[ObjectId],
    out: *mut u64,
    capacity: usize,
    out_count: *mut usize,
) -> Result<(), Failure> {
    if out.is_null() && capacity != 0 {
        return Err(Failure::argument("out was null"));
    }
    // SAFETY: forwarded from the caller's contract.
    unsafe { write(out_count, ids.len(), "out_count")? };
    for (position, &id) in ids.iter().take(capacity).enumerate() {
        // SAFETY: `position < capacity`, and `out` holds `capacity` ids.
        unsafe { out.add(position).write(pack(id)) };
    }
    Ok(())
}

/// The kind of the last failure on this thread, one of `FFI_SCENE_ERROR_*`.
#[unsafe(no_mangle)]
pub extern "C" fn ffi_scene_last_error_code() -> u8 {
    LAST_ERROR.with(|slot| {
        slot.borrow()
            .as_ref()
            .map_or(FFI_SCENE_ERROR_NONE, |failure| failure.code)
    })
}

/// The last failure on this thread in words, or null if there is none. Free it with `ffi_free_string`.
#[unsafe(no_mangle)]
pub extern "C" fn ffi_scene_last_error_message() -> *mut c_char {
    LAST_ERROR.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|failure| CString::new(failure.message.replace('\0', "\u{FFFD}")).ok())
            .map_or(std::ptr::null_mut(), CString::into_raw)
    })
}

/// A new empty scene of the model `model` (`FFI_OBJECT_MODEL_*`), or null.
#[unsafe(no_mangle)]
pub extern "C" fn ffi_scene_create(model: u8) -> *mut SceneHandle {
    run(|| {
        let model = model_from_number(model)
            .ok_or_else(|| Failure::argument(format!("{model} is not an object model")))?;
        Ok(SceneHandle::empty(model)?.into_raw())
    })
    .unwrap_or(std::ptr::null_mut())
}

/// Releases a scene. Null does nothing.
///
/// # Safety
/// `scene` is null or a handle that was not released yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_destroy(scene: *mut SceneHandle) {
    run(|| {
        if !scene.is_null() {
            // SAFETY: the handle came from `into_raw` and is released once, by the caller's contract.
            drop(unsafe { Box::from_raw(scene) });
        }
        Ok(())
    });
}

/// Writes the model of the scene to `out`.
///
/// # Safety
/// `scene` is a live handle; `out` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_model(scene: *mut SceneHandle, out: *mut u8) -> bool {
    // SAFETY: forwarded from the caller's contract.
    run(|| unsafe { write(out, model_number(handle(scene)?.scene.model()), "out") }).is_some()
}

/// Writes the number of live objects to `out`.
///
/// # Safety
/// `scene` is a live handle; `out` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_object_count(scene: *mut SceneHandle, out: *mut usize) -> bool {
    // SAFETY: forwarded from the caller's contract.
    run(|| unsafe { write(out, handle(scene)?.scene.object_count(), "out") }).is_some()
}

/// Creates an object named `name` under `parent` ([`FFI_OBJECT_NONE`] for a root) and writes its id to `out`.
///
/// # Safety
/// `scene` is a live handle, `name` a string, `out` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_create_object(
    scene: *mut SceneHandle,
    name: *const c_char,
    parent: u64,
    out: *mut u64,
) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let (scene, name) = unsafe { (handle(scene)?, text(name, "name")?) };
        if out.is_null() {
            return Err(Failure::argument("out was null"));
        }
        let mut desc = ObjectDesc::new(name);
        desc.parent = optional(parent);
        let id = scene.scene.create_object(desc)?;
        // SAFETY: checked above, writable by the caller's contract.
        unsafe { write(out, pack(id), "out") }
    })
    .is_some()
}

/// Destroys `object` and its descendants.
///
/// # Safety
/// `scene` is a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_destroy_object(scene: *mut SceneHandle, object: u64) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let scene = unsafe { handle(scene)? };
        Ok(scene.scene.destroy_object(unpack(object))?)
    })
    .is_some()
}

/// Writes the root objects, in order: the first `capacity` of them to `out`, their number to `out_count`. Call with
/// `out` null and `capacity` 0 to get the number.
///
/// # Safety
/// `scene` is a live handle; `out` holds `capacity` ids; `out_count` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_roots(
    scene: *mut SceneHandle,
    out: *mut u64,
    capacity: usize,
    out_count: *mut usize,
) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        unsafe { write_ids(&handle(scene)?.scene.roots(), out, capacity, out_count) }
    })
    .is_some()
}

/// Like [`ffi_scene_roots`], for the children of `object`.
///
/// # Safety
/// As for [`ffi_scene_roots`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_children(
    scene: *mut SceneHandle,
    object: u64,
    out: *mut u64,
    capacity: usize,
    out_count: *mut usize,
) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let scene = unsafe { handle(scene)? };
        let children = scene.scene.children(unpack(object))?;
        // SAFETY: forwarded from the caller's contract.
        unsafe { write_ids(&children, out, capacity, out_count) }
    })
    .is_some()
}

/// Writes the parent of `object` to `out`, [`FFI_OBJECT_NONE`] for a root.
///
/// # Safety
/// `scene` is a live handle; `out` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_parent(
    scene: *mut SceneHandle,
    object: u64,
    out: *mut u64,
) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let scene = unsafe { handle(scene)? };
        let parent = scene.scene.parent(unpack(object))?;
        // SAFETY: forwarded from the caller's contract.
        unsafe { write(out, parent.map_or(FFI_OBJECT_NONE, pack), "out") }
    })
    .is_some()
}

/// Moves `object` under `parent`, or makes it a root with [`FFI_OBJECT_NONE`].
///
/// # Safety
/// `scene` is a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_set_parent(
    scene: *mut SceneHandle,
    object: u64,
    parent: u64,
) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let scene = unsafe { handle(scene)? };
        Ok(scene.scene.set_parent(unpack(object), optional(parent))?)
    })
    .is_some()
}

/// The name of `object`, or null. Free it with `ffi_free_string`.
///
/// # Safety
/// `scene` is a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_name(scene: *mut SceneHandle, object: u64) -> *mut c_char {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let scene = unsafe { handle(scene)? };
        owned(scene.scene.name(unpack(object))?)
    })
    .unwrap_or(std::ptr::null_mut())
}

/// Renames `object`.
///
/// # Safety
/// `scene` is a live handle, `name` a string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_set_name(
    scene: *mut SceneHandle,
    object: u64,
    name: *const c_char,
) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let (scene, name) = unsafe { (handle(scene)?, text(name, "name")?) };
        Ok(scene.scene.set_name(unpack(object), name)?)
    })
    .is_some()
}

/// Writes whether `object` itself is enabled to `out`.
///
/// # Safety
/// `scene` is a live handle; `out` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_is_enabled(
    scene: *mut SceneHandle,
    object: u64,
    out: *mut bool,
) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let scene = unsafe { handle(scene)? };
        let enabled = scene.scene.is_enabled(unpack(object))?;
        // SAFETY: forwarded from the caller's contract.
        unsafe { write(out, enabled, "out") }
    })
    .is_some()
}

/// Writes whether `object` and all its ancestors are enabled to `out`.
///
/// # Safety
/// `scene` is a live handle; `out` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_is_active(
    scene: *mut SceneHandle,
    object: u64,
    out: *mut bool,
) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let scene = unsafe { handle(scene)? };
        let active = scene.scene.is_active(unpack(object))?;
        // SAFETY: forwarded from the caller's contract.
        unsafe { write(out, active, "out") }
    })
    .is_some()
}

/// Switches `object` on or off.
///
/// # Safety
/// `scene` is a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_set_enabled(
    scene: *mut SceneHandle,
    object: u64,
    enabled: bool,
) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let scene = unsafe { handle(scene)? };
        Ok(scene.scene.set_enabled(unpack(object), enabled)?)
    })
    .is_some()
}

/// The persistent id of `object` as text, or null. Free it with `ffi_free_string`.
///
/// # Safety
/// `scene` is a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_uuid(scene: *mut SceneHandle, object: u64) -> *mut c_char {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let scene = unsafe { handle(scene)? };
        owned(&scene.scene.uuid(unpack(object))?.to_string())
    })
    .unwrap_or(std::ptr::null_mut())
}

/// Writes the object with the persistent id `uuid` to `out`, [`FFI_OBJECT_NONE`] if there is none.
///
/// # Safety
/// `scene` is a live handle, `uuid` a string, `out` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_find_by_uuid(
    scene: *mut SceneHandle,
    uuid: *const c_char,
    out: *mut u64,
) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let (scene, uuid) = unsafe { (handle(scene)?, text(uuid, "uuid")?) };
        let uuid = ccore::__private::Uuid::parse_str(uuid)
            .map(ObjectUuid::from_uuid)
            .map_err(|_| Failure::argument(format!("`{uuid}` is not a uuid")))?;
        let found = scene.scene.find_by_uuid(uuid);
        // SAFETY: forwarded from the caller's contract.
        unsafe { write(out, found.map_or(FFI_OBJECT_NONE, pack), "out") }
    })
    .is_some()
}

/// The type paths of the components of `object`, one per line (empty text for none), or null. An OOP scene lists
/// them in the order they run, an ECS scene sorted by path. Free it with `ffi_free_string`.
///
/// # Safety
/// `scene` is a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_component_types(
    scene: *mut SceneHandle,
    object: u64,
) -> *mut c_char {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let scene = unsafe { handle(scene)? };
        let keys = scene.scene.component_types(unpack(object))?;
        let mut paths: Vec<&str> = keys.iter().map(|key| key.path()).collect();
        if !scene.scene.keeps_component_order() {
            paths.sort_unstable();
        }
        owned(&paths.join("\n"))
    })
    .unwrap_or(std::ptr::null_mut())
}

/// The component of the type `type_path` as JSON text, or null. Free it with `ffi_free_string`.
///
/// # Safety
/// `scene` is a live handle, `type_path` a string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_component_get(
    scene: *mut SceneHandle,
    object: u64,
    type_path: *const c_char,
) -> *mut c_char {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let (scene, path) = unsafe { (handle(scene)?, text(type_path, "type_path")?) };
        let component = scene.scene.component(unpack(object), scene.key(path)?)?;
        let value = to_value(&scene.registry, component).map_err(Failure::data)?;
        let text = json::to_string(&value, &JsonOptions::default()).map_err(Failure::data)?;
        owned(&text)
    })
    .unwrap_or(std::ptr::null_mut())
}

/// Adds a component of the type `type_path`, read from `json`.
///
/// # Safety
/// `scene` is a live handle, `type_path` and `json` strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_component_add(
    scene: *mut SceneHandle,
    object: u64,
    type_path: *const c_char,
    json: *const c_char,
) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let (scene, path, json) = unsafe {
            (
                handle(scene)?,
                text(type_path, "type_path")?,
                text(json, "json")?,
            )
        };
        let value = scene.component_from_json(path, json)?;
        Ok(scene.scene.add_component(unpack(object), value)?)
    })
    .is_some()
}

/// Replaces the value of the component of the type `type_path`, which the object must have.
///
/// # Safety
/// `scene` is a live handle, `type_path` and `json` strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_component_set(
    scene: *mut SceneHandle,
    object: u64,
    type_path: *const c_char,
    json: *const c_char,
) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let (scene, path, json) = unsafe {
            (
                handle(scene)?,
                text(type_path, "type_path")?,
                text(json, "json")?,
            )
        };
        let object = unpack(object);
        let key = scene.key(path)?;
        // Read the new value first: bad data changes nothing, not even the change detection of the ECS.
        let value = scene.component_from_json(path, json)?;
        scene
            .scene
            .component_mut(object, key)?
            .set(value)
            .map_err(Failure::data)
    })
    .is_some()
}

/// Removes the component of the type `type_path`.
///
/// # Safety
/// `scene` is a live handle, `type_path` a string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_component_remove(
    scene: *mut SceneHandle,
    object: u64,
    type_path: *const c_char,
) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let (scene, path) = unsafe { (handle(scene)?, text(type_path, "type_path")?) };
        let key = scene.key(path)?;
        Ok(scene.scene.remove_component(unpack(object), key)?)
    })
    .is_some()
}

/// Runs one update, `delta_seconds` (finite, not negative) after the previous one.
///
/// # Safety
/// `scene` is a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_update(scene: *mut SceneHandle, delta_seconds: f32) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let scene = unsafe { handle(scene)? };
        if !delta_seconds.is_finite() || delta_seconds < 0.0 {
            return Err(Failure::argument(
                "delta_seconds must be finite and not negative",
            ));
        }
        let frame = FrameContext::new(
            scene.frame.frame,
            delta_seconds,
            scene.frame.elapsed_seconds + f64::from(delta_seconds),
        );
        // The next update gets the next frame number; its time is added then.
        scene.frame = frame.next(0.0);
        Ok(scene.scene.update(&frame)?)
    })
    .is_some()
}

/// The whole scene as a `coreverse-scene` JSON document, or null. Free it with `ffi_free_string`.
///
/// # Safety
/// `scene` is a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_save_json(scene: *mut SceneHandle) -> *mut c_char {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let scene = unsafe { handle(scene)? };
        let data = capture(&*scene.scene, &scene.registry)?;
        owned(&data.to_json_string()?)
    })
    .unwrap_or(std::ptr::null_mut())
}

/// Adds the objects of a `coreverse-scene` JSON document to the scene. The document may come from either model.
/// All of it is loaded or nothing.
///
/// # Safety
/// `scene` is a live handle, `json` a string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ffi_scene_load_json(scene: *mut SceneHandle, json: *const c_char) -> bool {
    run(|| {
        // SAFETY: forwarded from the caller's contract.
        let (scene, json) = unsafe { (handle(scene)?, text(json, "json")?) };
        let data = SceneData::from_json_str(json)?;
        apply(&mut *scene.scene, &data, &scene.registry)?;
        Ok(())
    })
    .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRANSFORM: &CStr = c"object_system::Transform";

    /// # Safety
    /// `text` is null or a string this crate allocated.
    unsafe fn take(text: *mut c_char) -> Option<String> {
        if text.is_null() {
            return None;
        }
        // SAFETY: by the contract above.
        let copy = unsafe { CStr::from_ptr(text) }.to_str().unwrap().to_owned();
        // SAFETY: by the contract above, freed once.
        unsafe { crate::ffi_free_string(text) };
        Some(copy)
    }

    #[test]
    fn both_models_read_and_change_hierarchy_and_components() {
        for model in [FFI_OBJECT_MODEL_ECS, FFI_OBJECT_MODEL_OOP] {
            let scene = ffi_scene_create(model);
            assert!(!scene.is_null());
            // SAFETY: `scene` is live until the end, every pointer is a valid local or literal.
            unsafe {
                let (mut root, mut child, mut found) = (0, 0, 0);
                assert!(ffi_scene_create_object(
                    scene,
                    c"root".as_ptr(),
                    FFI_OBJECT_NONE,
                    &raw mut root
                ));
                assert!(ffi_scene_create_object(
                    scene,
                    c"child".as_ptr(),
                    root,
                    &raw mut child
                ));

                let (mut ids, mut count) = ([0_u64; 2], 0);
                assert!(ffi_scene_children(
                    scene,
                    root,
                    ids.as_mut_ptr(),
                    2,
                    &raw mut count
                ));
                assert_eq!((count, ids[0]), (1, child));
                assert!(ffi_scene_parent(scene, child, &raw mut found));
                assert_eq!(found, root);
                assert!(!ffi_scene_set_parent(scene, root, child));
                assert_eq!(ffi_scene_last_error_code(), FFI_SCENE_ERROR_HIERARCHY_CYCLE);

                let uuid = take(ffi_scene_uuid(scene, child)).unwrap();
                let uuid = CString::new(uuid).unwrap();
                assert!(ffi_scene_find_by_uuid(scene, uuid.as_ptr(), &raw mut found));
                assert_eq!(found, child);

                let json = c"{\"translation\": {\"x\": 1.0, \"y\": 2.0, \"z\": 3.0}, \"rotation\": {\"x\": 0.0, \"y\": 0.0, \"z\": 0.0, \"w\": 1.0}, \"scale\": {\"x\": 1.0, \"y\": 1.0, \"z\": 1.0}}";
                let default = serialization::to_value(
                    &SceneHandle::empty(ObjectModel::Ecs).ok().unwrap().registry,
                    &Transform::default(),
                )
                .unwrap();
                let default =
                    CString::new(json::to_string(&default, &JsonOptions::default()).unwrap())
                        .unwrap();
                assert!(ffi_scene_component_add(
                    scene,
                    child,
                    TRANSFORM.as_ptr(),
                    default.as_ptr()
                ));
                assert!(
                    ffi_scene_component_set(scene, child, TRANSFORM.as_ptr(), json.as_ptr()),
                    "{:?}",
                    take(ffi_scene_last_error_message())
                );
                let read = take(ffi_scene_component_get(scene, child, TRANSFORM.as_ptr())).unwrap();
                assert!(read.contains("2.0"), "{read}");
                assert!(!ffi_scene_component_set(
                    scene,
                    child,
                    TRANSFORM.as_ptr(),
                    c"{\"nope\": 1}".as_ptr()
                ));
                assert_eq!(ffi_scene_last_error_code(), FFI_SCENE_ERROR_INVALID_DATA);
                assert_eq!(
                    take(ffi_scene_component_get(scene, child, TRANSFORM.as_ptr())),
                    Some(read)
                );
                assert_eq!(
                    take(ffi_scene_component_types(scene, child)).as_deref(),
                    Some("object_system::Transform")
                );

                assert!(ffi_scene_update(scene, 0.016));

                // The document loads into a scene of the other model.
                let saved = CString::new(take(ffi_scene_save_json(scene)).unwrap()).unwrap();
                let other = ffi_scene_create(1 - model);
                assert!(ffi_scene_load_json(other, saved.as_ptr()));
                assert!(ffi_scene_object_count(other, &raw mut count));
                assert_eq!(count, 2);
                ffi_scene_destroy(other);

                assert!(ffi_scene_component_remove(scene, child, TRANSFORM.as_ptr()));
                assert!(ffi_scene_destroy_object(scene, root));
                assert!(take(ffi_scene_name(scene, child)).is_none());
                assert_eq!(ffi_scene_last_error_code(), FFI_SCENE_ERROR_UNKNOWN_OBJECT);
                ffi_scene_destroy(scene);
            }
        }
    }

    #[test]
    fn bad_arguments_are_refused() {
        assert!(ffi_scene_create(7).is_null());
        assert_eq!(
            ffi_scene_last_error_code(),
            FFI_SCENE_ERROR_INVALID_ARGUMENT
        );
        let mut count = 0;
        // SAFETY: null is refused before it is used.
        unsafe {
            assert!(!ffi_scene_object_count(
                std::ptr::null_mut(),
                &raw mut count
            ));
            ffi_scene_destroy(std::ptr::null_mut());
        }
    }
}
