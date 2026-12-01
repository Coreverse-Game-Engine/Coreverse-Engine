"""Small process / file-system helpers shared by the validation modules."""

from __future__ import annotations

import os
import shutil
import signal
import stat
import subprocess
import sys
import time
from pathlib import Path
from typing import Sequence

IS_WINDOWS = os.name == "nt"


def print_status(message: str) -> None:
    print(message, flush=True)


def path_arg(path: Path) -> str:
    # Forward slashes are accepted by CMake on every platform and avoid escape issues.
    return path.resolve().as_posix()


def tail_text(path: Path, lines: int = 35) -> str:
    try:
        content = path.read_text(encoding="utf-8", errors="replace").splitlines()
        return "\n".join(content[-lines:])
    except OSError:
        return "(log file unavailable)"


def _clear_readonly_and_retry(function, path, _excinfo) -> None:  # type: ignore[no-untyped-def]
    """rmtree error handler: git marks pack/idx files read-only (WinError 5 on Windows)."""
    os.chmod(path, stat.S_IWRITE | stat.S_IREAD)
    function(path)


def remove_tree(path: Path) -> None:
    """Delete a directory tree, also when it holds read-only files (FetchContent checkouts)
    or a virus scanner / indexer still holds a file for a moment."""
    last_error: OSError | None = None
    for attempt in range(5):
        try:
            if sys.version_info >= (3, 12):
                shutil.rmtree(path, onexc=_clear_readonly_and_retry)
            else:
                shutil.rmtree(path, onerror=_clear_readonly_and_retry)
            return
        except OSError as exc:
            last_error = exc
            if not path.exists():
                return
            time.sleep(0.5 * (attempt + 1))
    if IS_WINDOWS and path.exists():
        subprocess.run(["cmd", "/c", "attrib", "-r", "/s", "/d", str(path) + "\\*"], check=False,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        subprocess.run(["cmd", "/c", "rmdir", "/s", "/q", str(path)], check=False,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if path.exists():
        raise OSError(f"could not delete {path}: {last_error}. Close programs that use it "
                      "(editor, file manager, running tests) and retry.")


def which_tool(name: str) -> str | None:
    """Absolute path of a tool on PATH, WITHOUT following symlinks.

    Path.resolve() must not be used: rustup installs cargo / rustc as links to rustup and
    decides what to do from the name it was started under.
    """
    found = shutil.which(name)
    return os.path.abspath(found) if found else None


def find_on_path(file_name: str, search_path: str) -> str | None:
    """Look a plain file (for example a DLL) up in a PATH string.

    shutil.which() cannot be used for DLLs on Windows: it only matches names that already
    end in a PATHEXT extension and otherwise appends those extensions.
    """
    for directory in search_path.split(os.pathsep):
        directory = directory.strip().strip('"')
        if directory and (Path(directory) / file_name).is_file():
            return str(Path(directory) / file_name)
    return None


def prepend_path(env: dict[str, str], directory: Path | str, variable: str = "PATH") -> None:
    env[variable] = os.pathsep.join([str(directory), env.get(variable, "")]).rstrip(os.pathsep)


def append_path(env: dict[str, str], directory: Path | str, variable: str = "PATH") -> None:
    current = env.get(variable, "")
    env[variable] = os.pathsep.join([current, str(directory)]) if current else str(directory)


def run_logged(
    command: Sequence[str],
    log_path: Path,
    *,
    cwd: Path,
    env: dict[str, str],
    dry_run: bool = False,
) -> int:
    log_path.parent.mkdir(parents=True, exist_ok=True)
    if dry_run:
        print_status("  [dry-run] " + subprocess.list2cmdline(list(command)))
        return 0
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


def kill_process_tree(process: subprocess.Popen) -> None:  # type: ignore[type-arg]
    """Kill a process and its children (debugger, debug server, the test executable).

    subprocess.run(timeout=...) only kills the direct child; a hung debugger run would
    leave the debuggee (which may hold the GPU or a window) behind.
    """
    if IS_WINDOWS:
        subprocess.run(
            ["taskkill", "/F", "/T", "/PID", str(process.pid)],
            check=False, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        return
    try:
        os.killpg(process.pid, signal.SIGKILL)  # the child was started in its own session
    except (ProcessLookupError, PermissionError, OSError):
        process.kill()


def run_with_timeout(
    command: Sequence[str], working_dir: Path, env: dict[str, str], timeout_seconds: float
) -> tuple[int | None, str, bool]:
    """Run a command; returns (exit code or None, combined output, timed_out)."""
    process = subprocess.Popen(
        list(command),
        cwd=str(working_dir),
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        stdin=subprocess.DEVNULL,
        text=True,
        encoding="utf-8",
        errors="replace",
        start_new_session=not IS_WINDOWS,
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
