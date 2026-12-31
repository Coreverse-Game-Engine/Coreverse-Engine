"""The clang-tidy phase: analyse the project's C++ sources and fail on findings that are not in the baseline."""

from __future__ import annotations

import json
import os
import re
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from .common import print_status, run_capture
from .context import Context
from .findings import AnalysisOutcome, Finding, conclude, new_findings, project_path

BASELINE = Path("devkit/scripts/cpp_validation/baselines/clang-tidy.json")
# "path:line:column: warning: message [check,-warnings-as-errors]"; the path may start with "D:".
DIAGNOSTIC = re.compile(
    r"^(?P<path>(?:[A-Za-z]:)?[^:\n]+):(?P<line>\d+):(?P<column>\d+): (?P<level>warning|error): "
    r"(?P<message>.*) \[(?P<check>[^\[\]]+)\]$"
)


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


def run_tidy_phase(ctx: Context, env: dict[str, str], update_baseline: bool = False) -> AnalysisOutcome:
    if ctx.dry_run:
        print_status("  [dry-run] clang-tidy on every source of engine/cpp and tests/cpp")
        return AnalysisOutcome(ran=True)

    database_path = ctx.build_dir("tidy") / "compile_commands.json"
    if not database_path.is_file():
        return AnalysisOutcome(detail=f"{database_path} is missing.")
    commands = select_commands(ctx.root, json.loads(database_path.read_text(encoding="utf-8")), ctx.config)
    if not commands:
        return AnalysisOutcome(detail="compile_commands.json lists no project sources.")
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
        return AnalysisOutcome(files=len(commands), detail=(
            f"clang-tidy failed on {len(broken)} file(s), e.g. {broken[0]}; see tidy_output.log."))

    return conclude(ctx, "tidy", "clang-tidy", findings, len(commands), BASELINE, update_baseline)
