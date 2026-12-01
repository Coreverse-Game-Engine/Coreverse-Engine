"""Run every CTest-registered native test executable under a debugger (lldb or gdb).

Serial on purpose: the tests use the GPU and a window. A debugger session that crashes or
hangs is a debugger problem, not a verdict on the program, so such a test is re-run once
WITHOUT the debugger and judged by that run (reported as PASS-NO-DEBUGGER).
"""

from __future__ import annotations

import os
import re
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from .common import IS_WINDOWS, append_path, run_with_timeout

LLDB_EXIT_RE = re.compile(r"Process\s+\d+\s+exited\s+with\s+status\s*=\s*(-?\d+)", re.IGNORECASE)
GDB_EXIT_NORMAL_RE = re.compile(r"\[Inferior\s+\d+\s+\(process\s+\d+\)\s+exited normally\]")
GDB_EXIT_CODE_RE = re.compile(r"\[Inferior\s+\d+\s+\(process\s+\d+\)\s+exited with code\s+([0-7]+)\]")
GDB_INFRA_MARKERS = (
    "ptrace: Operation not permitted",
    "Could not trace the inferior process",
    "Cannot create process",
    "Unable to find Mach task port",   # macOS without developer tools permission
)


@dataclass(frozen=True)
class Backend:
    """How one debugger is started and how its output is read."""

    name: str                 # "lldb" | "gdb"
    executable: str
    trust_exit_code: bool     # lldb --batch: 0 when the session ran; gdb --batch: not reliable

    def command(self, executable: Path, arguments: list[str]) -> list[str]:
        if self.name == "lldb":
            return [self.executable, "--no-lldbinit", "--batch", "-o", "run", "-o", "process status",
                    "--", str(executable), *arguments]
        # gdb's batch exit code is that of the LAST command, and `bt` after a normal exit fails
        # ("No stack."), so the exit code is not used for gdb; the exit line of the inferior is.
        return [self.executable, "--batch", "-nx", "-ex", "set pagination off", "-ex", "set confirm off",
                "-ex", "run", "-ex", "bt", "--args", str(executable), *arguments]

    def exit_status(self, output: str) -> int | None:
        if self.name == "lldb":
            matches = LLDB_EXIT_RE.findall(output)
            return int(matches[-1]) if matches else None
        if GDB_EXIT_NORMAL_RE.search(output):
            return 0
        matches = GDB_EXIT_CODE_RE.findall(output)
        return int(matches[-1], 8) if matches else None   # gdb prints the code in octal

    def infrastructure_crashed(self, output: str) -> bool:
        """The debugger (or its server) died; says nothing about the program."""
        if self.name == "lldb":
            lowered = output.lower()
            return "PLEASE submit a bug report" in output or (
                "lost connection" in lowered and "lldb-server" in lowered
            )
        return any(marker in output for marker in GDB_INFRA_MARKERS)


# --------------------------------------------------------------------------- environment

def python_runtime_directories() -> list[Path]:
    """Directories holding python3.dll, the stable-ABI DLL that LLVM 22+ lldb.exe loads at
    start-up. lldb.exe dies with 0xC06D007E ("could not load 'python3.dll'") when no directory on
    PATH has it; the Python install manager does not put its directory on PATH."""
    import sys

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


def debugger_environment(backend: Backend, base: dict[str, str]) -> tuple[dict[str, str], str]:
    """Environment for the debugger (and so for the debuggee)."""
    env = dict(base)
    if not (IS_WINDOWS and backend.name == "lldb"):
        return env, ""
    directories = python_runtime_directories()
    if not directories:
        import sys
        return env, f"WARNING: python3.dll was not found next to {sys.executable}; lldb.exe may crash at start-up."
    known = {item.strip().strip('"').rstrip("\\/").lower() for item in env.get("PATH", "").split(os.pathsep)}
    for directory in directories:
        if str(directory).rstrip("\\/").lower() not in known:
            append_path(env, directory)   # appended: can never shadow a DLL found earlier
    return env, "python3.dll directory for lldb: " + ", ".join(str(d) for d in directories)


# --------------------------------------------------------------------------- ctest properties

def properties_to_dict(properties: Any) -> dict[str, Any]:
    if isinstance(properties, dict):
        return properties
    result: dict[str, Any] = {}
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


def resolve_executable(command_value: str, build_dir: Path, exe_suffix: str, config: str) -> Path:
    candidate = Path(command_value)
    if candidate.is_absolute():
        return candidate.resolve()
    names = [candidate.name]
    if exe_suffix and candidate.suffix.lower() != exe_suffix:
        names.append(candidate.name + exe_suffix)
    for base in (build_dir, build_dir / "bin", build_dir / "bin" / config):
        for name in names:
            path = (base / candidate.parent / name).resolve()
            if path.is_file():
                return path
    return (build_dir / candidate).resolve()


def default_working_directory(test_name: str, build_dir: Path) -> Path:
    # CTest uses the CMAKE_CURRENT_BINARY_DIR of the directory that called add_test() when
    # WORKING_DIRECTORY was not set explicitly.
    if test_name == "coreverse_runtime_headless":
        return (build_dir / "engine" / "cpp" / "runtime").resolve()
    return (build_dir / "tests" / "cpp").resolve()


def session_timeout_seconds(ctest_timeout: Any) -> int:
    """Timeout of ONE debugger session. Passing sessions finish in seconds, so the CTest
    TIMEOUT must not be used (a hung session would cost minutes). CV_DEBUGGER_TIMEOUT overrides
    the default of 60 s (CV_LLDB_TIMEOUT is still read)."""
    default = min(60, max(30, as_int(ctest_timeout, 120) + 60))
    override = os.environ.get("CV_DEBUGGER_TIMEOUT") or os.environ.get("CV_LLDB_TIMEOUT")
    return max(10, as_int(override, default))


# --------------------------------------------------------------------------- the session loop

@dataclass
class DebuggerSummary:
    passed: int = 0
    failed: int = 0
    skipped: int = 0
    total: int = 0
    without_debugger: list[str] = field(default_factory=list)

    @property
    def ok(self) -> bool:
        return self.failed == 0 and self.passed + self.skipped == self.total


def run_without_debugger(
    executable: Path, arguments: list[str], working_dir: Path, env: dict[str, str], timeout_seconds: float
) -> tuple[int | None, str]:
    try:
        code, output, timed_out = run_with_timeout([str(executable), *arguments], working_dir, env, timeout_seconds)
    except OSError as exc:
        return None, f"could not launch: {exc}\n"
    if timed_out:
        return None, output + f"timed out after {timeout_seconds}s\n"
    return code, output


def run_tests_under_debugger(
    *,
    build_dir: Path,
    tests: list[dict[str, Any]],
    log_path: Path,
    backend: Backend,
    env: dict[str, str],
    exe_suffix: str,
    config: str,
    strict: bool,
    session_timeout: float | None = None,
) -> DebuggerSummary:
    summary = DebuggerSummary(total=len(tests))
    base_env, note = debugger_environment(backend, env)

    with log_path.open("w", encoding="utf-8", errors="replace") as log:
        log.write(f"Debugger: {backend.name} ({backend.executable})\n")
        if note:
            log.write(note + "\n")
        log.write(f"Strict: {strict}\n\n")

        for index, test in enumerate(tests, start=1):
            name = str(test.get("name", f"test-{index}"))
            command = [str(item) for item in test.get("command", [])]
            props = properties_to_dict(test.get("properties", []))

            if truthy(props.get("DISABLED", False)):
                summary.skipped += 1
                log.write(f"\n[SKIP] [{index}/{summary.total}] {name}: disabled by CTest\n")
                continue

            if not command:
                summary.failed += 1
                log.write(f"\n[FAIL] [{index}/{summary.total}] {name}: no command in CTest metadata\n")
                continue

            executable = resolve_executable(command[0], build_dir, exe_suffix, config)
            if not executable.is_file():
                summary.failed += 1
                log.write(f"\n[FAIL] [{index}/{summary.total}] {name}: executable not found: {executable}\n")
                continue
            if not os.access(executable, os.X_OK):
                summary.failed += 1
                log.write(f"\n[FAIL] [{index}/{summary.total}] {name}: not a native executable: {command[0]!r}\n")
                continue

            env = dict(base_env)
            for item in environment_items(props.get("ENVIRONMENT")):
                if "=" in item:
                    key, value = item.split("=", 1)
                    env[key] = value

            working_value = props.get("WORKING_DIRECTORY")
            if working_value:
                working_dir = Path(str(working_value))
                if not working_dir.is_absolute():
                    working_dir = (build_dir / working_dir).resolve()
            else:
                working_dir = default_working_directory(name, build_dir)
            if not working_dir.is_dir():
                summary.failed += 1
                log.write(f"\n[FAIL] [{index}/{summary.total}] {name}: working directory missing: {working_dir}\n")
                continue

            direct_timeout = max(30, as_int(props.get("TIMEOUT"), 120) + 60)
            timeout = session_timeout if session_timeout is not None else session_timeout_seconds(props.get("TIMEOUT"))
            arguments = command[1:]

            log.write(f"\n[{index}/{summary.total}] {name}\n")
            log.write(f"working directory: {working_dir}\nexecutable: {executable}\n")
            log.write(f"arguments: {arguments!r}\ntimeout: {timeout}s\n")
            log.flush()

            try:
                debugger_code, output, timed_out = run_with_timeout(
                    backend.command(executable, arguments), working_dir, env, timeout
                )
            except OSError as exc:
                summary.failed += 1
                log.write(f"[FAIL] {name}: could not launch {backend.name}: {exc}\n")
                continue

            log.write(output)
            if output and not output.endswith("\n"):
                log.write("\n")

            exit_code = backend.exit_status(output)
            skip_codes = as_int_set(props.get("SKIP_RETURN_CODE"))
            will_fail = truthy(props.get("WILL_FAIL", False))

            if not timed_out and exit_code in skip_codes:
                summary.skipped += 1
                log.write(f"[SKIP] {name}: exit code {exit_code} is configured as SKIP_RETURN_CODE\n")
                continue

            process_ok = exit_code is not None and (exit_code != 0 if will_fail else exit_code == 0)
            # A crashed/stopped process has no exit line; that must not count as success even
            # when the debugger itself returns zero after printing diagnostics.
            debugger_ok = (debugger_code == 0) if backend.trust_exit_code else True
            success = (not timed_out) and debugger_ok and process_ok

            # A timeout without any exit status is always a debugger hang: lldb prints
            # "Process N launched" only after it processed the launch, which does not happen in
            # the hanging runs even though the program itself ran to completion.
            hung = timed_out and exit_code is None
            if not success and (hung or backend.infrastructure_crashed(output)):
                reason = (f"{backend.name} produced no exit status within {timeout}s (process tree killed)"
                          if hung else f"{backend.name} crashed")
                log.write(f"[INFRA] {name}: {reason} (debugger problem, not a program result); "
                          "running the executable once without the debugger\n")
                direct_code, direct_output = run_without_debugger(executable, arguments, working_dir, env, direct_timeout)
                log.write(direct_output)
                if direct_output and not direct_output.endswith("\n"):
                    log.write("\n")
                direct_ok = direct_code is not None and (direct_code != 0 if will_fail else direct_code == 0)
                if direct_ok and not strict:
                    summary.passed += 1
                    summary.without_debugger.append(name)
                    log.write(f"[PASS-NO-DEBUGGER] {name} (direct exit {direct_code}; {backend.name} failed)\n")
                else:
                    summary.failed += 1
                    log.write(f"[FAIL] {name} (direct exit {direct_code}; {backend.name} failed; strict={strict})\n")
                continue

            if success:
                summary.passed += 1
                log.write(f"[PASS] {name} (program exit {exit_code}; {backend.name} exit {debugger_code})\n")
            else:
                summary.failed += 1
                log.write(f"[FAIL] {name} (program exit {exit_code}; {backend.name} exit {debugger_code})\n")

        log.write("\n" + "=" * 96 + "\n")
        log.write(f"SUMMARY: {summary.passed} passed, {summary.failed} failed, "
                  f"{summary.skipped} skipped; {summary.total} discovered\n")
        if summary.without_debugger:
            log.write(f"NOTE: {len(summary.without_debugger)} test(s) passed only WITHOUT the debugger: "
                      + ", ".join(summary.without_debugger) + "\n")
    return summary
