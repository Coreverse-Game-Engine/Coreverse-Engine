#include "Json.hpp"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <limits>

namespace renderer::json {

namespace {

/// Deep enough for Slang's reflection (about a dozen levels), shallow enough that hostile input
/// cannot overflow the stack through recursion.
constexpr int kMaxDepth = 64;

class Parser
{
public:
    explicit Parser(std::string_view text) noexcept : m_text(text) {}

    std::expected<Value, std::string> ParseDocument()
    {
        SkipSpace();
        Value value;
        if (!ParseValue(value, 0)) {
            return std::unexpected(std::move(m_error));
        }
        SkipSpace();
        if (m_pos != m_text.size()) {
            Fail("unexpected data after the JSON document");
            return std::unexpected(std::move(m_error));
        }
        return value;
    }

private:
    bool Fail(std::string message)
    {
        if (m_error.empty()) {
            m_error = std::move(message) + " (at byte " + std::to_string(m_pos) + ")";
        }
        return false;
    }

    void SkipSpace() noexcept
    {
        while (m_pos < m_text.size()) {
            const char c = m_text[m_pos];
            if (c != ' ' && c != '\t' && c != '\n' && c != '\r') {
                break;
            }
            ++m_pos;
        }
    }

    bool Consume(char expected)
    {
        if (m_pos < m_text.size() && m_text[m_pos] == expected) {
            ++m_pos;
            return true;
        }
        return false;
    }

    bool ConsumeWord(std::string_view word)
    {
        if (m_text.substr(m_pos, word.size()) == word) {
            m_pos += word.size();
            return true;
        }
        return false;
    }

    bool ParseValue(Value& out, int depth)
    {
        if (depth > kMaxDepth) {
            return Fail("JSON nested too deeply");
        }
        if (m_pos >= m_text.size()) {
            return Fail("unexpected end of JSON");
        }
        switch (m_text[m_pos]) {
            case '{':
                return ParseObject(out, depth);
            case '[':
                return ParseArray(out, depth);
            case '"':
                out.kind = Kind::String;
                return ParseString(out.string);
            case 't':
                out.kind = Kind::Bool;
                out.boolean = true;
                return ConsumeWord("true") || Fail("invalid literal");
            case 'f':
                out.kind = Kind::Bool;
                out.boolean = false;
                return ConsumeWord("false") || Fail("invalid literal");
            case 'n':
                out.kind = Kind::Null;
                return ConsumeWord("null") || Fail("invalid literal");
            default:
                return ParseNumber(out);
        }
    }

    bool ParseObject(Value& out, int depth)
    {
        out.kind = Kind::Object;
        ++m_pos; // '{'
        SkipSpace();
        if (Consume('}')) {
            return true;
        }
        while (true) {
            SkipSpace();
            std::string key;
            if (m_pos >= m_text.size() || m_text[m_pos] != '"') {
                return Fail("expected a string key");
            }
            if (!ParseString(key)) {
                return false;
            }
            SkipSpace();
            if (!Consume(':')) {
                return Fail("expected ':' after an object key");
            }
            SkipSpace();
            Value member;
            if (!ParseValue(member, depth + 1)) {
                return false;
            }
            out.object.emplace_back(std::move(key), std::move(member));
            SkipSpace();
            if (Consume(',')) {
                continue;
            }
            if (Consume('}')) {
                return true;
            }
            return Fail("expected ',' or '}' in an object");
        }
    }

    bool ParseArray(Value& out, int depth)
    {
        out.kind = Kind::Array;
        ++m_pos; // '['
        SkipSpace();
        if (Consume(']')) {
            return true;
        }
        while (true) {
            SkipSpace();
            Value element;
            if (!ParseValue(element, depth + 1)) {
                return false;
            }
            out.array.push_back(std::move(element));
            SkipSpace();
            if (Consume(',')) {
                continue;
            }
            if (Consume(']')) {
                return true;
            }
            return Fail("expected ',' or ']' in an array");
        }
    }

    bool ParseHex4(std::uint32_t& out)
    {
        if (m_pos + 4 > m_text.size()) {
            return Fail("truncated \\u escape");
        }
        out = 0;
        for (int i = 0; i < 4; ++i) {
            const char c = m_text[m_pos++];
            std::uint32_t digit = 0;
            if (c >= '0' && c <= '9') {
                digit = static_cast<std::uint32_t>(c - '0');
            } else if (c >= 'a' && c <= 'f') {
                digit = static_cast<std::uint32_t>(c - 'a') + 10U;
            } else if (c >= 'A' && c <= 'F') {
                digit = static_cast<std::uint32_t>(c - 'A') + 10U;
            } else {
                return Fail("invalid \\u escape");
            }
            out = (out << 4) | digit;
        }
        return true;
    }

    static void AppendUtf8(std::string& out, std::uint32_t codePoint)
    {
        if (codePoint < 0x80) {
            out.push_back(static_cast<char>(codePoint));
        } else if (codePoint < 0x800) {
            out.push_back(static_cast<char>(0xC0 | (codePoint >> 6)));
            out.push_back(static_cast<char>(0x80 | (codePoint & 0x3F)));
        } else if (codePoint < 0x10000) {
            out.push_back(static_cast<char>(0xE0 | (codePoint >> 12)));
            out.push_back(static_cast<char>(0x80 | ((codePoint >> 6) & 0x3F)));
            out.push_back(static_cast<char>(0x80 | (codePoint & 0x3F)));
        } else {
            out.push_back(static_cast<char>(0xF0 | (codePoint >> 18)));
            out.push_back(static_cast<char>(0x80 | ((codePoint >> 12) & 0x3F)));
            out.push_back(static_cast<char>(0x80 | ((codePoint >> 6) & 0x3F)));
            out.push_back(static_cast<char>(0x80 | (codePoint & 0x3F)));
        }
    }

    bool ParseString(std::string& out)
    {
        ++m_pos; // opening quote
        while (m_pos < m_text.size()) {
            const char c = m_text[m_pos++];
            if (c == '"') {
                return true;
            }
            if (static_cast<unsigned char>(c) < 0x20) {
                return Fail("control character in a string");
            }
            if (c != '\\') {
                out.push_back(c);
                continue;
            }
            if (m_pos >= m_text.size()) {
                break;
            }
            const char escape = m_text[m_pos++];
            switch (escape) {
                case '"':
                case '\\':
                case '/':
                    out.push_back(escape);
                    break;
                case 'b':
                    out.push_back('\b');
                    break;
                case 'f':
                    out.push_back('\f');
                    break;
                case 'n':
                    out.push_back('\n');
                    break;
                case 'r':
                    out.push_back('\r');
                    break;
                case 't':
                    out.push_back('\t');
                    break;
                case 'u': {
                    std::uint32_t codePoint = 0;
                    if (!ParseHex4(codePoint)) {
                        return false;
                    }
                    if (codePoint >= 0xD800 && codePoint <= 0xDBFF) {
                        std::uint32_t low = 0;
                        if (!ConsumeWord("\\u") || !ParseHex4(low) || low < 0xDC00 || low > 0xDFFF) {
                            return Fail("unpaired surrogate in a \\u escape");
                        }
                        codePoint = 0x10000 + ((codePoint - 0xD800) << 10) + (low - 0xDC00);
                    } else if (codePoint >= 0xDC00 && codePoint <= 0xDFFF) {
                        return Fail("unpaired surrogate in a \\u escape");
                    }
                    AppendUtf8(out, codePoint);
                    break;
                }
                default:
                    return Fail("invalid escape sequence");
            }
        }
        return Fail("unterminated string");
    }

    bool ParseDigits(double& accumulator, int& count)
    {
        count = 0;
        while (m_pos < m_text.size() && m_text[m_pos] >= '0' && m_text[m_pos] <= '9') {
            accumulator = (accumulator * 10.0) + static_cast<double>(m_text[m_pos] - '0');
            ++m_pos;
            ++count;
        }
        return count > 0;
    }

    /// Hand-rolled instead of strtod/from_chars: strtod follows the C locale of the process (a
    /// comma decimal separator would break it) and floating-point from_chars is not available in
    /// every standard library the engine builds with.
    bool ParseNumber(Value& out)
    {
        out.kind = Kind::Number;
        const bool negative = Consume('-');
        double result = 0.0;
        int digits = 0;
        if (!ParseDigits(result, digits)) {
            return Fail("invalid number");
        }
        if (Consume('.')) {
            double fraction = 0.0;
            int fractionDigits = 0;
            if (!ParseDigits(fraction, fractionDigits)) {
                return Fail("invalid number");
            }
            result += fraction / std::pow(10.0, fractionDigits);
        }
        if (m_pos < m_text.size() && (m_text[m_pos] == 'e' || m_text[m_pos] == 'E')) {
            ++m_pos;
            const bool negativeExponent = Consume('-');
            if (!negativeExponent) {
                Consume('+');
            }
            double exponent = 0.0;
            int exponentDigits = 0;
            if (!ParseDigits(exponent, exponentDigits)) {
                return Fail("invalid number");
            }
            result *= std::pow(10.0, negativeExponent ? -exponent : exponent);
        }
        out.number = negative ? -result : result;
        return true;
    }

    std::string_view m_text;
    std::size_t m_pos = 0;
    std::string m_error;
};

} // namespace

const Value* Value::Find(std::string_view key) const noexcept
{
    if (kind != Kind::Object) {
        return nullptr;
    }
    if (const auto it = std::ranges::find_if(object, [&](const auto& member) { return member.name == key; });
        it != std::ranges::end(object)) {
        return &it->value;
    }
    return nullptr;
}

std::string_view Value::StringOr(std::string_view fallback) const noexcept
{
    return kind == Kind::String ? std::string_view(string) : fallback;
}

std::uint32_t Value::Uint32Or(std::uint32_t fallback) const noexcept
{
    if (kind != Kind::Number || !(number >= 0.0) ||
        number > static_cast<double>(std::numeric_limits<std::uint32_t>::max()) || number != std::floor(number)) {
        return fallback;
    }
    return static_cast<std::uint32_t>(number);
}

std::expected<Value, std::string> Parse(std::string_view text)
{
    return Parser(text).ParseDocument();
}

} // namespace renderer::json
