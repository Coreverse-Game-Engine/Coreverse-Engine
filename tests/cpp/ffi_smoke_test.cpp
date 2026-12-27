// Smoke test for the Rust <-> CMake bridge: calls into ffi (which
// wraps ccore::BuildInfo) and checks a real, non-empty string comes
// back across the FFI boundary — proof the whole chain (Corrosion,
// cbindgen, static linking) actually works, not just that it configures.

#include <cstring>
#include <gtest/gtest.h>
#include <memory>

#include "ffi.h"

TEST(FfiSmoke, BuildInfoStringIsNotEmpty)
{
    const std::unique_ptr<char, decltype(&ffi_free_string)> info(ffi_build_info_string(), &ffi_free_string);
    ASSERT_NE(info, nullptr) << "ffi_build_info_string() returned null";
    EXPECT_GT(std::strlen(info.get()), 0U);
}
