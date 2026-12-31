"""What the static analysis phases share: a finding, the accepted baseline and the report."""

from __future__ import annotations

import json
import os
from collections import Counter
from dataclasses import dataclass
from pathlib import Path

from .common import print_status
from .context import Context

SOURCE_DIRS = ("engine/cpp/", "tests/cpp/")
# cppcheck ids that mean "this file was not analysed": like a compile error, never accepted.
ANALYSIS_FAILURES = frozenset({
    "syntaxError", "preprocessorErrorDirective", "unknownMacro", "internalAstError", "internalError",
    "cppcheckError",
})


@dataclass(frozen=True, order=True)
class Finding:
    path: str      # relative to the repository, with "/"
    line: int
    column: int
    check: str
    message: str

    @property
    def key(self) -> str:
        """What the baseline stores: no line numbers, so unrelated edits do not make a finding "new"."""
        return f"{self.path}|{self.check}|{self.message}"

    @property
    def is_compile_error(self) -> bool:
        return self.check.startswith("clang-diagnostic") or self.check in ANALYSIS_FAILURES

    def __str__(self) -> str:
        return f"{self.path}:{self.line}:{self.column}: {self.message} [{self.check}]"


@dataclass
class AnalysisOutcome:
    ran: bool = False
    files: int = 0
    new_findings: int = 0
    detail: str = ""


def project_path(root: Path, file: str) -> str | None:
    """`file` relative to the repository if it belongs to the analysed C++ sources, else None."""
    try:
        relative = Path(os.path.normpath(file)).relative_to(os.path.normpath(root)).as_posix()
    except ValueError:
        return None
    return relative if relative.startswith(SOURCE_DIRS) else None


def new_findings(findings: set[Finding], baseline: dict[str, int]) -> list[Finding]:
    """The findings beyond what the baseline accepts. A compile error is never accepted."""
    allowed = Counter(baseline)
    result: list[Finding] = []
    for finding in sorted(findings):
        if not finding.is_compile_error and allowed[finding.key] > 0:
            allowed[finding.key] -= 1
        else:
            result.append(finding)
    return result


def load_baseline(path: Path) -> dict[str, int] | None:
    if not path.is_file():
        return None
    return {str(key): int(count) for key, count in json.loads(path.read_text(encoding="utf-8")).items()}


def save_baseline(path: Path, findings: set[Finding]) -> None:
    counts = Counter(finding.key for finding in findings if not finding.is_compile_error)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(dict(sorted(counts.items())), indent=1) + "\n", encoding="utf-8")


def platform_baseline(ctx: Context, baseline: Path) -> Path:
    """The baseline of this host: findings differ between platforms (e.g. clang-tidy-windows.json)."""
    return ctx.root / baseline.with_name(f"{baseline.stem}-{ctx.profile.system}{baseline.suffix}")


def conclude(
    ctx: Context, phase: str, tool: str, findings: set[Finding], files: int, baseline: Path,
    update_baseline: bool,
) -> AnalysisOutcome:
    """Compare with the baseline (writing it first if asked to) and write logs/<phase>_report.txt."""
    baseline_path = platform_baseline(ctx, baseline)
    compile_errors = [finding for finding in findings if finding.is_compile_error]
    if update_baseline and not compile_errors:
        save_baseline(baseline_path, findings)
        print_status(f"  Baseline written: {baseline_path} ({len(findings)} finding(s)). Commit it.")
    accepted = load_baseline(baseline_path)
    new = new_findings(findings, accepted or {})

    by_check = Counter(finding.check for finding in new)
    report = [f"{tool}: {len(findings)} finding(s) in {files} files, {len(new)} not in the baseline", ""]
    report += [f"{count:6}  {check}" for check, count in by_check.most_common()]
    report += [""] + [str(finding) for finding in new]
    report_path = ctx.logs / f"{phase}_report.txt"
    report_path.write_text("\n".join(report) + "\n", encoding="utf-8")
    print_status(f"  {report[0]}")
    print_status(f"  Report: {report_path}")

    detail = f"{len(new)} new finding(s); see {report_path.name}."
    if new and accepted is None:
        detail += f" There is no baseline yet: create it with --phase {phase} --update-{phase}-baseline."
    return AnalysisOutcome(ran=True, files=files, new_findings=len(new), detail=detail)
