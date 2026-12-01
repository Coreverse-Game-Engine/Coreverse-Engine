"""Host platform profile: which compiler, vcpkg triplet and debugger to use."""

from __future__ import annotations

import platform
from dataclasses import dataclass
from typing import Callable

CONFIG_DEFAULT = "RelWithDebInfo"
GENERATOR = "Ninja Multi-Config"

_SYSTEMS = {"Windows": "windows", "Linux": "linux", "Darwin": "macos"}
_ARCHES = {"amd64": "x64", "x86_64": "x64", "x64": "x64", "arm64": "arm64", "aarch64": "arm64"}


class HostError(RuntimeError):
    """The host cannot run the validation (unsupported OS / architecture / option)."""


@dataclass(frozen=True)
class HostProfile:
    system: str            # "windows" | "linux" | "macos"
    arch: str              # "x64" | "arm64"
    triplet: str           # vcpkg triplet
    cc: str                # C compiler executable name
    cxx: str               # C++ compiler executable name
    compiler_label: str    # "clang-cl" | "clang" | "gcc"
    debugger: str | None   # "lldb" | "gdb" | None
    validation_layers: bool

    @property
    def exe_suffix(self) -> str:
        return ".exe" if self.system == "windows" else ""

    @property
    def is_windows(self) -> bool:
        return self.system == "windows"

    @property
    def crt_note(self) -> str:
        return "/MT" if self.system == "windows" else "system runtime"


def detect_system(system_name: str | None = None) -> str:
    name = system_name or platform.system()
    if name not in _SYSTEMS:
        raise HostError(f"unsupported operating system: {name!r} (Windows, Linux and macOS are supported)")
    return _SYSTEMS[name]


def detect_arch(machine: str | None = None) -> str:
    value = (machine or platform.machine()).lower()
    if value not in _ARCHES:
        raise HostError(f"unsupported CPU architecture: {value!r} (x86-64 and arm64 are supported)")
    return _ARCHES[value]


def default_triplet(system: str, arch: str) -> str:
    return {
        "windows": f"{arch}-windows-static",   # static CRT (/MT) like the CI sanitizer jobs
        "linux": f"{arch}-linux",
        "macos": f"{arch}-osx",
    }[system]


def choose_compiler(
    system: str, requested: str, which: Callable[[str], str | None]
) -> tuple[str, str, str]:
    """(c compiler, c++ compiler, label)."""
    if system == "windows":
        if requested not in ("auto", "clang-cl", "clang"):
            raise HostError("on Windows the validation uses clang-cl (--compiler clang-cl)")
        return "clang-cl", "clang-cl", "clang-cl"
    if system == "macos":
        if requested not in ("auto", "clang"):
            raise HostError("on macOS the validation uses Apple clang (--compiler clang)")
        return "clang", "clang++", "clang"
    if requested == "gcc":
        return "gcc", "g++", "gcc"
    if requested == "clang":
        return "clang", "clang++", "clang"
    if requested not in ("auto",):
        raise HostError(f"unknown compiler {requested!r} (auto, clang, gcc)")
    if which("clang") and which("clang++"):
        return "clang", "clang++", "clang"
    return "gcc", "g++", "gcc"


def choose_debugger(
    system: str, requested: str, compiler_label: str, which: Callable[[str], str | None]
) -> str | None:
    """Pick the debugger for the debugger phase; None when none is installed."""
    if requested == "none":
        return None
    if system in ("windows", "macos"):
        if requested not in ("auto", "lldb"):
            raise HostError(f"--debugger {requested} is not supported on {system}; use lldb")
        return "lldb" if which("lldb") else None
    if requested in ("lldb", "gdb"):
        return requested if which(requested) else None
    # auto: the debugger that goes with the compiler first (gdb for gcc, lldb for clang)
    order = ("gdb", "lldb") if compiler_label == "gcc" else ("lldb", "gdb")
    for name in order:
        if which(name):
            return name
    return None


def build_profile(
    *,
    compiler: str = "auto",
    debugger: str = "auto",
    triplet: str | None = None,
    validation: bool | None = None,
    which: Callable[[str], str | None],
    system_name: str | None = None,
    machine: str | None = None,
) -> HostProfile:
    system = detect_system(system_name)
    arch = detect_arch(machine)
    cc, cxx, label = choose_compiler(system, compiler, which)
    chosen_debugger = choose_debugger(system, debugger, label, which)
    # The Vulkan validation layers are requested everywhere the CI runs them (Windows and
    # Linux). macOS runs Vulkan through MoltenVK, so they are opt-in there.
    layers = (system != "macos") if validation is None else validation
    return HostProfile(
        system=system,
        arch=arch,
        triplet=triplet or default_triplet(system, arch),
        cc=cc,
        cxx=cxx,
        compiler_label=label,
        debugger=chosen_debugger,
        validation_layers=layers,
    )
