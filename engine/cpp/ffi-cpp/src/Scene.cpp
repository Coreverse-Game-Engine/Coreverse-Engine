#include "cv-ffi/Scene.hpp"

#include <utility>

#include "ffi.h"

namespace cv_ffi::scene {

namespace {

static_assert(static_cast<std::uint8_t>(ObjectModel::Ecs) == FFI_OBJECT_MODEL_ECS);
static_assert(static_cast<std::uint8_t>(ObjectModel::Oop) == FFI_OBJECT_MODEL_OOP);
static_assert(static_cast<std::uint8_t>(ErrorKind::InvalidArgument) == FFI_SCENE_ERROR_INVALID_ARGUMENT);
static_assert(static_cast<std::uint8_t>(ErrorKind::UnknownObject) == FFI_SCENE_ERROR_UNKNOWN_OBJECT);
static_assert(static_cast<std::uint8_t>(ErrorKind::Uuid) == FFI_SCENE_ERROR_UUID);
static_assert(static_cast<std::uint8_t>(ErrorKind::HierarchyCycle) == FFI_SCENE_ERROR_HIERARCHY_CYCLE);
static_assert(static_cast<std::uint8_t>(ErrorKind::NotRegistered) == FFI_SCENE_ERROR_NOT_REGISTERED);
static_assert(static_cast<std::uint8_t>(ErrorKind::ComponentExists) == FFI_SCENE_ERROR_COMPONENT_EXISTS);
static_assert(static_cast<std::uint8_t>(ErrorKind::ComponentMissing) == FFI_SCENE_ERROR_COMPONENT_MISSING);
static_assert(static_cast<std::uint8_t>(ErrorKind::ComponentBusy) == FFI_SCENE_ERROR_COMPONENT_BUSY);
static_assert(static_cast<std::uint8_t>(ErrorKind::InvalidData) == FFI_SCENE_ERROR_INVALID_DATA);
static_assert(static_cast<std::uint8_t>(ErrorKind::Unsupported) == FFI_SCENE_ERROR_UNSUPPORTED);
static_assert(static_cast<std::uint8_t>(ErrorKind::Internal) == FFI_SCENE_ERROR_INTERNAL);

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

/// The error of the call that just failed on this thread.
std::unexpected<Error> LastError()
{
    const std::uint8_t code = ffi_scene_last_error_code();
    const ErrorKind kind = code <= FFI_SCENE_ERROR_INTERNAL ? static_cast<ErrorKind>(code) : ErrorKind::Unknown;
    return std::unexpected(Error{.kind = kind, .message = TakeString(ffi_scene_last_error_message())});
}

Result<void> Check(bool succeeded)
{
    if (!succeeded) {
        return LastError();
    }
    return {};
}

template <typename T> Result<T> Check(bool succeeded, T value)
{
    if (!succeeded) {
        return LastError();
    }
    return value;
}

Result<std::string> CheckString(char* rustString)
{
    if (rustString == nullptr) {
        return LastError();
    }
    return TakeString(rustString);
}

/// A copy of `text` that ends in a NUL; a NUL inside would cut it short and is refused.
Result<std::string> CString(std::string_view text)
{
    if (text.contains('\0')) {
        return std::unexpected(Error{.kind = ErrorKind::InvalidArgument, .message = "an argument contains a NUL"});
    }
    return std::string(text);
}

std::uint64_t ToRaw(std::optional<ObjectId> object) noexcept
{
    return object ? object->value : FFI_OBJECT_NONE;
}

std::optional<ObjectId> FromRaw(std::uint64_t value) noexcept
{
    if (value == FFI_OBJECT_NONE) {
        return std::nullopt;
    }
    return ObjectId{value};
}

/// Runs the two-call pattern of `ffi_scene_roots` / `ffi_scene_children`.
template <typename Call> Result<std::vector<ObjectId>> ReadIds(Call call)
{
    std::size_t count = 0;
    if (!call(nullptr, std::size_t{0}, &count)) {
        return LastError();
    }
    std::vector<std::uint64_t> raw(count);
    if (!call(raw.data(), raw.size(), &count)) {
        return LastError();
    }
    std::vector<ObjectId> ids;
    ids.reserve(raw.size());
    for (const std::uint64_t value : raw) {
        ids.push_back(ObjectId{value});
    }
    return ids;
}

} // namespace

void Scene::Destroy::operator()(::SceneHandle* handle) const noexcept
{
    ffi_scene_destroy(handle);
}

Result<Scene> Scene::Create(ObjectModel model)
{
    ::SceneHandle* handle = ffi_scene_create(static_cast<std::uint8_t>(model));
    if (handle == nullptr) {
        return LastError();
    }
    return Scene(handle);
}

Scene Scene::Adopt(::SceneHandle* handle) noexcept
{
    return Scene(handle);
}

bool Scene::IsValid() const noexcept
{
    return m_handle != nullptr;
}

Result<ObjectModel> Scene::Model() const
{
    std::uint8_t model = 0;
    const bool succeeded = ffi_scene_model(m_handle.get(), &model);
    return Check(succeeded, static_cast<ObjectModel>(model));
}

Result<std::size_t> Scene::ObjectCount() const
{
    std::size_t count = 0;
    const bool succeeded = ffi_scene_object_count(m_handle.get(), &count);
    return Check(succeeded, count);
}

Result<ObjectId> Scene::CreateObject(std::string_view name, std::optional<ObjectId> parent)
{
    const auto text = CString(name);
    if (!text) {
        return std::unexpected(text.error());
    }
    std::uint64_t id = 0;
    const bool succeeded = ffi_scene_create_object(m_handle.get(), text->c_str(), ToRaw(parent), &id);
    return Check(succeeded, ObjectId{id});
}

Result<void> Scene::DestroyObject(ObjectId object)
{
    return Check(ffi_scene_destroy_object(m_handle.get(), object.value));
}

Result<std::vector<ObjectId>> Scene::Roots() const
{
    return ReadIds([this](std::uint64_t* out, std::size_t capacity, std::size_t* count) {
        return ffi_scene_roots(m_handle.get(), out, capacity, count);
    });
}

Result<std::vector<ObjectId>> Scene::Children(ObjectId object) const
{
    return ReadIds([this, object](std::uint64_t* out, std::size_t capacity, std::size_t* count) {
        return ffi_scene_children(m_handle.get(), object.value, out, capacity, count);
    });
}

Result<std::optional<ObjectId>> Scene::Parent(ObjectId object) const
{
    std::uint64_t parent = FFI_OBJECT_NONE;
    const bool succeeded = ffi_scene_parent(m_handle.get(), object.value, &parent);
    return Check(succeeded, FromRaw(parent));
}

Result<void> Scene::SetParent(ObjectId object, std::optional<ObjectId> parent)
{
    return Check(ffi_scene_set_parent(m_handle.get(), object.value, ToRaw(parent)));
}

Result<std::string> Scene::Name(ObjectId object) const
{
    return CheckString(ffi_scene_name(m_handle.get(), object.value));
}

Result<void> Scene::SetName(ObjectId object, std::string_view name)
{
    const auto text = CString(name);
    if (!text) {
        return std::unexpected(text.error());
    }
    return Check(ffi_scene_set_name(m_handle.get(), object.value, text->c_str()));
}

Result<bool> Scene::IsEnabled(ObjectId object) const
{
    bool enabled = false;
    const bool succeeded = ffi_scene_is_enabled(m_handle.get(), object.value, &enabled);
    return Check(succeeded, enabled);
}

Result<bool> Scene::IsActive(ObjectId object) const
{
    bool active = false;
    const bool succeeded = ffi_scene_is_active(m_handle.get(), object.value, &active);
    return Check(succeeded, active);
}

Result<void> Scene::SetEnabled(ObjectId object, bool enabled)
{
    return Check(ffi_scene_set_enabled(m_handle.get(), object.value, enabled));
}

Result<std::string> Scene::Uuid(ObjectId object) const
{
    return CheckString(ffi_scene_uuid(m_handle.get(), object.value));
}

Result<std::optional<ObjectId>> Scene::FindByUuid(std::string_view uuid) const
{
    const auto text = CString(uuid);
    if (!text) {
        return std::unexpected(text.error());
    }
    std::uint64_t found = FFI_OBJECT_NONE;
    const bool succeeded = ffi_scene_find_by_uuid(m_handle.get(), text->c_str(), &found);
    return Check(succeeded, FromRaw(found));
}

Result<std::vector<std::string>> Scene::ComponentTypes(ObjectId object) const
{
    const auto lines = CheckString(ffi_scene_component_types(m_handle.get(), object.value));
    if (!lines) {
        return std::unexpected(lines.error());
    }
    std::vector<std::string> types;
    std::string_view rest = *lines;
    while (!rest.empty()) {
        const std::size_t end = rest.find('\n');
        types.emplace_back(rest.substr(0, end));
        rest = end == std::string_view::npos ? std::string_view{} : rest.substr(end + 1);
    }
    return types;
}

Result<std::string> Scene::GetComponent(ObjectId object, std::string_view typePath) const
{
    const auto path = CString(typePath);
    if (!path) {
        return std::unexpected(path.error());
    }
    return CheckString(ffi_scene_component_get(m_handle.get(), object.value, path->c_str()));
}

Result<void> Scene::AddComponent(ObjectId object, std::string_view typePath, std::string_view json)
{
    const auto path = CString(typePath);
    const auto value = CString(json);
    if (!path || !value) {
        return std::unexpected(!path ? path.error() : value.error());
    }
    return Check(ffi_scene_component_add(m_handle.get(), object.value, path->c_str(), value->c_str()));
}

Result<void> Scene::SetComponent(ObjectId object, std::string_view typePath, std::string_view json)
{
    const auto path = CString(typePath);
    const auto value = CString(json);
    if (!path || !value) {
        return std::unexpected(!path ? path.error() : value.error());
    }
    return Check(ffi_scene_component_set(m_handle.get(), object.value, path->c_str(), value->c_str()));
}

Result<void> Scene::RemoveComponent(ObjectId object, std::string_view typePath)
{
    const auto path = CString(typePath);
    if (!path) {
        return std::unexpected(path.error());
    }
    return Check(ffi_scene_component_remove(m_handle.get(), object.value, path->c_str()));
}

Result<void> Scene::Update(float deltaSeconds)
{
    return Check(ffi_scene_update(m_handle.get(), deltaSeconds));
}

Result<std::string> Scene::SaveJson() const
{
    return CheckString(ffi_scene_save_json(m_handle.get()));
}

Result<void> Scene::LoadJson(std::string_view json)
{
    const auto text = CString(json);
    if (!text) {
        return std::unexpected(text.error());
    }
    return Check(ffi_scene_load_json(m_handle.get(), text->c_str()));
}

} // namespace cv_ffi::scene
