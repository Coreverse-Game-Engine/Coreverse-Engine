#!/usr/bin/env python3
"""Clean C++ validation runner for Coreverse Engine on Windows."""

from __future__ import annotations

import argparse
import json
import os
import shutil
import stat
import subprocess
import sys
import time
import xml.etree.ElementTree as ET
from dataclasses import dataclass
from pathlib import Path
from typing import Sequence


CONFIG = "RelWithDebInfo"
TRIPLET = "x64-windows-static"
GENERATOR = "Ninja Multi-Config"
PHASES = (
    ("lldb", "LLDB"),
    ("asan", "AddressSanitizer"),
    ("ubsan", "UndefinedBehaviorSanitizer"),
)


@dataclass
class PhaseResult:
    name: str
    configured: bool = False
    built: bool = False
    tested: bool = False
    test_count: int = 0
    failures: int = 0
    skipped: int = 0
    detail: str = ""

    @property
    def ok(self) -> bool:
        return self.configured and self.built and self.tested and self.failures == 0


def print_status(message: str) -> None:
    print(message, flush=True)


def _clear_readonly_and_retry(function, path, _excinfo) -> None:  # type: ignore[no-untyped-def]
    """rmtree error handler: git marks pack/idx files read-only (WinError 5)."""
    try:
        os.chmod(path, stat.S_IWRITE | stat.S_IREAD)
        function(path)
    except OSError:
        # Re-raised by the caller's retry loop.
        raise


def remove_tree(path: Path) -> None:
    """Delete a directory tree on Windows.

    shutil.rmtree fails with "[WinError 5] Access denied" on read-only files such as
    the .git/objects/pack/*.idx of FetchContent checkouts (_deps/corrosion-src), and
    can fail briefly while a virus scanner or indexer still holds a file. The
    read-only attribute is cleared, the delete is retried, and as a last resort
    cmd's rmdir is used.
    """
    last_error: OSError | None = None
    for attempt in range(5):
        try:
            shutil.rmtree(path, onerror=_clear_readonly_and_retry)
            return
        except OSError as exc:
            last_error = exc
            if not path.exists():
                return
            time.sleep(0.5 * (attempt + 1))
    if os.name == "nt" and path.exists():
        subprocess.run(["cmd", "/c", "attrib", "-r", "/s", "/d", str(path) + "\\*"], check=False,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        subprocess.run(["cmd", "/c", "rmdir", "/s", "/q", str(path)], check=False,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if path.exists():
        raise OSError(f"could not delete {path}: {last_error}. Close programs that use it "
                      "(editor, Explorer, running tests) and retry.")


def which_tool(name: str) -> str | None:
    """Absolute path of a tool on PATH, WITHOUT following symlinks.

    Path.resolve() must not be used here: rustup installs cargo.exe / rustc.exe / ... as
    links to rustup.exe and decides what to do from the name it was started under.
    Resolving the link starts the proxy as "rustup", which is why tool_versions.log
    showed the rustup banner ("This is the version for the rustup toolchain manager")
    for both cargo and rustc instead of their versions.
    """
    found = shutil.which(name)
    return os.path.abspath(found) if found else None


def vcpkg_registered_but_missing(installed: Path) -> list[str]:
    """Packages that vcpkg's database lists as installed but whose files are gone.

    In manifest mode vcpkg keeps its database inside the installed directory:
    <installed>/vcpkg/info/<port>_<version>_<triplet>.list names every file of a package.
    Deleting only <installed>/<triplet>/ (what this runner used to do) leaves the database
    behind, so the next configure printed "The following packages are already installed"
    after 0.8 ms, installed nothing, and find_package(VulkanHeaders) then found an empty
    tree. A non-empty result means the directory must be removed as a whole.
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
        # The first entry that is not a directory (directories end with "/").
        first_file = next((ln.strip() for ln in lines if ln.strip() and not ln.strip().endswith("/")), None)
        if first_file and not (installed / first_file).exists():
            broken.append(list_file.stem)
    return broken


def prepare_vcpkg_installed(root: Path, clean: bool) -> None:
    """Make <root>/vcpkg_installed consistent before CMake runs vcpkg.

    By default the directory is KEPT: vcpkg is incremental and only builds what is
    missing (qtbase alone takes a long time). It is removed as a whole, database
    included, when --clean-vcpkg is given or when the database and the files disagree.
    """
    installed = root / "vcpkg_installed"
    if not installed.exists():
        return
    if clean:
        print_status(f"Cleaning (--clean-vcpkg): {installed}")
        remove_tree(installed)
        return
    broken = vcpkg_registered_but_missing(installed)
    if broken:
        shown = ", ".join(broken[:5]) + (" ..." if len(broken) > 5 else "")
        print_status(
            f"vcpkg_installed is inconsistent: {len(broken)} package(s) are registered but their files "
            f"are missing ({shown}). Removing the whole directory so that vcpkg reinstalls everything."
        )
        remove_tree(installed)


def path_arg(path: Path) -> str:
    # Forward slashes are accepted by CMake on Windows and avoid escape issues.
    return path.resolve().as_posix()


def tail_text(path: Path, lines: int = 35) -> str:
    try:
        content = path.read_text(encoding="utf-8", errors="replace").splitlines()
        return "\n".join(content[-lines:])
    except OSError:
        return "(log file unavailable)"


def run_logged(
    command: Sequence[str],
    log_path: Path,
    *,
    cwd: Path,
    env: dict[str, str],
) -> int:
    log_path.parent.mkdir(parents=True, exist_ok=True)
    with log_path.open("w", encoding="utf-8", errors="replace") as log:
        log.write("COMMAND: " + subprocess.list2cmdline(list(command)) + "\n")
        log.write(f"CWD: {cwd}\n")
        log.write("=" * 96 + "\n")
        log.flush()
        try:
            completed = subprocess.run(
                list(command),
                cwd=str(cwd),
                env=env,
                stdout=log,
                stderr=subprocess.STDOUT,
                stdin=subprocess.DEVNULL,
                check=False,
            )
            log.write(f"\nEXIT CODE: {completed.returncode}\n")
            return completed.returncode
        except OSError as exc:
            log.write(f"\nPROCESS START ERROR: {exc}\n")
            return 127


def run_capture(command: Sequence[str], env: dict[str, str], cwd: Path) -> tuple[int, str]:
    try:
        completed = subprocess.run(
            list(command),
            cwd=str(cwd),
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            stdin=subprocess.DEVNULL,
            text=True,
            encoding="utf-8",
            errors="replace",
            check=False,
        )
        return completed.returncode, completed.stdout or ""
    except OSError as exc:
        return 127, str(exc)


def discover_msvc_toolset(env: dict[str, str]) -> tuple[str | None, Path | None, str | None]:
    """Find MSVC even when the Developer Prompt omitted VCToolsInstallDir.

    The initialized x64 Developer Prompt normally exposes cl.exe on PATH and
    populates INCLUDE/LIB.  VCToolsInstallDir is useful metadata, but it is not
    the authoritative indication that the shell is initialized.  Derive it
    from the selected cl.exe when it is absent.
    """
    toolset_dir: Path | None = None
    tools_install_dir = env.get("VCToolsInstallDir", "").strip().strip('"')

    if tools_install_dir:
        candidate = Path(tools_install_dir)
        if candidate.is_dir():
            toolset_dir = candidate.resolve()

    cl_path_text = shutil.which("cl.exe", path=env.get("PATH"))

    # If cl.exe is not on PATH but VCToolsInstallDir is known, search the
    # standard MSVC host/target tool locations and add the selected directory.
    if not cl_path_text and toolset_dir:
        for relative in (
            Path("bin/Hostx64/x64/cl.exe"),
            Path("bin/Hostx86/x64/cl.exe"),
            Path("bin/Hostx64/x86/cl.exe"),
            Path("bin/Hostx86/x86/cl.exe"),
        ):
            candidate = toolset_dir / relative
            if candidate.is_file():
                cl_path_text = str(candidate)
                env["PATH"] = os.pathsep.join([str(candidate.parent), env.get("PATH", "")])
                break

    if cl_path_text:
        cl_path = Path(cl_path_text).resolve()
        # Typical layout: VC/Tools/MSVC/<version>/bin/Hostx64/x64/cl.exe.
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

    # VCToolsInstallDir can be missing in some customized Developer Prompts.
    # Do not fail on that variable alone: require an actual MSVC compiler.
    return None, toolset_dir, tools_install_dir or None


def check_prerequisites(root: Path, env: dict[str, str], logs: Path) -> tuple[bool, dict[str, str]]:
    if os.name != "nt":
        print_status("ERROR: This runner is intended for Windows CMD.")
        return False, {}

    cl_path, msvc_toolset_dir, original_vctools_dir = discover_msvc_toolset(env)
    if not cl_path:
        print_status("ERROR: MSVC cl.exe was not found on PATH or under VCToolsInstallDir.")
        print_status("Open 'Visual Studio 2026 Developer Command Prompt (x64)' and verify: where cl.exe")
        return False, {}

    missing_msvc_env = [name for name in ("INCLUDE", "LIB") if not env.get(name)]
    if missing_msvc_env:
        print_status("ERROR: MSVC compiler was found, but its environment is incomplete: " + ", ".join(missing_msvc_env))
        print_status("The x64 Developer Prompt must initialize INCLUDE and LIB. Run vcvarsall.bat x64, then retry.")
        return False, {"cl.exe": cl_path}

    if original_vctools_dir is None and msvc_toolset_dir is not None:
        print_status("MSVC environment: VCToolsInstallDir was absent; derived from cl.exe.")
        print_status(f"MSVC toolset: {msvc_toolset_dir}")

    tools = [
        "cmake",
        "ctest",
        "ninja",
        "clang-cl",
        "lldb",
        "cargo",
        "rustc",
        "cbindgen",
        "mt.exe",
    ]
    resolved: dict[str, str] = {}
    missing: list[str] = []
    for tool in tools:
        found = which_tool(tool)
        if found:
            resolved[tool] = found
        else:
            missing.append(tool)

    resolved["cl.exe"] = cl_path

    if missing:
        print_status("ERROR: These tools are not on PATH: " + ", ".join(missing))
        print_status("Open the Visual Studio x64 Developer Command Prompt and check PATH.")
        return False, resolved

    if not env.get("VCToolsInstallDir"):
        print_status("ERROR: VCToolsInstallDir is not set.")
        print_status("Run this from the Visual Studio x64 Developer Command Prompt.")
        return False, resolved

    vcpkg_dir = root / "third_party" / "vcpkg"
    toolchain = vcpkg_dir / "scripts" / "buildsystems" / "vcpkg.cmake"
    if not toolchain.is_file():
        print_status(f"ERROR: Project vcpkg toolchain is missing: {toolchain}")
        print_status("Run: git submodule update --init --recursive")
        return False, resolved

    vcpkg_exe = vcpkg_dir / "vcpkg.exe"
    if not vcpkg_exe.is_file():
        print_status(f"ERROR: Project-local vcpkg.exe is missing: {vcpkg_exe}")
        print_status("Run third_party\\vcpkg\\bootstrap-vcpkg.bat -disableMetrics")
        return False, resolved

    if not (root / "CMakeLists.txt").is_file():
        print_status("ERROR: Runner is not next to the repository-root CMakeLists.txt.")
        return False, resolved

    # Record exact tool versions and resolved executable paths for diagnostics.
    version_commands = [
        ("cmake", [resolved["cmake"], "--version"]),
        ("ctest", [resolved["ctest"], "--version"]),
        ("ninja", [resolved["ninja"], "--version"]),
        ("clang-cl", [resolved["clang-cl"], "--version"]),
        ("lldb", [resolved["lldb"], "--version"]),
        ("cargo", [resolved["cargo"], "--version"]),
        ("rustc", [resolved["rustc"], "--version"]),
        ("cbindgen", [resolved["cbindgen"], "--version"]),
    ]
    with (logs / "tool_versions.log").open("w", encoding="utf-8") as out:
        out.write(f"Python: {sys.version}\n")
        out.write(f"cl.exe: {resolved['cl.exe']}\n")
        out.write(f"VCToolsInstallDir: {env.get('VCToolsInstallDir', '(not provided by Developer Prompt)')}\n")
        out.write(f"VCToolsVersion: {env.get('VCToolsVersion', '(not set)')}\n")
        out.write(f"VCINSTALLDIR: {env.get('VCINSTALLDIR', '(not set)')}\n")
        out.write(f"VSINSTALLDIR: {env.get('VSINSTALLDIR', '(not set)')}\n")
        out.write(f"INCLUDE is set: {bool(env.get('INCLUDE'))}\n")
        out.write(f"LIB is set: {bool(env.get('LIB'))}\n")
        out.write(f"mt.exe: {resolved['mt.exe']}\n\n")
        for name, command in version_commands:
            code, text = run_capture(command, env, root)
            out.write(f"===== {name} (exit {code}) =====\n{text}\n")

    return True, resolved


def find_on_path(file_name: str, search_path: str) -> str | None:
    """Look a file up in a PATH string.

    shutil.which() cannot be used for DLLs on Windows: it only matches names that already
    end in a PATHEXT extension (.EXE, .BAT, ...) and otherwise appends those extensions, so
    "clang_rt.asan_dynamic-x86_64.dll" is never found even when its directory is on PATH.
    """
    for directory in search_path.split(os.pathsep):
        directory = directory.strip().strip('"')
        if directory and (Path(directory) / file_name).is_file():
            return str(Path(directory) / file_name)
    return None


def build_environment(root: Path, env: dict[str, str], tools: dict[str, str]) -> dict[str, str]:
    result = env.copy()
    triplet_bin = root / "vcpkg_installed" / TRIPLET / "bin"
    result["PATH"] = os.pathsep.join([str(triplet_bin), result.get("PATH", "")])
    # The validation layer directory is not guessed here: it only exists once vcpkg has
    # installed the "vulkan-validation" feature, so the layer is looked up after
    # configure (see apply_validation_layer_env).
    result.pop("VK_LAYER_PATH", None)
    result["CV_REQUIRE_VALIDATION"] = "1"
    # OBS Studio's implicit Vulkan layer (graphics-hook) is loaded into every Vulkan
    # process; with it, lldb-server crashed (0xC0000005) in every swapchain test.
    result["DISABLE_VULKAN_OBS_CAPTURE"] = "1"

    # Clang's ASan runtime DLL and symbolizer are not necessarily on PATH. Since LLVM 19 the
    # DLL (clang_rt.asan_dynamic-x86_64.dll) is needed for /MT builds as well.
    clang_code, clang_runtime = run_capture(
        [tools["clang-cl"], "--print-runtime-dir"], result, root
    )
    if clang_code == 0 and clang_runtime.strip():
        runtime_dir = Path(clang_runtime.strip().splitlines()[-1].strip().strip('"'))
        if runtime_dir.is_dir():
            result["PATH"] = os.pathsep.join([str(runtime_dir), result["PATH"]])

    symbolizer = shutil.which("llvm-symbolizer.exe", path=result.get("PATH"))
    if symbolizer:
        result["ASAN_SYMBOLIZER_PATH"] = symbolizer

    return result


def cmake_common_args(root: Path, build_dir: Path, mt_path: str) -> list[str]:
    toolchain = root / "third_party" / "vcpkg" / "scripts" / "buildsystems" / "vcpkg.cmake"
    installed = root / "vcpkg_installed"
    return [
        "-S", path_arg(root),
        "-B", path_arg(build_dir),
        "-G", GENERATOR,
        "-DCMAKE_C_COMPILER=clang-cl",
        "-DCMAKE_CXX_COMPILER=clang-cl",
        f"-DCMAKE_TOOLCHAIN_FILE={path_arg(toolchain)}",
        "-DCMAKE_EXPORT_COMPILE_COMMANDS=ON",
        "-DVCPKG_MANIFEST_MODE=ON",
        f"-DVCPKG_MANIFEST_DIR={path_arg(root)}",
        f"-DVCPKG_INSTALLED_DIR={path_arg(installed)}",
        f"-DVCPKG_TARGET_TRIPLET={TRIPLET}",
        "-DVCPKG_MANIFEST_FEATURES=vulkan-validation",
        # Match compiler-rt UBSan's static Release CRT on Windows.
        "-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded",
        f"-DCMAKE_MT:FILEPATH={path_arg(Path(mt_path))}",
        "-DBUILD_EDITOR=ON",
        "-DBUILD_RENDERER=ON",
        "-DBUILD_RUNTIME=ON",
        "-DBUILD_TESTS=ON",
        "-DRENDERER_FORCE_VALIDATION=ON",
    ]


LAYER_MANIFEST = "VkLayer_khronos_validation.json"


def find_validation_layer(root: Path, env: dict[str, str], logs: Path, phase: str) -> Path | None:
    """Locate the Vulkan validation layer manifest after vcpkg has installed it.

    The Vulkan loader does not search the vcpkg tree on Windows, so the directory
    has to be given to it (VK_ADD_LAYER_PATH). The result and everything that
    explains a miss is written to logs/<phase>_vulkan_layer.log.
    """
    installed = root / "vcpkg_installed" / TRIPLET
    candidates: list[Path] = []
    if installed.is_dir():
        candidates.extend(installed.rglob(LAYER_MANIFEST))
    sdk = env.get("VULKAN_SDK", "").strip()
    if sdk:
        for sub in ("Bin", "bin", "Config", "etc/vulkan/explicit_layer.d"):
            manifest = Path(sdk) / sub / LAYER_MANIFEST
            if manifest.is_file():
                candidates.append(manifest)

    lines = [f"Layer manifest search under {installed} (and %VULKAN_SDK%={sdk or '(unset)'})"]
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
        # Prefer a manifest whose library exists, and release over debug.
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
            ".dll. If it only built a static library for this triplet, install the LunarG Vulkan SDK "
            "(it registers the layer with the loader) or provide the layer through x64-windows."
        )
    (logs / f"{phase}_vulkan_layer.log").write_text("\n".join(lines) + "\n", encoding="utf-8")
    return chosen


def apply_validation_layer_env(root: Path, env: dict[str, str], logs: Path, phase: str) -> None:
    layer_dir = find_validation_layer(root, env, logs, phase)
    env.pop("VK_LAYER_PATH", None)
    if layer_dir is not None:
        env["VK_ADD_LAYER_PATH"] = str(layer_dir)
        print_status(f"  Vulkan validation layer directory: {layer_dir}")
    else:
        print_status(
            f"  WARNING: Vulkan validation layer not found; GPU tests will fail with "
            f"CV_REQUIRE_VALIDATION. See {logs / (phase + '_vulkan_layer.log')}"
        )


def configure_phase(
    phase: str,
    build_dir: Path,
    root: Path,
    logs: Path,
    env: dict[str, str],
    tools: dict[str, str],
) -> bool:
    args = [tools["cmake"], *cmake_common_args(root, build_dir, tools["mt.exe"])]
    # Sanitizers go through the project's CV_SANITIZE option (cmake/Sanitizers.cmake),
    # not through CMAKE_*_FLAGS / CMAKE_*_LINKER_FLAGS: CMake links with lld-link, which
    # ignores -fsanitize (no runtime gets linked), a CMAKE_CXX_FLAGS on the command line
    # replaces CMake's defaults (/EHsc), and the compiler check in project() would
    # already fail to link.
    if phase == "asan":
        args.append("-DCV_SANITIZE=address")
    elif phase == "ubsan":
        args.append("-DCV_SANITIZE=undefined")

    log_path = logs / f"{phase}_configure.log"
    return_code = run_logged(args, log_path, cwd=root, env=env)
    if return_code != 0:
        print_status(f"  CONFIGURE FAILED. See {log_path}")
        print_status(tail_text(log_path))
        return False
    return True


def build_phase(
    phase: str,
    build_dir: Path,
    root: Path,
    logs: Path,
    env: dict[str, str],
    tools: dict[str, str],
) -> bool:
    command = [
        tools["cmake"],
        "--build", path_arg(build_dir),
        "--config", CONFIG,
        "--parallel",
        "--verbose",
        # Ninja: -k 0 keeps going after a failed target, so one run reports every link
        # error instead of only the first few (the build used to stop at 3-4 of 150 steps).
        "--", "-k", "0",
    ]
    log_path = logs / f"{phase}_build.log"
    return_code = run_logged(command, log_path, cwd=root, env=env)
    if return_code != 0:
        print_status(f"  BUILD FAILED. See {log_path}")
        print_status(tail_text(log_path))
        return False
    return True


def parse_ctest_xml(xml_path: Path) -> tuple[int, int, int, int]:
    try:
        root = ET.parse(xml_path).getroot()
        return (
            int(root.attrib.get("tests", "0")),
            int(root.attrib.get("failures", "0")),
            int(root.attrib.get("errors", "0")),
            int(root.attrib.get("skipped", "0")),
        )
    except (OSError, ET.ParseError, ValueError):
        return 0, 1, 0, 0


def diagnose_loader_failure(
    phase: str, build_dir: Path, console_log: Path, logs: Path, env: dict[str, str]
) -> None:
    """0xC0000139 (entry point not found) / 0xC0000135 (DLL not found) are reported by CTest
    without saying WHICH DLL. List every copy of the ASan runtime the loader could pick."""
    try:
        text = console_log.read_text(encoding="utf-8", errors="replace").lower()
    except OSError:
        return
    if "0xc0000139" not in text and "0xc0000135" not in text:
        return
    name = "clang_rt.asan_dynamic-x86_64.dll"
    lines = [f"Loader failure in phase '{phase}' (0xC0000139 = entry point not found, 0xC0000135 = DLL not found)."]
    lines.append("Search order of the loader: executable directory first, then System32, then PATH.")
    directories = [build_dir / "bin", *[Path(p.strip().strip('"')) for p in env.get("PATH", "").split(os.pathsep) if p.strip()]]
    seen: set[str] = set()
    for directory in directories:
        candidate = directory / name
        key = str(candidate).lower()
        if key in seen:
            continue
        seen.add(key)
        if candidate.is_file():
            info = candidate.stat()
            lines.append(f"  {candidate}  ({info.st_size} bytes, modified {time.strftime('%Y-%m-%d %H:%M', time.localtime(info.st_mtime))})")
    if len(lines) == 2:
        lines.append(f"  {name} was not found in the build bin directory or on PATH.")
    (logs / f"{phase}_loader_diagnosis.log").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print_status("\n".join(lines))


def run_ctest_phase(
    phase: str,
    build_dir: Path,
    root: Path,
    logs: Path,
    env: dict[str, str],
    tools: dict[str, str],
) -> tuple[bool, int, int, int]:
    output_log = logs / f"{phase}_ctest.log"
    xml_report = logs / f"{phase}_ctest.xml"
    console_log = logs / f"{phase}_ctest_console.log"
    command = [
        tools["ctest"],
        "--test-dir", path_arg(build_dir),
        "-C", CONFIG,
        "--output-on-failure",
        "--no-tests=error",
        "--parallel", "1",
        "--timeout", "180",
        "--output-log", path_arg(output_log),
        "--output-junit", path_arg(xml_report),
    ]
    return_code = run_logged(command, console_log, cwd=root, env=env)
    count, failures, errors, skipped = parse_ctest_xml(xml_report)
    ok = return_code == 0 and count > 0 and failures == 0 and errors == 0
    if not ok:
        diagnose_loader_failure(phase, build_dir, console_log, logs, env)
        print_status(f"  CTEST FAILED or incomplete. See {console_log} and {output_log}")
        print_status(tail_text(console_log))
    return ok, count, failures + errors, skipped


def run_lldb_phase(
    build_dir: Path,
    root: Path,
    logs: Path,
    env: dict[str, str],
    tools: dict[str, str],
) -> tuple[bool, int, int, int]:
    json_path = logs / "lldb_ctest_tests.json"
    discovery_log = logs / "lldb_ctest_discovery.log"
    discovery = [
        tools["ctest"], "--test-dir", path_arg(build_dir), "-C", CONFIG,
        "--show-only=json-v1",
    ]
    code = run_logged(discovery, discovery_log, cwd=root, env=env)
    if code != 0:
        print_status(f"  CTEST DISCOVERY FAILED. See {discovery_log}")
        return False, 0, 1, 0

    # The JSON is generated by CTest itself; stdout is captured directly, with
    # no CMD or shell interpretation of paths, arguments, or parentheses.
    capture_code, json_text = run_capture(discovery, env, root)
    if capture_code != 0:
        return False, 0, 1, 0
    try:
        document = json.loads(json_text)
        test_count = len(document.get("tests", []))
    except (json.JSONDecodeError, TypeError):
        return False, 0, 1, 0
    if test_count == 0:
        print_status("  CTest discovered zero tests; refusing a false-green result.")
        return False, 0, 1, 0
    json_path.write_text(json_text, encoding="utf-8")

    helper = root / "run_ctest_under_lldb.py"
    if not helper.is_file():
        print_status(f"  Missing LLDB helper: {helper}")
        return False, test_count, 1, 0

    detailed_log = logs / "lldb_under_lldb.log"
    runner_log = logs / "lldb_runner_console.log"
    command = [
        sys.executable, str(helper), path_arg(build_dir),
        path_arg(json_path), path_arg(detailed_log),
    ]
    code = run_logged(command, runner_log, cwd=root, env=env)
    result_summary = tail_text(runner_log, lines=10)
    print_status(result_summary)

    passed, failed, skipped, discovered = read_lldb_summary(detailed_log)
    # If the helper could not produce a summary, do not treat the phase as green.
    if discovered == 0:
        return False, test_count, 1, 0
    return code == 0 and failed == 0 and passed + skipped == discovered, discovered, failed, skipped


def read_lldb_summary(log_path: Path) -> tuple[int, int, int, int]:
    import re

    try:
        text = log_path.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return 0, 1, 0, 0
    match = re.search(
        r"SUMMARY:\s*(\d+)\s+passed,\s*(\d+)\s+failed,\s*(\d+)\s+skipped;\s*(\d+)\s+discovered",
        text,
    )
    if not match:
        return 0, 1, 0, 0
    return tuple(int(part) for part in match.groups())  # type: ignore[return-value]


def write_summary(logs: Path, results: list[PhaseResult], started: float) -> bool:
    elapsed = time.monotonic() - started
    all_ok = all(result.ok for result in results)
    lines = [
        "Coreverse Engine - C++ validation summary",
        f"Configuration: {CONFIG}",
        f"Generator: {GENERATOR}",
        f"Compiler: clang-cl",
        f"vcpkg triplet / CRT: {TRIPLET} / /MT",
        f"Elapsed: {elapsed:.1f} seconds",
        "",
    ]
    for result in results:
        status = "PASS" if result.ok else "FAIL / INCOMPLETE"
        lines.append(
            f"{result.name.upper()}: {status} | configured={result.configured} "
            f"built={result.built} tested={result.tested} "
            f"tests={result.test_count} failures={result.failures} skipped={result.skipped}"
        )
        if result.detail:
            lines.append(f"  Detail: {result.detail}")
    lines.extend(["", "FINAL: " + ("ALL PHASES PASSED" if all_ok else "ONE OR MORE PHASES FAILED OR WERE INCOMPLETE")])
    (logs / "summary.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")
    return all_ok


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Coreverse Engine C++ validation (LLDB, ASan, UBSan).")
    parser.add_argument(
        "--phase",
        action="append",
        choices=[name for name, _ in PHASES],
        help="run only this phase (repeatable); default: all phases",
    )
    parser.add_argument(
        "--clean-vcpkg",
        action="store_true",
        help="delete the whole vcpkg_installed directory first (full dependency rebuild)",
    )
    return parser.parse_args(argv)


def main() -> int:
    args = parse_args()
    root = Path(__file__).resolve().parent
    logs = root / "logs"
    build_root = root / "build"
    started = time.monotonic()

    print_status("Coreverse Engine C++ validation")
    print_status(f"Repository: {root}")
    print_status("The CMD file only launches Python; command parsing is handled without CMD blocks.")

    # Verify the repository and toolchain before removing any existing output.
    if not (root / "CMakeLists.txt").is_file():
        print_status("ERROR: Place the runner files next to the repository-root CMakeLists.txt.")
        return 2

    logs.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    ready, tools = check_prerequisites(root, env, logs)
    if not ready:
        print_status(f"See prerequisite details in: {logs}")
        return 2

    env = build_environment(root, env, tools)

    # Clean only this runner's build trees and logs; regular build presets stay untouched.
    for path in [
        build_root / "validation-lldb",
        build_root / "validation-asan",
        build_root / "validation-ubsan",
    ]:
        if path.exists():
            print_status(f"Cleaning: {path}")
            remove_tree(path)

    # vcpkg_installed is shared and is kept between runs (see prepare_vcpkg_installed);
    # deleting only its <triplet> folder, as this runner used to, leaves vcpkg's database
    # behind and breaks every following configure.
    prepare_vcpkg_installed(root, args.clean_vcpkg)
    if logs.exists():
        remove_tree(logs)
    logs.mkdir(parents=True, exist_ok=True)

    # Recreate version report after log cleanup.
    _, _ = check_prerequisites(root, env, logs)
    (logs / "summary.txt").write_text(
        "Coreverse Engine C++ validation started\n"
        f"Repository: {root}\n"
        f"Configuration: {CONFIG}\n"
        f"Generator: {GENERATOR}\n"
        f"Triplet: {TRIPLET}\n\n",
        encoding="utf-8",
    )

    results: list[PhaseResult] = []
    selected = set(args.phase or [name for name, _ in PHASES])
    phases = [(name, display) for name, display in PHASES if name in selected]
    total = len(phases)

    if "asan" in selected and not find_on_path("clang_rt.asan_dynamic-x86_64.dll", env.get("PATH", "")):
        print_status(
            "WARNING: clang_rt.asan_dynamic-x86_64.dll is not on PATH; ASan executables will not start. "
            "It lives next to the compiler-rt libraries (clang-cl --print-runtime-dir)."
        )

    for phase, display_name in phases:
        result = PhaseResult(name=display_name)
        results.append(result)
        build_dir = build_root / f"validation-{phase}"

        print_status("")
        print_status(f"[{len(results)}/{total}] {display_name}: configure")
        result.configured = configure_phase(phase, build_dir, root, logs, env, tools)
        if not result.configured:
            result.detail = "CMake configure failed; see configure log."
            continue

        print_status(f"[{len(results)}/{total}] {display_name}: build all CMake targets")
        result.built = build_phase(phase, build_dir, root, logs, env, tools)
        if not result.built:
            result.detail = "Build failed; see build log."
            continue

        print_status(f"[{len(results)}/{total}] {display_name}: execute the complete CTest suite")
        phase_env = env.copy()
        apply_validation_layer_env(root, phase_env, logs, phase)
        phase_env.pop("ASAN_OPTIONS", None)
        phase_env.pop("UBSAN_OPTIONS", None)
        if phase == "asan":
            phase_env["ASAN_OPTIONS"] = "halt_on_error=1:abort_on_error=1:detect_leaks=0:symbolize=1:print_summary=1"
        elif phase == "ubsan":
            phase_env["UBSAN_OPTIONS"] = "print_stacktrace=1:halt_on_error=1"
        if phase == "lldb":
            ok, count, failures, skipped = run_lldb_phase(
                build_dir, root, logs, phase_env, tools
            )
        else:
            ok, count, failures, skipped = run_ctest_phase(
                phase, build_dir, root, logs, phase_env, tools
            )
        result.tested = ok
        result.test_count = count
        result.failures = failures
        result.skipped = skipped
        if not ok:
            result.detail = "One or more tests failed, were skipped unexpectedly, or test execution was incomplete."

    all_ok = write_summary(logs, results, started)
    print_status("")
    print_status(("ALL SELECTED PHASES PASSED." if all_ok else "ONE OR MORE PHASES FAILED OR WERE INCOMPLETE."))
    print_status(f"Summary: {logs / 'summary.txt'}")
    print_status(f"Logs: {logs}")
    return 0 if all_ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
