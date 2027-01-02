# Source-based coverage for the validation tool's "coverage" phase (docs/src/cpp-validation.md):
#   cmake ... -DCV_COVERAGE=ON
# Needs Clang (llvm-profdata and llvm-cov read the result). Rust is measured separately with
# cargo-llvm-cov, so nothing here touches the Cargo build.
option(CV_COVERAGE "Instrument the C++ code for llvm-cov" OFF)

if(NOT CV_COVERAGE)
    return()
endif()

if(MSVC OR NOT CMAKE_CXX_COMPILER_ID MATCHES "Clang")
    message(FATAL_ERROR "CV_COVERAGE needs Clang (compiler is ${CMAKE_CXX_COMPILER_ID})")
endif()

add_compile_options(-fprofile-instr-generate -fcoverage-mapping)
add_link_options(-fprofile-instr-generate)
message(STATUS "Coreverse: C++ coverage instrumentation enabled")
