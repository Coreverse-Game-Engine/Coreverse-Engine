#ifndef COREVERSE_RENDERER_JSON_HPP
#define COREVERSE_RENDERER_JSON_HPP

#include <cstddef>
#include <cstdint>
#include <expected>
#include <string>
#include <string_view>
#include <vector>

/// A small JSON reader, private to the renderer. It exists for one job - reading Slang's
/// reflection output - so it favours being short and strict over being fast or complete: no
/// comments, no trailing commas, a nesting limit, and numbers are plain doubles. Keeping it here
/// avoids a vcpkg dependency for something the renderer needs in one place.
namespace renderer::json {

enum class Kind {
    Null,
    Bool,
    Number,
    String,
    Array,
    Object,
};

/// One JSON value. Members are public data; the accessors are conveniences for the common
/// "look something up without caring whether it is there" pattern.
struct Member;

struct Value {
    Kind kind = Kind::Null;
    bool boolean = false;
    double number = 0.0;
    std::string string;
    std::vector<Value> array;
    std::vector<Member> object;

    [[nodiscard]] bool IsObject() const noexcept
    {
        return kind == Kind::Object;
    }
    [[nodiscard]] bool IsArray() const noexcept
    {
        return kind == Kind::Array;
    }
    [[nodiscard]] bool IsString() const noexcept
    {
        return kind == Kind::String;
    }
    [[nodiscard]] bool IsNumber() const noexcept
    {
        return kind == Kind::Number;
    }

    /// The member `key` of an object, or nullptr (also for a non-object).
    [[nodiscard]] const Value* Find(std::string_view key) const noexcept;

    /// The string value, or `fallback` if this is not a string.
    [[nodiscard]] std::string_view StringOr(std::string_view fallback = {}) const noexcept;

    /// The number as an unsigned integer, or `fallback` if this is not a non-negative number that fits.
    [[nodiscard]] std::uint32_t Uint32Or(std::uint32_t fallback) const noexcept;
};

/// One "name": value member of an object.
struct Member {
    std::string name;
    Value value;
};

/// Parses a complete JSON document. The error string names the byte offset of the problem.
[[nodiscard]] std::expected<Value, std::string> Parse(std::string_view text);

} // namespace renderer::json

#endif // COREVERSE_RENDERER_JSON_HPP
