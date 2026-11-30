#!/usr/bin/env python3
"""Run each CTest-registered native executable under LLDB, serially."""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Any

EXIT_RE = re.compile(r"Process\s+\d+\s+exited\s+with\s+status\s*=\s*(-?\d+)", re.IGNORECASE)


def properties_to_dict(properties: Any) -> dict[str, Any]:
    result: dict[str, Any] = {}
    if isinstance(properties, dict):
        return properties
    if isinstance(properties, list):
        for item in properties:
            if isinstance(item, dict) and "name" in item:
                result[str(item["name"])] = item.get("value")
    return result


def environment_items(value: Any) -> list[str]:
    if isinstance(value, str):
        return value.split(";") if value else []
    if isinstance(value, list):
        return [str(item) for item in value]
    return []


def truthy(value: Any) -> bool:
    if isinstance(value, bool):
        return value
    if isinstance(value, (int, float)):
        return value != 0
    return str(value).strip().upper() in {"1", "ON", "TRUE", "YES"}


def as_int(value: Any, default: int) -> int:
    try:
        return int(value)
    except (TypeError, ValueError):
        return default


def as_int_set(value: Any) -> set[int]:
    if value is None:
        return set()
    values = value if isinstance(value, list) else [value]
    result: set[int] = set()
    for item in values:
        try:
            result.add(int(item))
        except (TypeError, ValueError):
            pass
    return result


def resolve_executable(command_value: str, build_dir: Path) -> Path:
    candidate = Path(command_value)
    if candidate.is_absolute():
        return candidate.resolve()

    # CMake target commands are normally absolute, but preserve a fallback for
    # relative paths and Windows executables emitted without their suffix.
    names = [candidate.name]
    if candidate.suffix.lower() != ".exe":
        names.append(candidate.name + ".exe")
    roots = [build_dir, build_dir / "bin", build_dir / "bin" / "RelWithDebInfo"]
    for base in roots:
        for name in names:
            path = (base / candidate.parent / name).resolve()
            if path.is_file():
                return path
    return (build_dir / candidate).resolve()


def default_working_directory(test_name: str, build_dir: Path) -> Path:
    # CTest uses the CMAKE_CURRENT_BINARY_DIR of the directory that called
    # add_test() when WORKING_DIRECTORY was not explicitly set.
    if test_name == "coreverse_runtime_headless":
        return (build_dir / "engine" / "cpp" / "runtime").resolve()
    return (build_dir / "tests" / "cpp").resolve()


def process_exit_code(output: str) -> int | None:
    matches = EXIT_RE.findall(output)
    if matches:
        try:
            return int(matches[-1])
        except ValueError:
            return None
    return None


# A crash of lldb-server itself (not of the program under test) prints a stack
# trace of lldb-server.exe frames and loses the connection to the debuggee.
LLDB_SERVER_CRASH_RE = re.compile(r"lldb-server\.exe\+0x", re.IGNORECASE)


# lldb.exe itself dying while it starts (before the debuggee exists), e.g. because a DLL it
# loads lazily is missing: "could not load 'python3.dll'" followed by an lldb.exe stack dump.
LLDB_EXE_CRASH_RE = re.compile(r"lldb\.exe\+0x", re.IGNORECASE)


def debugger_infrastructure_crashed(output: str) -> bool:
    if LLDB_EXE_CRASH_RE.search(output) and "PLEASE submit a bug report" in output:
        return True
    return bool(LLDB_SERVER_CRASH_RE.search(output)) and (
        "PLEASE submit a bug report" in output or "lost connection" in output
    )


def python_runtime_directories() -> list[Path]:
    """Directories that may hold python3.dll, the stable-ABI Python DLL that LLVM 22+
    lldb.exe loads at start-up. lldb.exe dies with 0xC06D007E ("could not load 'python3.dll'")
    when no directory on PATH has it. The Python install manager (pythoncore-3.xx-64) and
    the "py" launcher do not put the interpreter directory on PATH, and uninstalling the
    old Python that happened to be on PATH is enough to trigger it."""
    candidates: list[Path] = []
    for value in (sys.base_prefix, sys.exec_prefix, str(Path(sys.executable).parent),
                  os.environ.get("PYTHONHOME", "")):
        if value:
            candidates.append(Path(value))
    result: list[Path] = []
    for directory in candidates:
        if (directory / "python3.dll").is_file() and directory not in result:
            result.append(directory)
    return result


def lldb_environment(base: dict[str, str]) -> tuple[dict[str, str], str]:
    """Environment for lldb (and so for the debuggee). The Python directory is APPENDED, so
    it can never shadow a DLL that was found earlier on PATH."""
    env = dict(base)
    directories = python_runtime_directories()
    if not directories:
        return env, "WARNING: python3.dll was not found next to " + sys.executable + "; lldb.exe may crash at start-up."
    current = env.get("PATH", "")
    known = {item.strip().strip('"').rstrip("\\/").lower() for item in current.split(os.pathsep)}
    added = [str(d) for d in directories if str(d).rstrip("\\/").lower() not in known]
    if added:
        env["PATH"] = os.pathsep.join([current, *added]) if current else os.pathsep.join(added)
    return env, "python3.dll directory for lldb: " + ", ".join(str(d) for d in directories)


def kill_process_tree(process: subprocess.Popen) -> None:  # type: ignore[type-arg]
    """Kill a process and its children (lldb, lldb-server, the debuggee).

    subprocess.run(timeout=...) only kills the direct child. A hung lldb run therefore
    left lldb-server.exe and the test executable (which holds the GPU / a window) behind.
    """
    if os.name == "nt":
        subprocess.run(
            ["taskkill", "/F", "/T", "/PID", str(process.pid)],
            check=False, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
    else:
        process.kill()


def run_with_timeout(
    command: list[str], working_dir: Path, env: dict[str, str], timeout_seconds: int
) -> tuple[int | None, str, bool]:
    """Run a command; returns (exit code or None, combined output, timed_out)."""
    process = subprocess.Popen(
        command,
        cwd=str(working_dir),
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        stdin=subprocess.DEVNULL,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    try:
        output, _ = process.communicate(timeout=timeout_seconds)
        return process.returncode, output or "", False
    except subprocess.TimeoutExpired:
        kill_process_tree(process)
        try:
            output, _ = process.communicate(timeout=30)
        except subprocess.TimeoutExpired:
            output = ""
        return None, output or "", True


# lldb --batch prints "Process <pid> launched: ..." only AFTER it has processed the
# launch event, which in the hanging runs never happens: the log of a hung swapchain test
# ends right after "(lldb) run", and editor_render_smoke even printed "editor smoke test:
# OK" before the timeout. So the missing "launched" line says nothing about whether the
# program ran. A timeout without any exit status is therefore always treated as a
# debugger hang (lldb-server stopped answering), never as a verdict on the program; the
# program itself is judged by the plain re-run without the debugger.
LAUNCHED_RE = re.compile(r"Process\s+\d+\s+launched", re.IGNORECASE)


def debugger_hung_after_launch(output: str) -> bool:
    return process_exit_code(output) is None


def lldb_timeout_seconds(ctest_timeout: Any) -> int:
    """Timeout of ONE LLDB session. The passing sessions finish in a few seconds, so the
    CTest TIMEOUT (+60 s) used before made every hung session cost three minutes.
    CV_LLDB_TIMEOUT overrides the default of 60 s."""
    default = min(60, max(30, as_int(ctest_timeout, 120) + 60))
    return max(10, as_int(os.environ.get("CV_LLDB_TIMEOUT"), default))


def run_without_debugger(
    executable: Path, arguments: list[str], working_dir: Path, env: dict[str, str], timeout_seconds: int
) -> tuple[int | None, str]:
    """Plain run of the same executable, used only after LLDB itself crashed or hung."""
    try:
        code, output, timed_out = run_with_timeout([str(executable), *arguments], working_dir, env, timeout_seconds)
    except OSError as exc:
        return None, f"could not launch: {exc}\n"
    if timed_out:
        return None, output + f"timed out after {timeout_seconds}s\n"
    return code, output


def main() -> int:
    if len(sys.argv) != 4:
        print("Usage: python run_ctest_under_lldb.py <build-dir> <ctest-json> <log-file>")
        return 2

    build_dir = Path(sys.argv[1]).resolve()
    json_path = Path(sys.argv[2]).resolve()
    log_path = Path(sys.argv[3]).resolve()
    lldb = shutil.which("lldb.exe") or shutil.which("lldb")
    if not lldb:
        print("ERROR: lldb.exe was not found on PATH.")
        return 2

    try:
        document = json.loads(json_path.read_text(encoding="utf-8-sig"))
    except (OSError, json.JSONDecodeError) as exc:
        print(f"ERROR: Could not read CTest JSON: {exc}")
        return 2

    tests = document.get("tests", [])
    if not isinstance(tests, list) or not tests:
        print("ERROR: CTest discovered zero tests; refusing a false-green run.")
        return 2

    log_path.parent.mkdir(parents=True, exist_ok=True)
    passed = failed = skipped = 0
    without_debugger: list[str] = []
    # CV_LLDB_STRICT=1: a test whose LLDB session crashed counts as failed even if
    # the plain run passes.
    strict = truthy(os.environ.get("CV_LLDB_STRICT", "0"))
    total = len(tests)
    base_env, python_note = lldb_environment(os.environ.copy())

    with log_path.open("w", encoding="utf-8", errors="replace") as log:
        log.write(f"LLDB executable: {lldb}\n")
        log.write(python_note + "\n")
        log.write(f"Build directory: {build_dir}\n")
        log.write(f"CTest tests discovered: {total}\n")
        log.write("Configuration: RelWithDebInfo\n")
        log.write("=" * 96 + "\n")

        for index, test in enumerate(tests, start=1):
            name = str(test.get("name", f"test-{index}"))
            command = test.get("command") or []
            props = properties_to_dict(test.get("properties") or [])

            if truthy(props.get("DISABLED", False)):
                skipped += 1
                log.write(f"\n[SKIP] [{index}/{total}] {name}: disabled by CTest\n")
                continue

            if not command:
                failed += 1
                log.write(f"\n[FAIL] [{index}/{total}] {name}: missing command in CTest JSON\n")
                continue

            executable = resolve_executable(str(command[0]), build_dir)
            if executable.suffix.lower() != ".exe":
                failed += 1
                log.write(f"\n[FAIL] [{index}/{total}] {name}: not a native .exe target: {command[0]!r}\n")
                continue
            if not executable.is_file():
                failed += 1
                log.write(f"\n[FAIL] [{index}/{total}] {name}: executable not found: {executable}\n")
                continue

            env = base_env.copy()
            for item in environment_items(props.get("ENVIRONMENT")):
                if "=" in item:
                    key, value = item.split("=", 1)
                    env[key] = value

            workdir_value = props.get("WORKING_DIRECTORY")
            if workdir_value:
                working_dir = Path(str(workdir_value))
                if not working_dir.is_absolute():
                    working_dir = (build_dir / working_dir).resolve()
            else:
                working_dir = default_working_directory(name, build_dir)

            if not working_dir.is_dir():
                failed += 1
                log.write(f"\n[FAIL] [{index}/{total}] {name}: working directory missing: {working_dir}\n")
                continue

            # Plain (debugger-free) runs keep the CTest limit; LLDB sessions get the short one.
            direct_timeout_seconds = max(30, as_int(props.get("TIMEOUT"), 120) + 60)
            timeout_seconds = lldb_timeout_seconds(props.get("TIMEOUT"))
            arguments = [str(item) for item in command[1:]]
            lldb_command = [
                lldb,
                "--no-lldbinit",
                "--batch",
                "-o", "run",
                "-o", "process status",
                "--",
                str(executable),
                *arguments,
            ]

            log.write(f"\n[{index}/{total}] {name}\n")
            log.write(f"working directory: {working_dir}\n")
            log.write(f"executable: {executable}\n")
            log.write(f"arguments: {arguments!r}\n")
            log.write(f"timeout: {timeout_seconds}s\n")
            log.flush()

            try:
                lldb_code, output, timed_out = run_with_timeout(lldb_command, working_dir, env, timeout_seconds)
                log.write(output)
                if output and not output.endswith("\n"):
                    log.write("\n")

                exit_code = process_exit_code(output)
                skip_codes = as_int_set(props.get("SKIP_RETURN_CODE"))
                will_fail = truthy(props.get("WILL_FAIL", False))

                if not timed_out and exit_code in skip_codes:
                    skipped += 1
                    log.write(f"[SKIP] {name}: exit code {exit_code} is configured as SKIP_RETURN_CODE\n")
                    continue

                process_ok = exit_code is not None and exit_code == 0
                if will_fail:
                    process_ok = exit_code is not None and exit_code != 0

                # A crash/stopped process usually has no normal exit-status
                # line. That must not be treated as success even when LLDB
                # itself returns zero after printing diagnostics.
                success = (not timed_out) and lldb_code == 0 and process_ok

                hung = timed_out and debugger_hung_after_launch(output)

                if not success and (hung or debugger_infrastructure_crashed(output)):
                    reason = (
                        f"LLDB produced no exit status within {timeout_seconds}s (the whole process tree was killed)"
                        if hung else "lldb-server crashed"
                    )
                    log.write(
                        f"[INFRA] {name}: {reason} (debugger problem, not a program result); "
                        "running the executable once without the debugger\n"
                    )
                    direct_code, direct_output = run_without_debugger(
                        executable, arguments, working_dir, env, direct_timeout_seconds
                    )
                    log.write(direct_output)
                    if direct_output and not direct_output.endswith("\n"):
                        log.write("\n")
                    direct_ok = direct_code is not None and (
                        direct_code != 0 if will_fail else direct_code == 0
                    )
                    if direct_ok and not strict:
                        passed += 1
                        without_debugger.append(name)
                        log.write(f"[PASS-NO-DEBUGGER] {name} (direct exit {direct_code}; LLDB failed)\n")
                    else:
                        failed += 1
                        log.write(f"[FAIL] {name} (direct exit {direct_code}; LLDB failed; strict={strict})\n")
                    continue

                if success:
                    passed += 1
                    log.write(f"[PASS] {name} (program exit {exit_code}; LLDB exit {lldb_code})\n")
                else:
                    failed += 1
                    log.write(f"[FAIL] {name} (program exit {exit_code}; LLDB exit {lldb_code})\n")
            except OSError as exc:
                failed += 1
                log.write(f"[FAIL] {name}: could not launch LLDB: {exc}\n")

        log.write("\n" + "=" * 96 + "\n")
        log.write(f"SUMMARY: {passed} passed, {failed} failed, {skipped} skipped; {total} discovered\n")
        if without_debugger:
            log.write(
                f"NOTE: {len(without_debugger)} test(s) passed only WITHOUT the debugger because lldb-server "
                "crashed: " + ", ".join(without_debugger) + "\n"
            )

    print(f"LLDB C++ tests: {passed} passed, {failed} failed, {skipped} skipped; {total} discovered")
    if without_debugger:
        print(f"WARNING: {len(without_debugger)} test(s) ran without the debugger (LLDB crashed or hung): " + ", ".join(without_debugger))
    print(f"Detailed log: {log_path}")
    return 0 if failed == 0 and passed + skipped == total else 1


if __name__ == "__main__":
    raise SystemExit(main())
