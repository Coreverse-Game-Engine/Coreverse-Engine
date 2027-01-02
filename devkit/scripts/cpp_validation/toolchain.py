"""Tool discovery, environment and CMake arguments for every supported host."""

from __future__ import annotations

import json
import os
import shutil
import sys
import time
from collections.abc import Mapping
from dataclasses import replace
from pathlib import Path

from .common import (
    append_path, find_on_path, path_arg, prepend_path, print_status, remove_tree, run_capture,
    tail_text, which_tool,
)
from . import coverage
from .context import Context

LAYER_MANIFEST = "VkLayer_khronos_validation.json"


# --------------------------------------------------------------------------- MSVC (Windows)

def discover_msvc_toolset(env: dict[str, str]) -> tuple[str | None, Path | None, str | None]:
    """Find MSVC even when the Developer Prompt omitted VCToolsInstallDir.

    The initialized x64 Developer Prompt normally exposes cl.exe on PATH and populates
    INCLUDE/LIB. VCToolsInstallDir is useful metadata but not the authoritative sign that the
    shell is initialized, so it is derived from the selected cl.exe when it is absent.
    """
    toolset_dir: Path | None = None
    tools_install_dir = env.get("VCToolsInstallDir", "").strip().strip('"')

    if tools_install_dir:
        candidate = Path(tools_install_dir)
        if candidate.is_dir():
            toolset_dir = candidate.resolve()

    cl_path_text = shutil.which("cl.exe", path=env.get("PATH"))

    if not cl_path_text and toolset_dir:
        for relative in (
            Path("bin/Hostx64/x64/cl.exe"),
            Path("bin/Hostx86/x64/cl.exe"),
            Path("bin/Hostx64/x86/cl.exe"),
            Path("bin/Hostx86/x86/cl.exe"),
            Path("bin/Hostarm64/arm64/cl.exe"),
        ):
            candidate = toolset_dir / relative
            if candidate.is_file():
                cl_path_text = str(candidate)
                prepend_path(env, candidate.parent)
                break

    if cl_path_text:
        cl_path = Path(cl_path_text).resolve()
        if toolset_dir is None:
            for parent in cl_path.parents:
                if parent.parent.name.lower() == "msvc" and (parent / "include").is_dir():
                    toolset_dir = parent
                    break

        if toolset_dir is not None:
            if not env.get("VCToolsInstallDir"):
                env["VCToolsInstallDir"] = str(toolset_dir) + os.sep
            if not env.get("VCToolsVersion"):
                env["VCToolsVersion"] = toolset_dir.name
            vc_dir = toolset_dir.parents[2] if len(toolset_dir.parents) > 2 else None
            vs_dir = toolset_dir.parents[3] if len(toolset_dir.parents) > 3 else None
            if vc_dir is not None and vc_dir.name.lower() == "vc" and not env.get("VCINSTALLDIR"):
                env["VCINSTALLDIR"] = str(vc_dir) + os.sep
            if vs_dir is not None and not env.get("VSINSTALLDIR"):
                env["VSINSTALLDIR"] = str(vs_dir) + os.sep
        return str(cl_path), toolset_dir, tools_install_dir or None

    return None, toolset_dir, tools_install_dir or None


def _check_msvc(ctx: Context) -> tuple[bool, dict[str, str]]:
    env = ctx.env
    extra: dict[str, str] = {}
    cl_path, toolset_dir, original_vctools_dir = discover_msvc_toolset(env)
    if not cl_path:
        print_status("ERROR: MSVC cl.exe was not found on PATH or under VCToolsInstallDir.")
        print_status("Open the 'Visual Studio Developer Command Prompt (x64)' and verify: where cl.exe")
        return False, extra
    extra["cl.exe"] = cl_path
    missing_env = [name for name in ("INCLUDE", "LIB") if not env.get(name)]
    if missing_env:
        print_status("ERROR: MSVC compiler was found, but its environment is incomplete: " + ", ".join(missing_env))
        print_status("The Developer Prompt must initialize INCLUDE and LIB. Run vcvarsall.bat x64, then retry.")
        return False, extra
    if original_vctools_dir is None and toolset_dir is not None:
        print_status("MSVC environment: VCToolsInstallDir was absent; derived from cl.exe.")
        print_status(f"MSVC toolset: {toolset_dir}")
    return True, extra


# --------------------------------------------------------------------------- prerequisites

def required_tools(ctx: Context, phases: set[str]) -> list[str]:
    profile = ctx.profile
    tools = ["cmake", "ctest", "ninja", profile.cc, "cargo", "rustc", "cbindgen"]
    if profile.cxx != profile.cc:
        tools.append(profile.cxx)
    if profile.is_windows:
        tools.append("mt.exe")
    if "debugger" in phases and profile.debugger:
        tools.append(profile.debugger)
    if "tidy" in phases:
        tools.append("clang-tidy")
    if "cppcheck" in phases:
        tools.append("cppcheck")
    if "coverage" in phases:
        tools += [name for name in ("clang", "clang++", *coverage.TOOLS) if name not in tools]
    return tools


def vcpkg_executable(ctx: Context) -> Path:
    return ctx.root / "third_party" / "vcpkg" / ("vcpkg.exe" if ctx.profile.is_windows else "vcpkg")


def check_prerequisites(ctx: Context, phases: set[str]) -> bool:
    """Resolve every tool. Fills ctx.tools and may extend ctx.env (MSVC)."""
    profile = ctx.profile
    ok = True

    if profile.is_windows:
        msvc_ok, extra = _check_msvc(ctx)
        ctx.tools.update(extra)
        ok = ok and msvc_ok

    if "debugger" in phases and profile.debugger is None:
        print_status("ERROR: no debugger found for the debugger phase (lldb or gdb on PATH).")
        print_status("Install one, or skip the phase: --phase asan --phase ubsan")
        ok = False

    missing: list[str] = []
    for tool in required_tools(ctx, phases):
        found = which_tool(tool)
        if found:
            ctx.tools[tool] = found
        else:
            missing.append(tool)
    if missing:
        print_status("ERROR: These tools are not on PATH: " + ", ".join(missing))
        if profile.is_windows:
            print_status("Open the Visual Studio x64 Developer Command Prompt and check PATH.")
        ok = False

    if not profile.is_windows:
        soft = [name for name in ("git", "curl", "zip", "unzip", "pkg-config") if not which_tool(name)]
        if soft:
            print_status("WARNING: vcpkg usually needs these tools too and they are missing: " + ", ".join(soft))
        if profile.system == "linux" and not (
            ctx.env.get("DISPLAY") or ctx.env.get("WAYLAND_DISPLAY")
        ):
            print_status(
                "WARNING: neither DISPLAY nor WAYLAND_DISPLAY is set; the editor smoke tests need a display. "
                "Run this through xvfb-run -a (see docs/src/cpp-validation.md)."
            )

    vcpkg_dir = ctx.root / "third_party" / "vcpkg"
    toolchain = vcpkg_dir / "scripts" / "buildsystems" / "vcpkg.cmake"
    if not toolchain.is_file():
        print_status(f"ERROR: Project vcpkg toolchain is missing: {toolchain}")
        print_status("Run: git submodule update --init --recursive")
        ok = False
    elif not vcpkg_executable(ctx).is_file():
        bootstrap = "bootstrap-vcpkg.bat" if profile.is_windows else "./bootstrap-vcpkg.sh"
        print_status(f"ERROR: Project-local vcpkg executable is missing: {vcpkg_executable(ctx)}")
        print_status(f"Run: third_party/vcpkg/{bootstrap} -disableMetrics")
        ok = False

    if not (ctx.root / "CMakeLists.txt").is_file():
        print_status("ERROR: The repository root has no CMakeLists.txt.")
        ok = False
    return ok


def write_tool_versions(ctx: Context) -> None:
    ctx.logs.mkdir(parents=True, exist_ok=True)
    profile = ctx.profile
    commands = [("cmake", "--version"), ("ctest", "--version"), ("ninja", "--version"),
                (profile.cxx, "--version"), ("cargo", "--version"), ("rustc", "--version"),
                ("cbindgen", "--version")]
    if profile.debugger and profile.debugger in ctx.tools:
        commands.append((profile.debugger, "--version"))
    with (ctx.logs / "tool_versions.log").open("w", encoding="utf-8") as out:
        out.write(f"Python: {sys.version}\n")
        out.write(f"Host: {profile.system} / {profile.arch}, triplet {profile.triplet}\n")
        out.write(f"Compiler: {profile.compiler_label} ({profile.cxx})\n")
        if profile.is_windows:
            env = ctx.env
            out.write(f"cl.exe: {ctx.tools.get('cl.exe', '(not found)')}\n")
            out.write(f"VCToolsInstallDir: {env.get('VCToolsInstallDir', '(not provided by Developer Prompt)')}\n")
            out.write(f"VCToolsVersion: {env.get('VCToolsVersion', '(not set)')}\n")
            out.write(f"INCLUDE is set: {bool(env.get('INCLUDE'))}\n")
            out.write(f"LIB is set: {bool(env.get('LIB'))}\n")
            out.write(f"mt.exe: {ctx.tools.get('mt.exe', '(not found)')}\n")
        out.write("\n")
        for name, flag in commands:
            path = ctx.tools.get(name)
            if not path:
                out.write(f"===== {name} (not found) =====\n\n")
                continue
            code, text = run_capture([path, flag], ctx.env, ctx.root)
            out.write(f"===== {name}: {path} (exit {code}) =====\n{text}\n")


# --------------------------------------------------------------------------- environment

def build_environment(ctx: Context) -> dict[str, str]:
    profile = ctx.profile
    result = ctx.env.copy()
    # The Vulkan validation layer directory is not guessed here: it only exists once vcpkg has
    # installed the "vulkan-validation" feature, so it is looked up after configure.
    result.pop("VK_LAYER_PATH", None)
    result["CV_REQUIRE_VALIDATION"] = "1" if profile.validation_layers else "0"
    # OBS Studio's implicit Vulkan layer (graphics-hook) is loaded into every Vulkan process;
    # with it, lldb-server crashed in every swapchain test.
    result["DISABLE_VULKAN_OBS_CAPTURE"] = "1"

    if profile.is_windows:
        # vcpkg's DLLs (vulkan layer, Qt plugins) are found through PATH.
        prepend_path(result, ctx.triplet_dir / "bin")
        # Clang's ASan runtime DLL and symbolizer are not necessarily on PATH. Since LLVM 19 the
        # DLL is needed for /MT builds as well.
        code, runtime = run_capture([ctx.tools.get("clang-cl", "clang-cl"), "--print-runtime-dir"], result, ctx.root)
        if code == 0 and runtime.strip():
            runtime_dir = Path(runtime.strip().splitlines()[-1].strip().strip('"'))
            if runtime_dir.is_dir():
                prepend_path(result, runtime_dir)
        symbolizer = shutil.which("llvm-symbolizer.exe", path=result.get("PATH"))
    else:
        symbolizer = shutil.which("llvm-symbolizer", path=result.get("PATH"))
        if symbolizer is None:
            # Debian/Ubuntu ship versioned names (llvm-symbolizer-18).
            for directory in result.get("PATH", "").split(os.pathsep):
                try:
                    matches = sorted(Path(directory).glob("llvm-symbolizer-*"))
                except OSError:
                    continue
                if matches:
                    symbolizer = str(matches[-1])
                    break
    if symbolizer:
        result["ASAN_SYMBOLIZER_PATH"] = symbolizer
    return result


def sanitizer_env(phase: str, env: dict[str, str]) -> None:
    env.pop("ASAN_OPTIONS", None)
    env.pop("UBSAN_OPTIONS", None)
    env.pop("TSAN_OPTIONS", None)
    env.pop("LSAN_OPTIONS", None)
    if phase == "asan":
        # detect_leaks=0: LeakSanitizer is not supported on Windows / Apple arm64 and is noisy
        # under the software Vulkan drivers; keep the setting identical on every host.
        env["ASAN_OPTIONS"] = "halt_on_error=1:abort_on_error=1:detect_leaks=0:symbolize=1:print_summary=1"
    elif phase == "lsan":
        # fast_unwind_on_malloc=0: full allocation stacks through libraries built without frame
        # pointers, so that a suppression can match the function that is really responsible.
        env["ASAN_OPTIONS"] = "detect_leaks=1:halt_on_error=1:symbolize=1:print_summary=1:fast_unwind_on_malloc=0"
        suppressions = Path(__file__).with_name("lsan-suppressions.txt")
        env["LSAN_OPTIONS"] = f"suppressions='{suppressions}':print_suppressions=1"
    elif phase == "ubsan":
        env["UBSAN_OPTIONS"] = "print_stacktrace=1:halt_on_error=1"
    elif phase == "tsan":
        suppressions = Path(__file__).with_name("tsan-suppressions.txt")
        env["TSAN_OPTIONS"] = f"halt_on_error=1:second_deadlock_stack=1:suppressions='{suppressions}'"
        # Qt is not instrumented. Its raster engine hands painting to a private thread pool, and TSan
        # cannot see the synchronisation inside Qt, so data passed between those threads is reported
        # as a race (seen in editor_settings_smoke). Engine code does not run on that pool.
        env["QT_NO_GUI_THREADPOOL"] = "1"


# --------------------------------------------------------------------------- CMake

# Qt and the Vulkan validation layers have deep build trees; with vcpkg's default buildtrees under
# <repo>/third_party/vcpkg/buildtrees a long checkout path (D:\\a\\Coreverse-Engine\\Coreverse-Engine
# on a GitHub runner) pushes files over Windows' 260 character limit, which only shows on a build
# from scratch (a restored binary cache never touches the build trees).
SHORT_ROOT_MIN_LENGTH = 30


def vcpkg_short_roots(root: Path, environ: Mapping[str, str]) -> list[str]:
    """vcpkg options that move its build trees and package staging to a short path.

    Windows only (the caller checks). CV_VCPKG_SHORT_ROOT=<dir> chooses the directory, "off"
    disables it; without the variable it is used when the checkout path is longer than
    SHORT_ROOT_MIN_LENGTH characters, in <drive root>/vcpkg-short.
    """
    choice = environ.get("CV_VCPKG_SHORT_ROOT", "").strip()
    if choice.lower() == "off":
        return []
    if choice:
        base = Path(choice)
    elif len(str(root)) > SHORT_ROOT_MIN_LENGTH:
        base = Path(root.anchor or "/") / "vcpkg-short"
    else:
        return []
    return [
        f"--x-buildtrees-root={base.as_posix()}/bt",
        f"--x-packages-root={base.as_posix()}/pk",
    ]


def cmake_common_args(ctx: Context, build_dir: Path) -> list[str]:
    profile = ctx.profile
    root = ctx.root
    toolchain = root / "third_party" / "vcpkg" / "scripts" / "buildsystems" / "vcpkg.cmake"
    args = [
        "-S", path_arg(root),
        "-B", path_arg(build_dir),
        "-G", ctx.generator,
        f"-DCMAKE_C_COMPILER={profile.cc}",
        f"-DCMAKE_CXX_COMPILER={profile.cxx}",
        f"-DCMAKE_TOOLCHAIN_FILE={path_arg(toolchain)}",
        "-DCMAKE_EXPORT_COMPILE_COMMANDS=ON",
        "-DVCPKG_MANIFEST_MODE=ON",
        f"-DVCPKG_MANIFEST_DIR={path_arg(root)}",
        f"-DVCPKG_INSTALLED_DIR={path_arg(root / 'vcpkg_installed')}",
        f"-DVCPKG_TARGET_TRIPLET={profile.triplet}",
        f"-DBUILD_EDITOR={'ON' if ctx.build_editor else 'OFF'}",
        "-DBUILD_RENDERER=ON",
        "-DBUILD_RUNTIME=ON",
        "-DBUILD_TESTS=ON",
    ]
    if profile.validation_layers:
        args += ["-DVCPKG_MANIFEST_FEATURES=vulkan-validation", "-DRENDERER_FORCE_VALIDATION=ON"]
    if profile.is_windows:
        mt = ctx.tools.get("mt.exe")
        # Match compiler-rt UBSan's static Release CRT on Windows.
        args.append("-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded")
        if mt:
            args.append(f"-DCMAKE_MT:FILEPATH={path_arg(Path(mt))}")
        short = vcpkg_short_roots(root, os.environ)
        if short:
            args.append("-DVCPKG_INSTALL_OPTIONS=" + ";".join(short))
    return args


def configure_phase(ctx: Context, phase: str, env: dict[str, str], runner) -> bool:  # type: ignore[no-untyped-def]
    build_dir = ctx.build_dir(phase)
    if phase == "coverage":   # source-based coverage is Clang's, whatever the other phases use
        ctx = replace(ctx, profile=replace(ctx.profile, cc="clang", cxx="clang++", compiler_label="clang"))
    args = [ctx.tools.get("cmake", "cmake"), *cmake_common_args(ctx, build_dir)]
    # Sanitizers go through the project's CV_SANITIZE option (cmake/Sanitizers.cmake), not
    # through CMAKE_*_FLAGS: with clang-cl CMake links with lld-link, which ignores -fsanitize,
    # and CMAKE_CXX_FLAGS on the command line replaces CMake's defaults (/EHsc).
    if phase in ("asan", "lsan"):
        args.append("-DCV_SANITIZE=address")
    elif phase == "ubsan":
        args.append("-DCV_SANITIZE=undefined")
    elif phase == "tsan":
        args.append("-DCV_SANITIZE=thread")
    elif phase == "coverage":
        args.append("-DCV_COVERAGE=ON")
        # Makes Qt say why it was not found; its own message only names the component.
        args.append("-DQT_DEBUG_FIND_PACKAGE=ON")
    elif phase == "tidy":
        # No C++ module scanning: its compiler flags in compile_commands.json are not clang-tidy's.
        args.append("-DCMAKE_CXX_SCAN_FOR_MODULES=OFF")
    log_path = ctx.logs / f"{phase}_configure.log"
    code = runner(args, log_path, cwd=ctx.root, env=env, dry_run=ctx.dry_run)
    if code != 0:
        print_status(f"  CONFIGURE FAILED. See {log_path}")
        print_status(tail_text(log_path))
        return False
    return True


def build_phase(ctx: Context, phase: str, env: dict[str, str], runner) -> bool:  # type: ignore[no-untyped-def]
    command = [
        ctx.tools.get("cmake", "cmake"),
        "--build", path_arg(ctx.build_dir(phase)),
        "--config", ctx.config,
        "--parallel",
        "--verbose",
        # Ninja: -k 0 keeps going after a failed target, so one run reports every link error.
        "--", "-k", "0",
    ]
    log_path = ctx.logs / f"{phase}_build.log"
    code = runner(command, log_path, cwd=ctx.root, env=env, dry_run=ctx.dry_run)
    if code != 0:
        print_status(f"  BUILD FAILED. See {log_path}")
        print_status(tail_text(log_path))
        return False
    return True


# --------------------------------------------------------------------------- vcpkg state

def vcpkg_registered_but_missing(installed: Path) -> list[str]:
    """Packages that vcpkg's database lists as installed but whose files are gone.

    In manifest mode the database lives inside the installed directory
    (<installed>/vcpkg/info/<port>_<version>_<triplet>.list). Deleting only <installed>/<triplet>/
    leaves it behind, so the next configure installs nothing and find_package finds an empty tree.
    """
    info_dir = installed / "vcpkg" / "info"
    broken: list[str] = []
    if not info_dir.is_dir():
        return broken
    for list_file in sorted(info_dir.glob("*.list")):
        try:
            lines = list_file.read_text(encoding="utf-8", errors="replace").splitlines()
        except OSError:
            continue
        first_file = next((ln.strip() for ln in lines if ln.strip() and not ln.strip().endswith("/")), None)
        if first_file and not (installed / first_file).exists():
            broken.append(list_file.stem)
    return broken


def prepare_vcpkg_installed(ctx: Context) -> None:
    """Make <root>/vcpkg_installed consistent before CMake runs vcpkg (kept by default: vcpkg is
    incremental and building qtbase takes long)."""
    installed = ctx.root / "vcpkg_installed"
    if not installed.exists():
        return
    if ctx.clean_vcpkg:
        print_status(f"Cleaning (--clean-vcpkg): {installed}")
        if not ctx.dry_run:
            remove_tree(installed)
        return
    broken = vcpkg_registered_but_missing(installed)
    if broken:
        shown = ", ".join(broken[:5]) + (" ..." if len(broken) > 5 else "")
        print_status(
            f"vcpkg_installed is inconsistent: {len(broken)} package(s) are registered but their files "
            f"are missing ({shown}). Removing the whole directory so that vcpkg reinstalls everything."
        )
        if not ctx.dry_run:
            remove_tree(installed)


# --------------------------------------------------------------------------- Vulkan layer

def find_validation_layer(ctx: Context, env: dict[str, str], phase: str) -> Path | None:
    """Locate the Vulkan validation layer manifest after vcpkg has installed it.

    The Vulkan loader does not search the vcpkg tree, so the directory is given to it
    (VK_ADD_LAYER_PATH). The result and everything that explains a miss goes to
    logs/<phase>_vulkan_layer.log.
    """
    installed = ctx.triplet_dir
    candidates: list[Path] = []
    if installed.is_dir():
        candidates.extend(installed.rglob(LAYER_MANIFEST))
    sdk = env.get("VULKAN_SDK", "").strip()
    if sdk:
        for sub in ("Bin", "bin", "Config", "etc/vulkan/explicit_layer.d", "share/vulkan/explicit_layer.d"):
            manifest = Path(sdk) / sub / LAYER_MANIFEST
            if manifest.is_file():
                candidates.append(manifest)

    lines = [f"Layer manifest search under {installed} (and VULKAN_SDK={sdk or '(unset)'})"]
    usable: list[tuple[int, Path]] = []
    for manifest in candidates:
        library_text = ""
        library_ok = False
        try:
            data = json.loads(manifest.read_text(encoding="utf-8-sig"))
            library_text = str(data.get("layer", {}).get("library_path", ""))
            if library_text:
                library_ok = (manifest.parent / library_text.replace("\\", "/")).resolve().is_file()
        except (OSError, json.JSONDecodeError, AttributeError):
            pass
        lines.append(f"  {manifest}: library_path={library_text!r} exists={library_ok}")
        rank = (0 if library_ok else 2) + (1 if "debug" in [p.lower() for p in manifest.parts] else 0)
        usable.append((rank, manifest))

    chosen: Path | None = None
    if usable:
        usable.sort(key=lambda item: item[0])
        chosen = usable[0][1].parent
        lines.append(f"Chosen directory: {chosen}")
    else:
        lines.append("No layer manifest found.")
        if installed.is_dir():
            related = sorted(
                str(p.relative_to(installed))
                for p in installed.rglob("*")
                if p.is_file() and "validation" in p.name.lower()
            )
            lines.append("Files with 'validation' in their name under the triplet:")
            lines.extend(f"  {name}" for name in related[:40] or ["(none)"])
        lines.append(
            "Hint: the vulkan-validationlayers port must install VkLayer_khronos_validation.json and "
            "the layer library. Otherwise install the LunarG Vulkan SDK / your distribution's "
            "vulkan-validationlayers package and set VULKAN_SDK."
        )
    ctx.logs.mkdir(parents=True, exist_ok=True)
    (ctx.logs / f"{phase}_vulkan_layer.log").write_text("\n".join(lines) + "\n", encoding="utf-8")
    return chosen


def apply_validation_layer_env(ctx: Context, env: dict[str, str], phase: str) -> None:
    if not ctx.profile.validation_layers or ctx.dry_run:
        return
    layer_dir = find_validation_layer(ctx, env, phase)
    env.pop("VK_LAYER_PATH", None)
    if layer_dir is not None:
        env["VK_ADD_LAYER_PATH"] = str(layer_dir)
        print_status(f"  Vulkan validation layer directory: {layer_dir}")
    else:
        print_status(
            "  WARNING: Vulkan validation layer not found; GPU tests will fail with "
            f"CV_REQUIRE_VALIDATION. See {ctx.logs / (phase + '_vulkan_layer.log')}"
        )


# --------------------------------------------------------------------------- Windows loader

def diagnose_loader_failure(ctx: Context, phase: str, console_log: Path, env: dict[str, str]) -> None:
    """0xC0000139 (entry point not found) / 0xC0000135 (DLL not found) are reported by CTest
    without saying WHICH DLL. List every copy of the ASan runtime the loader could pick."""
    if not ctx.profile.is_windows:
        return
    try:
        text = console_log.read_text(encoding="utf-8", errors="replace").lower()
    except OSError:
        return
    if "0xc0000139" not in text and "0xc0000135" not in text:
        return
    name = "clang_rt.asan_dynamic-aarch64.dll" if ctx.profile.arch == "arm64" else "clang_rt.asan_dynamic-x86_64.dll"
    lines = [f"Loader failure in phase '{phase}' (0xC0000139 = entry point not found, 0xC0000135 = DLL not found)."]
    lines.append("Search order of the loader: executable directory first, then System32, then PATH.")
    directories = [ctx.build_dir(phase) / "bin",
                   *[Path(p.strip().strip('"')) for p in env.get("PATH", "").split(os.pathsep) if p.strip()]]
    seen: set[str] = set()
    for directory in directories:
        candidate = directory / name
        key = str(candidate).lower()
        if key in seen:
            continue
        seen.add(key)
        if candidate.is_file():
            info = candidate.stat()
            stamp = time.strftime("%Y-%m-%d %H:%M", time.localtime(info.st_mtime))
            lines.append(f"  {candidate}  ({info.st_size} bytes, modified {stamp})")
    if len(lines) == 2:
        lines.append(f"  {name} was not found in the build bin directory or on PATH.")
    (ctx.logs / f"{phase}_loader_diagnosis.log").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print_status("\n".join(lines))


def warn_missing_asan_runtime(ctx: Context, env: dict[str, str]) -> None:
    if ctx.profile.is_windows:
        name = "clang_rt.asan_dynamic-aarch64.dll" if ctx.profile.arch == "arm64" else "clang_rt.asan_dynamic-x86_64.dll"
        if not find_on_path(name, env.get("PATH", "")):
            print_status(
                f"WARNING: {name} is not on PATH; ASan executables will not start unless CMake copies it "
                "next to them. It lives next to the compiler-rt libraries (clang-cl --print-runtime-dir)."
            )
