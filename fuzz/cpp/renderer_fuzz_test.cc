// Fuzz tests of the renderer's parsers of files it did not write.
//
// An input that crashed becomes a regression test: add it to the seeds of its FUZZ_TEST.

#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <span>
#include <string>
#include <tuple>
#include <vector>

#include "Json.hpp"
#include "fuzztest/fuzztest.h"
#include "gtest/gtest.h"
#include "renderer/ShaderReflection.hpp"
#include "renderer/TextureFile.hpp"

namespace {

void JsonParseDoesNotCrash(const std::string& text)
{
    const auto parsed = renderer::json::Parse(text);
    if (!parsed) {
        EXPECT_FALSE(parsed.error().empty());
    }
}
FUZZ_TEST(Renderer, JsonParseDoesNotCrash)
    .WithSeeds({std::string(R"({"a":[1,-2.5e3,true,null,"\u00e9"]})"), std::string("[[[[[[]]]]]]")});

void ShaderReflectionDoesNotCrash(const std::string& json)
{
    const auto reflection = renderer::ParseShaderReflection(json);
    static_cast<void>(reflection);
}
FUZZ_TEST(Renderer, ShaderReflectionDoesNotCrash)
    .WithSeeds({std::string(R"({"parameters":[{"name":"p","binding":{"kind":"subElementRegisterSpace","index":0}}]})")});

// Whatever the parser accepts, the writer must accept too: both apply the same rules.
void AcceptedTextureCanBeWrittenAgain(const std::vector<std::uint8_t>& input)
{
    const auto texture = renderer::ParseTextureFile(std::as_bytes(std::span(input)));
    if (!texture) {
        return;
    }
    const auto written = renderer::SerializeTextureFile(*texture);
    ASSERT_TRUE(written.has_value()) << written.error();
    const auto again = renderer::ParseTextureFile(*written);
    ASSERT_TRUE(again.has_value()) << again.error();
    EXPECT_EQ(again->pixels, texture->pixels);
}

// A valid file as the starting point: random bytes almost never get past the header.
std::vector<std::tuple<std::vector<std::uint8_t>>> TextureSeeds()
{
    renderer::TextureData texture;
    texture.width = 2;
    texture.height = 2;
    texture.pixels.resize(16);
    const auto written = renderer::SerializeTextureFile(texture);
    if (!written) {
        std::abort();
    }
    std::vector<std::uint8_t> bytes;
    for (const std::byte byte : *written) {
        bytes.push_back(std::to_integer<std::uint8_t>(byte));
    }
    return {{bytes}};
}
FUZZ_TEST(Renderer, AcceptedTextureCanBeWrittenAgain).WithSeeds(TextureSeeds);

} // namespace
