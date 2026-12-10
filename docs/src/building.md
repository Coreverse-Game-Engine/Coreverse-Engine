# Building and testing

The exact tool versions are pinned in `devkit/scripts/setup/config/tool-versions.json`. The CMake minimum is **4.4**
(declared in `CMakeLists.txt`, `CMakePresets.json` and that file).

## Set up

```bash
# Linux
./devkit/scripts/setup/shell/bootstrap.sh
# Windows (PowerShell 7+)
./devkit/scripts/setup/powershell/bootstrap.ps1
```

Bootstrap installs/verifies the toolchain, clones vcpkg into `third_party/vcpkg` and configures CMake. On macOS
install the tools with Homebrew (see the `macos` job in `.github/workflows/cpp.yml`).

## Build

```bash
cmake --preset linux-x64-gcc               # or windows-x64, macos-arm64-clang, ...
cmake --build --preset linux-gcc-release
```

## Test

```bash
cargo test --workspace --all-features                          # Rust
cargo test -p math --no-default-features --features no_std     # math on the libm backend
ctest --preset linux-gcc-release-nogpu                         # C++ tests without a GPU
ctest --preset linux-gcc-release                               # + GPU and editor tests
```

Every test preset has a `-nogpu` twin that skips the `gpu` label (`windows-msvc-release-nogpu`,
`windows-clang-debug-nogpu`, `linux-clang-release-nogpu`, ...); `ctest --list-presets` shows them all.

ctest labels: `unit` (pure C++), `ffi` (needs the Rust library), `gpu` (needs a Vulkan device; runs on software
Vulkan under Xvfb in CI) and `editor` (opens a Qt window). Set `CV_REQUIRE_VALIDATION=1` to make the GPU tests fail if
the Vulkan validation layer is not running.

### Windows notes

* **Editor tests.** The editor links the shared Qt of vcpkg's `x64-windows` triplet. A post-build step copies Qt's
  `platforms` (and `styles`) plugin next to `editor.exe`, so `ctest` and the editor itself work without setting
  `QT_PLUGIN_PATH` / `QT_QPA_PLATFORM_PLUGIN_PATH`.
* **clang-cl and the manifest.** The manifest lld-link generates for `editor.exe` has a `requestedExecutionLevel`
  without a `level` attribute, so Windows refuses to start the program (error 14001, SideBySide event 62; ctest reports
  "Process not started"). For clang-cl the editor therefore links with `/MANIFEST:NO` and embeds
  `engine/cpp/editor/editor.manifest` instead. To see why an executable does not start, run
  `wevtutil qe Application /q:"*[System[Provider[@Name='SideBySide']]]" /c:3 /rd:true /f:text`.
* **clang-cl and the manifest tool.** CMake would pick LLVM's `llvm-mt` for clang-cl. `cmake/PreferMsvcMt.cmake` sets
  `CMAKE_MT` to the Windows SDK's `mt.exe` (from `PATH`, otherwise the newest installed SDK) so both compilers embed
  manifests with the same tool. Pass `-DCMAKE_MT=<path>` to override it; if no `mt.exe` is found configure prints a
  warning.

## Benchmarks

```bash
cargo bench -p math
cargo bench -p memory
cargo bench -p reflection
cargo bench -p serialization
```

## Format

```bash
devkit/scripts/format.sh --check    # Rust (cargo fmt) + C++/Objective-C++ (clang-format)
```

The debugger, AddressSanitizer and UBSan runs are described in [C++ validation](cpp-validation.md).
