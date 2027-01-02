# FuzzTest targets for the C++ parsers of untrusted files (docs/src/fuzzing.md).
#
# A project of its own: Linux and Clang only, and the main build (all platforms, vcpkg) never sees
# it or its dependencies (FuzzTest brings Abseil, RE2 and its own GoogleTest).
#   cmake -S fuzz/cpp -B build/fuzz-cpp -G Ninja -DCMAKE_CXX_COMPILER=clang++ -DFUZZTEST_FUZZING_MODE=on
cmake_minimum_required(VERSION 3.24)
project(coreverse_fuzz LANGUAGES C CXX)

if(NOT CMAKE_SYSTEM_NAME STREQUAL "Linux" OR NOT CMAKE_CXX_COMPILER_ID MATCHES "Clang")
    message(FATAL_ERROR "The FuzzTest targets need Linux and Clang")
endif()

set(CMAKE_CXX_STANDARD 23)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

include(FetchContent)
FetchContent_Declare(
    fuzztest
    GIT_REPOSITORY https://github.com/google/fuzztest.git
    GIT_TAG 704efb341c23011cab2a750efcdd16ad04882c80 # 2026-06-29
)
FetchContent_MakeAvailable(fuzztest)

# FuzzTest builds itself and Abseil as C++17, but the renderer needs C++23 (std::expected), and
# Abseil's symbols differ between the two (std::source_location). Build all of it as C++23.
function(use_cxx23 directory)
    get_property(targets DIRECTORY "${directory}" PROPERTY BUILDSYSTEM_TARGETS)
    foreach(target IN LISTS targets)
        get_target_property(type ${target} TYPE)
        if(NOT type STREQUAL "INTERFACE_LIBRARY" AND NOT type STREQUAL "UTILITY")
            set_target_properties(${target} PROPERTIES CXX_STANDARD 23)
        endif()
    endforeach()
    get_property(children DIRECTORY "${directory}" PROPERTY SUBDIRECTORIES)
    foreach(child IN LISTS children)
        use_cxx23("${child}")
    endforeach()
endfunction()
use_cxx23("${fuzztest_SOURCE_DIR}")

enable_testing()
include(GoogleTest)
# After FuzzTest itself: only the code under test gets coverage and ASan instrumentation.
fuzztest_setup_fuzzing_flags()

set(renderer ${CMAKE_CURRENT_SOURCE_DIR}/../../engine/cpp/renderer)
add_executable(renderer_fuzz_test
    renderer_fuzz_test.cc
    ${renderer}/src/Json.cpp
    ${renderer}/src/ShaderReflection.cpp
    ${renderer}/src/TextureFile.cpp
)
target_include_directories(renderer_fuzz_test PRIVATE ${renderer}/include ${renderer}/src)
link_fuzztest(renderer_fuzz_test)
target_link_libraries(renderer_fuzz_test PRIVATE GTest::gtest_main)
gtest_discover_tests(renderer_fuzz_test)
