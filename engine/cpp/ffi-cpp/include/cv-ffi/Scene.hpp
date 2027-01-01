#ifndef COREVERSE_FFI_CPP_CV_FFI_SCENE_HPP
#define COREVERSE_FFI_CPP_CV_FFI_SCENE_HPP

#include <cstddef>
#include <cstdint>
#include <expected>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

/// The Rust handle (`ffi.h`); opaque to users of this library.
struct SceneHandle;

/// C++ wrapper over the `ffi_scene_*` functions (engine/rust/crates/ffi/src/scene.rs): one API for the scenes of
/// ECS and OOP projects. See docs/src/ffi.md.
///
/// A function that can fail returns `std::expected<T, Error>`. A refused operation changes nothing. Text is UTF-8;
/// an argument with a NUL in it is refused. A `Scene` is not thread safe: one thread at a time.
namespace cv_ffi::scene {

/// How a project organises its world. Mirrors `FFI_OBJECT_MODEL_*`.
enum class ObjectModel : std::uint8_t {
    Ecs = 0,
    Oop = 1,
};

/// The kind of a failure. Mirrors `FFI_SCENE_ERROR_*`.
enum class ErrorKind : std::uint8_t {
    InvalidArgument = 0,
    UnknownObject = 1,
    Uuid = 2,
    HierarchyCycle = 3,
    NotRegistered = 4,
    ComponentExists = 5,
    ComponentMissing = 6,
    ComponentBusy = 7,
    InvalidData = 8,
    Unsupported = 9,
    Internal = 10,
    Unknown = 255,
};

/// Why a call failed.
struct Error {
    ErrorKind kind = ErrorKind::Unknown;
    std::string message;
};

template <typename T> using Result = std::expected<T, Error>;

/// An object of one scene. Comparable; the value means nothing outside that scene.
struct ObjectId {
    std::uint64_t value = 0;

    [[nodiscard]] friend constexpr bool operator==(ObjectId, ObjectId) noexcept = default;
};

/// A scene, owned. Move-only; releases the Rust scene when destroyed. Every member except the destructor, the
/// assignment and `IsValid()` fails with `InvalidArgument` on a moved-from scene.
class Scene
{
public:
    /// An empty scene of `model` that knows the standard components (`object_system::Transform`).
    [[nodiscard]] static Result<Scene> Create(ObjectModel model);

    /// Takes ownership of a handle made in Rust (`SceneHandle::into_raw`), with the game's own component types.
    [[nodiscard]] static Scene Adopt(::SceneHandle* handle) noexcept;

    [[nodiscard]] bool IsValid() const noexcept;

    [[nodiscard]] Result<ObjectModel> Model() const;
    [[nodiscard]] Result<std::size_t> ObjectCount() const;

    // -- hierarchy ----------------------------------------------------------------------------------------
    /// `parent` unset makes a root.
    [[nodiscard]] Result<ObjectId> CreateObject(std::string_view name, std::optional<ObjectId> parent = std::nullopt);
    /// Destroys the object and its descendants.
    [[nodiscard]] Result<void> DestroyObject(ObjectId object);
    [[nodiscard]] Result<std::vector<ObjectId>> Roots() const;
    [[nodiscard]] Result<std::vector<ObjectId>> Children(ObjectId object) const;
    /// Unset for a root.
    [[nodiscard]] Result<std::optional<ObjectId>> Parent(ObjectId object) const;
    [[nodiscard]] Result<void> SetParent(ObjectId object, std::optional<ObjectId> parent);

    // -- objects ------------------------------------------------------------------------------------------
    [[nodiscard]] Result<std::string> Name(ObjectId object) const;
    [[nodiscard]] Result<void> SetName(ObjectId object, std::string_view name);
    /// The object's own flag.
    [[nodiscard]] Result<bool> IsEnabled(ObjectId object) const;
    /// The object and all its ancestors are enabled.
    [[nodiscard]] Result<bool> IsActive(ObjectId object) const;
    [[nodiscard]] Result<void> SetEnabled(ObjectId object, bool enabled);
    /// The persistent id, as text.
    [[nodiscard]] Result<std::string> Uuid(ObjectId object) const;
    /// Unset if no object has this persistent id.
    [[nodiscard]] Result<std::optional<ObjectId>> FindByUuid(std::string_view uuid) const;

    // -- components ---------------------------------------------------------------------------------------
    /// Type paths, in run order for OOP and sorted for ECS.
    [[nodiscard]] Result<std::vector<std::string>> ComponentTypes(ObjectId object) const;
    /// The component as JSON.
    [[nodiscard]] Result<std::string> GetComponent(ObjectId object, std::string_view typePath) const;
    [[nodiscard]] Result<void> AddComponent(ObjectId object, std::string_view typePath, std::string_view json);
    /// Replaces the whole value of a component the object has.
    [[nodiscard]] Result<void> SetComponent(ObjectId object, std::string_view typePath, std::string_view json);
    [[nodiscard]] Result<void> RemoveComponent(ObjectId object, std::string_view typePath);

    // -- the whole scene ----------------------------------------------------------------------------------
    [[nodiscard]] Result<void> Update(float deltaSeconds);
    [[nodiscard]] Result<std::string> SaveJson() const;
    /// Adds the objects of the document; it may come from either model. All or nothing.
    [[nodiscard]] Result<void> LoadJson(std::string_view json);

private:
    struct Destroy {
        void operator()(::SceneHandle* handle) const noexcept;
    };

    explicit Scene(::SceneHandle* handle) noexcept : m_handle(handle) {}

    std::unique_ptr<::SceneHandle, Destroy> m_handle;
};

} // namespace cv_ffi::scene

#endif // COREVERSE_FFI_CPP_CV_FFI_SCENE_HPP
