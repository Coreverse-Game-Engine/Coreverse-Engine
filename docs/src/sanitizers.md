# Sanitizers and the GPU test environment

## GPU tests

The GPU tests get two environment variables from CMake (`cmake/VulkanValidationLayer.cmake`): `VK_ADD_LAYER_PATH`,
pointing at the validation layer of the `vulkan-validation` vcpkg feature (the Vulkan loader does not search the vcpkg
tree on Windows), and `DISABLE_VULKAN_OBS_CAPTURE=1`, which keeps OBS Studio's implicit Vulkan layer out of the test
processes. A runner that starts the tests itself (instead of `ctest`) has to apply the `ENVIRONMENT` property of each
test (`ctest --show-only=json-v1`).

## Sanitizers

```bash
cmake -S . -B build/asan  -DCV_SANITIZE=address   ...
cmake -S . -B build/ubsan -DCV_SANITIZE=undefined ...   # "address;undefined" enables both
```

Use `CV_SANITIZE`, not `-DCMAKE_CXX_FLAGS=-fsanitize=...`: with clang-cl CMake links through `lld-link`, which does not
know `-fsanitize` and so never links the sanitizer runtime (`undefined symbol: __asan_init`), and a `CMAKE_CXX_FLAGS`
given on the command line replaces CMake's defaults, including `/EHsc`. `CV_SANITIZE` adds the compile flags and, for
clang-cl, the runtime libraries from the compiler's resource directory (static runtime for `/MT`, DLL runtime for `/MD`;
the DLL, `clang_rt.asan_dynamic-x86_64.dll`, must then be on `PATH`). UBSan aborts at the first finding unless
`-DCV_SANITIZE_RECOVER=ON`.
