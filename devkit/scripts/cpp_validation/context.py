"""The state that every validation step shares."""

from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path

from .host import HostProfile


@dataclass
class Context:
    root: Path
    profile: HostProfile
    config: str
    generator: str
    dry_run: bool = False
    clean_vcpkg: bool = False
    keep_build: bool = False
    build_editor: bool = True
    exclude_labels: tuple[str, ...] = ()
    strict_debugger: bool = False
    env: dict[str, str] = field(default_factory=dict)
    tools: dict[str, str] = field(default_factory=dict)

    @property
    def logs(self) -> Path:
        return self.root / "logs"

    @property
    def build_root(self) -> Path:
        return self.root / "build"

    @property
    def triplet_dir(self) -> Path:
        return self.root / "vcpkg_installed" / self.profile.triplet

    def build_dir(self, phase: str) -> Path:
        # LeakSanitizer is part of the AddressSanitizer runtime: same build, other run options.
        return self.build_root / f"validation-{'asan' if phase == 'lsan' else phase}"
