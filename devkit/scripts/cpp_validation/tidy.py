"""The clang-tidy phase: analyse the project's C++ sources and fail on findings that are not in the baseline."""

from __future__ import annotations

import json
import os
import re
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path

from .common import print_status, run_capture
from .context import Context

SOURCE_DIRS = ("engine/cpp/", "tests/cpp/")
BASELINE = Path("devkit/scripts/cpp_validation/baselines/clang-tidy.json")
# "path:line:column: warning: message [check,-warnings-as-errors]"; the path may start with "D:".
DIAGNOSTIC = re.compile(
    r"^(?P<path>(?:[A-Za-z]:)?[^:\n]+):(?P<line>\d+):(?P<column>\d+): (?P<level>warning|error): "
    r"(?P<message>.*) \[(?P<check>[^\[\]]+)\]$"
)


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
        return self.check.startswith("clang-diagnostic")

    def __str__(self) -> str:
        return f"{self.path}:{self.line}:{self.column}: {self.message} [{self.check}]"


@dataclass
class TidyOutcome:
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


def select_commands(root: Path, database: list[dict], config: str) -> list[dict]:
    """One compile command per project source (Ninja Multi-Config lists every configuration)."""
    chosen: dict[str, dict] = {}
    marker = re.compile(rf"(?<![A-Za-z]){re.escape(config)}(?![A-Za-z])")
    for entry in database:
        file = entry.get("file", "")
        if not os.path.isabs(file):
            file = os.path.join(entry.get("directory", ""), file)
        relative = project_path(root, file)
        if relative is None:
            continue    # third party, or generated in the build directory (moc, ...)
        text = f"{entry.get('output', '')} {entry.get('command', '')}"
        if relative not in chosen or marker.search(text):
            chosen[relative] = entry
    return [chosen[name] for name in sorted(chosen)]


def parse_findings(root: Path, output: str) -> set[Finding]:
    findings: set[Finding] = set()
    for line in output.splitlines():
        match = DIAGNOSTIC.match(line.rstrip())
        if not match:
            continue
        check = match["check"].split(",")[0]
        relative = project_path(root, match["path"])
        if relative is None:
            if not check.startswith("clang-diagnostic"):
                continue
            relative = match["path"].replace("\\", "/")
        message = match["message"].replace(str(root), "<root>")
        findings.add(Finding(relative, int(match["line"]), int(match["column"]), check, message))
    return findings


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


def run_tidy_phase(ctx: Context, env: dict[str, str], update_baseline: bool = False) -> TidyOutcome:
    if ctx.dry_run:
        print_status("  [dry-run] clang-tidy on every source of engine/cpp and tests/cpp")
        return TidyOutcome(ran=True)

    database_path = ctx.build_dir("tidy") / "compile_commands.json"
    if not database_path.is_file():
        return TidyOutcome(detail=f"{database_path} is missing.")
    commands = select_commands(ctx.root, json.loads(database_path.read_text(encoding="utf-8")), ctx.config)
    if not commands:
        return TidyOutcome(detail="compile_commands.json lists no project sources.")
    selected_dir = ctx.logs / "tidy_database"
    selected_dir.mkdir(parents=True, exist_ok=True)
    (selected_dir / "compile_commands.json").write_text(json.dumps(commands, indent=1), encoding="utf-8")

    tool = ctx.tools.get("clang-tidy", "clang-tidy")

    def analyse(entry: dict) -> tuple[str, int, str]:
        file = os.path.join(entry.get("directory", ""), entry["file"])
        code, text = run_capture([tool, "-p", str(selected_dir), "--quiet", file], env, ctx.root)
        return file, code, text

    findings: set[Finding] = set()
    broken: list[str] = []
    workers = max(1, os.cpu_count() or 1)
    print_status(f"  {len(commands)} files, {workers} in parallel; this takes several minutes")
    with (ctx.logs / "tidy_output.log").open("w", encoding="utf-8") as log, ThreadPoolExecutor(workers) as pool:
        for file, code, text in pool.map(analyse, commands):
            log.write(f"===== {file} (exit {code}) =====\n{text}\n")
            found = parse_findings(ctx.root, text)
            findings |= found
            if code != 0 and not any(finding.is_compile_error for finding in found):
                broken.append(file)

    if broken:
        return TidyOutcome(files=len(commands), detail=(
            f"clang-tidy failed on {len(broken)} file(s), e.g. {broken[0]}; see tidy_output.log."))

    baseline_path = ctx.root / BASELINE
    compile_errors = [finding for finding in findings if finding.is_compile_error]
    if update_baseline and not compile_errors:
        save_baseline(baseline_path, findings)
        print_status(f"  Baseline written: {baseline_path} ({len(findings)} finding(s)). Commit it.")
    baseline = load_baseline(baseline_path)
    new = new_findings(findings, baseline or {})

    by_check = Counter(finding.check for finding in new)
    report = [f"clang-tidy: {len(findings)} finding(s) in {len(commands)} files, {len(new)} not in the baseline", ""]
    report += [f"{count:6}  {check}" for check, count in by_check.most_common()]
    report += [""] + [str(finding) for finding in new]
    report_path = ctx.logs / "tidy_report.txt"
    report_path.write_text("\n".join(report) + "\n", encoding="utf-8")
    print_status(f"  {report[0]}")
    print_status(f"  Report: {report_path}")

    detail = f"{len(new)} new finding(s); see tidy_report.txt."
    if new and baseline is None:
        detail += " There is no baseline yet: create it with --phase tidy --update-tidy-baseline."
    return TidyOutcome(ran=True, files=len(commands), new_findings=len(new), detail=detail)
