# C++ validation (debugger, AddressSanitizer, LeakSanitizer, UBSan)

`devkit/scripts/run_cpp_validation.py` builds the engine three times and runs the complete CTest suite
on each build:

| Phase | Build | What it checks |
| --- | --- | --- |
| `debugger` | normal `RelWithDebInfo` | every test executable, one at a time, under lldb (or gdb on Linux) |
| `asan` | `-DCV_SANITIZE=address` | memory errors (AddressSanitizer) |
| `lsan` | the `asan` build, run again | memory leaks (LeakSanitizer), Linux only, without `gpu` and `gui` tests |
| `ubsan` | `-DCV_SANITIZE=undefined` | undefined behavior (UBSan) |

It is plain Python (standard library only) and runs on Windows, Linux and macOS. It replaces the former
Windows-only `run-coreverse-cpp-validation.cmd`, `run_coreverse_cpp_validation.py` and
`run_ctest_under_lldb.py`.

```bash
python devkit/scripts/run_cpp_validation.py                      # all phases
python devkit/scripts/run_cpp_validation.py --phase asan         # one phase (repeatable)
python devkit/scripts/run_cpp_validation.py --dry-run            # show the commands, run nothing
python devkit/scripts/run_cpp_validation.py --self-test          # unit tests of the tool itself
```

## In CI

`.github/workflows/validation.yml` runs the tool with `--exclude-label gpu --exclude-label gui --no-validation`: Linux on every C++ change,
Windows and macOS every night. Details: [Continuous integration](ci.md#c-validation-jobs).

## Per-platform defaults

| | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Compiler | clang-cl | clang if installed, otherwise gcc (`--compiler`) | Apple clang |
| vcpkg triplet | `x64-windows-static` (`/MT`) | `x64-linux` | `arm64-osx` |
| Debugger | lldb | gdb for gcc, lldb for clang (`--debugger`) | lldb |
| Vulkan validation layers | on | on | off (`--validation` turns them on) |

`arm64` hosts use the matching `arm64-*` triplets. `--triplet` overrides the triplet.

**Windows.** Start it from a *Visual Studio x64 Developer Command Prompt* (clang-cl needs the MSVC
environment). Use `py devkit\scripts\run_cpp_validation.py` or `python ...`; the script checks the
environment itself, so no `.cmd` launcher is needed. `lldb.exe` of LLVM 22+ loads `python3.dll` at start-up;
the script appends the directory of the Python that runs it to the debugger's `PATH`.

**Linux.** The editor smoke tests need a display, for example:

```bash
xvfb-run -a python3 devkit/scripts/run_cpp_validation.py
```

vcpkg needs `git`, `curl`, `zip`, `unzip` and `pkg-config`; the script warns when one is missing.

**macOS.** Sanitizers and lldb work with the Command Line Tools. Debugging a process may ask for
permission the first time (Developer Tools access).

## Options

| Option | Meaning |
| --- | --- |
| `--phase NAME` | `debugger`, `asan`, `lsan`, `ubsan`, `tsan`, `coverage`, `tidy` or `cppcheck`; repeatable. `lldb` / `gdb` select the debugger phase with that debugger |
| `--debugger auto\|lldb\|gdb\|none` | debugger of the debugger phase |
| `--compiler auto\|clang\|gcc` | Linux compiler |
| `--config NAME` | CMake configuration (default `RelWithDebInfo`) |
| `--validation` / `--no-validation` | request / skip the Vulkan validation layers |
| `--exclude-label LABEL` | skip the CTest tests with this label (repeatable), for example `gpu` on a machine without a Vulkan device, or `gui` where there is no display for the editor tests |
| `--no-editor` | do not build the Qt editor |
| `--keep-build` | keep `build/validation-*` of earlier runs |
| `--clean-vcpkg` | delete `vcpkg_installed` first (full dependency rebuild) |
| `--strict-debugger` | count a crashed or hung debugger session as a failure |
| `--dry-run` | print the plan, execute and delete nothing |

Environment variables: `CV_DEBUGGER_TIMEOUT` (seconds of one debugger session, default 60) and
`CV_DEBUGGER_STRICT=1`. The old names `CV_LLDB_TIMEOUT` and `CV_LLDB_STRICT` still work.

## Debugger problems are not test results

If a debugger session crashes or produces no exit status within the timeout (lldb-server and some GPU
drivers can hang), the whole process tree is killed and the executable is run once more *without* the
debugger. Its exit code decides, and the test is reported as `PASS-NO-DEBUGGER` with a warning. With
`--strict-debugger` such a test fails instead.

## Long checkout paths (Windows)

vcpkg builds Qt and the Vulkan validation layers in `third_party/vcpkg/buildtrees`, whose paths are deep. On a
GitHub runner the checkout is `D:\a\Coreverse-Engine\Coreverse-Engine`, which is long enough to push some of them
over Windows' 260 character limit; it only shows on a build from scratch (a restored binary cache never builds). When
the checkout path is longer than 30 characters the tool passes `--x-buildtrees-root` and `--x-packages-root` to vcpkg
(`-DVCPKG_INSTALL_OPTIONS`), pointing at `<drive root>/vcpkg-short`. `CV_VCPKG_SHORT_ROOT=<dir>` chooses another
directory and `CV_VCPKG_SHORT_ROOT=off` disables it. A short path such as `D:\coreverse-engine` is left alone.

## Logs

Everything goes to `logs/` (deleted at the start of every run): `summary.txt`, `tool_versions.log`,
`<phase>_configure.log`, `<phase>_build.log`, `<phase>_ctest*.log`, `<phase>_vulkan_layer.log`,
`debugger_under_debugger.log` and, on Windows after a DLL load failure, `asan_loader_diagnosis.log`.
The exit code is 0 only when every selected phase passed (2 when a prerequisite is missing).

## Sanitizer notes

* `cmake/Sanitizers.cmake` handles clang-cl: it links the runtime for lld-link, switches off the MSVC STL
  container annotations (they trigger `/failifmismatch` against the vcpkg Qt objects) and copies
  LLVM's `clang_rt.asan_dynamic-*.dll` next to the executables, so a different copy earlier on `PATH`
  cannot cause `0xC0000139`.
* On clang-cl, UBSan's `object-size` check is off by default: it reports empty lambda base classes
  (`std::visit` over an overload set) as "insufficient space". `-DCV_SANITIZE_OBJECT_SIZE=ON` re-enables it.

## GoogleTest

GoogleTest (from vcpkg) is the framework for the C++ tests; the test binaries use it. Command-line checks of
programs (`ExpectRun.cmake`, the editor smoke runs) stay plain CTest tests.
`tests/cpp/CMakeLists.txt` registers a binary with `cv_discover_gtests(<target> <labels>)`: each `TEST`
becomes a CTest test named `<target>.<Suite>.<Case>`, so the validation phases run them one by one.
Shared test code is in `tests/cpp/support` (`cv_test::TempDir`, a `main()` for tests that need a Qt
event loop, the Vulkan device fixtures).

## clang-tidy

`--phase tidy` configures and builds `build/validation-tidy` (for the generated headers and
`compile_commands.json`), then runs clang-tidy with the repository's `.clang-tidy` on every source of
`engine/cpp` and `tests/cpp`. Third-party and generated files are left out.

Findings recorded in `devkit/scripts/cpp_validation/baselines/clang-tidy-<platform>.json` are accepted; any other
finding, and every compile error, fails the phase. The report is `logs/tidy_report.txt`.

Create or refresh the baseline, then commit it:

```
python devkit/scripts/run_cpp_validation.py --phase tidy --update-tidy-baseline
```

The baseline depends on the platform and the clang-tidy version: create it on the host and with the
LLVM release that run the check. It stores no line numbers, so moving code does not create new findings;
renaming a file does.

## cppcheck

`--phase cppcheck` needs no configure or build: it reads the sources and the project's own headers of
`engine/cpp` and `tests/cpp` (third-party headers are left out) and finishes quickly. `--library=qt`
applies to the Qt sources only. Suppressions, each with its reason, are in
`devkit/scripts/cpp_validation/cppcheck-suppressions.txt`.

It works like the clang-tidy phase: the baseline is `baselines/cppcheck-<platform>.json`, a new finding fails the
phase, and so does a file cppcheck could not analyse (e.g. `syntaxError`, `unknownMacro`). The reports
are `logs/cppcheck_report.txt` and `logs/cppcheck_{plain,qt}.xml`.

```
python devkit/scripts/run_cpp_validation.py --phase cppcheck --update-cppcheck-baseline
```

## LeakSanitizer

`--phase lsan` runs the tests of the `asan` build once more with leak detection switched on (the
`asan` phase itself keeps it off, so a leak does not hide a memory error). It needs no build of its
own. The `gpu` and `gui` tests are left out: drivers and GUI libraries keep allocations until the
process exits. On Windows and macOS the summary reports the phase as SKIPPED.

LeakSanitizer stops the threads of the process with `ptrace`. It therefore does not work under a
debugger, and a container needs the `SYS_PTRACE` capability (the `linux` job has it).

Fix a leak in engine code. Only memory that a third-party library keeps on purpose goes into
`devkit/scripts/cpp_validation/lsan-suppressions.txt`, with the reason.

```bash
python3 devkit/scripts/run_cpp_validation.py --phase lsan
```

## Coverage

`--phase coverage` measures which code the tests run. It is not part of a run without `--phase`.

* C++: built with Clang and `-DCV_COVERAGE=ON` (`cmake/Coverage.cmake`), then `llvm-profdata` and
  `llvm-cov`.
* Rust: `cargo llvm-cov --workspace --all-features`. Rust code that only a C++ test reaches through
  the FFI is not counted.

Linux only. It needs `clang`, `llvm-profdata` and `llvm-cov` of the same LLVM (19 or newer) on
`PATH`, plus `cargo install cargo-llvm-cov` and `rustup component add llvm-tools-preview`.

`logs/summary.txt` and `logs/coverage_report.txt` list line, function and branch coverage per
module, least covered first (stable Rust reports no branches: `n/a`). Third-party code and test
files are left out. There is no threshold.

```bash
python3 devkit/scripts/run_cpp_validation.py --phase coverage --exclude-label gpu --no-validation
```

## ThreadSanitizer

`--phase tsan` builds with `CV_SANITIZE=thread` and runs every CTest test except the `gpu` ones (the
Vulkan loader, layer and drivers are not instrumented). It runs on Linux (also WSL2) and macOS; on
Windows, which has no ThreadSanitizer, the summary reports it as SKIPPED.

Only the C++ code is instrumented. A race inside the Rust static library is not seen, and ordering that
Rust or an uninstrumented library (Qt) provides can look like a race. Suppress such a report in
`devkit/scripts/cpp_validation/tsan-suppressions.txt`, with the reason.

No display is needed: the editor tests use Qt's `offscreen` platform in this build.

```
python3 devkit/scripts/run_cpp_validation.py --phase tsan
```

## In CI

`validation.yml` runs on every C++ change (`ci.yml`) and nightly (`cache-warm.yml`):

| Job | Phases | Runs |
|---|---|---|
| `linux` | `debugger`, `asan`, `ubsan` | Linux always |
| `windows`, `macos` | `debugger`, `asan`, `ubsan` | nightly |
| `lsan` | `lsan` | always, on Linux |
| `coverage` | `coverage` | always, on Linux |
| `static` | `tidy`, `cppcheck` | always, on Linux |
| `tsan` | `tsan` | always, on Linux |

The jobs name their phases with `--phase`; a new phase has to be added to a job to run in CI.

Baselines are per platform (`<platform>` is `windows`, `linux` or `macos`). While a Linux baseline is
missing, the `static` job writes it, warns, and enforces nothing for that tool: download the
`static-analysis-baselines` artifact and commit the file.

