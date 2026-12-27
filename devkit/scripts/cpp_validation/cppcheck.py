"""The cppcheck phase. Needs no configure or build: it reads the project's sources and headers only."""

from __future__ import annotations

import os
import xml.etree.ElementTree as ElementTree
from pathlib import Path

from .common import print_status, run_capture
from .context import Context
from .findings import SOURCE_DIRS, AnalysisOutcome, Finding, conclude, project_path

BASELINE = Path("devkit/scripts/cpp_validation/baselines/cppcheck.json")
SUPPRESSIONS = Path("devkit/scripts/cpp_validation/cppcheck-suppressions.txt")
# The only C++ that uses Qt. --library=qt makes `slots`, `signals` and `emit` keywords, which breaks
# the parsing of other code that uses those names (FrameSync's `slots`), so it is not given globally.
QT_PREFIXES = ("engine/cpp/editor/", "tests/cpp/editor_", "tests/cpp/support/QtCoreMain")
SOURCE_SUFFIXES = (".cpp", ".cc", ".cxx")
# What the build provides and cppcheck does not see: a definition of tests/cpp/CMakeLists.txt and the
# macro of the cbindgen header that Project.cpp checks for.
BUILD_DEFINES = ('CV_MATH_GOLDEN_FILE="golden.txt"', "FFI_PROJECT_ERROR_NONE=0")


def source_groups(root: Path) -> dict[str, list[str]]:
    """The sources to analyse, relative to the repository: {"qt": [...], "plain": [...]}."""
    groups: dict[str, list[str]] = {"plain": [], "qt": []}
    for directory in SOURCE_DIRS:
        for path in sorted((root / directory).rglob("*")):
            if path.suffix in SOURCE_SUFFIXES and path.is_file():
                relative = path.relative_to(root).as_posix()
                groups["qt" if relative.startswith(QT_PREFIXES) else "plain"].append(relative)
    return groups


def include_directories(root: Path) -> list[str]:
    """The project's own include directories. Third-party headers are deliberately left out."""
    return sorted(
        path.relative_to(root).as_posix()
        for directory in SOURCE_DIRS
        for path in (root / directory).rglob("include")
        if path.is_dir()
    )


def command(ctx: Context, tool: str, group: str, sources: list[str], xml: Path) -> list[str]:
    platform = {"windows": ("_WIN32", "_WIN64"), "linux": ("__linux__",), "macos": ("__APPLE__",)}
    args = [
        tool, "--enable=warning,style,performance,portability", "--std=c++23", "--language=c++",
        "--inline-suppr", "--max-configs=1", "--quiet", "--xml", f"--output-file={xml}",
        f"--suppressions-list={ctx.root / SUPPRESSIONS}", "--library=googletest",
        f"-j{max(1, os.cpu_count() or 1)}",
    ]
    if group == "qt":
        args.append("--library=qt")
    args += [f"-D{name}" for name in (*platform.get(ctx.profile.system, ()), *BUILD_DEFINES)]
    args += [f"-I{directory}" for directory in include_directories(ctx.root)]
    return args + sources


def parse_xml(root: Path, text: str) -> set[Finding]:
    findings: set[Finding] = set()
    for error in ElementTree.fromstring(text).iter("error"):
        check = error.get("id", "")
        if error.get("severity") == "information" and check != "unknownMacro":
            continue
        location = error.find("location")    # the first one is the primary location
        file, line, column = "", 0, 0
        if location is not None:
            file = location.get("file", "")
            line, column = int(location.get("line", "0")), int(location.get("column", "0"))
        absolute = file if os.path.isabs(file) else os.path.join(root, file)
        relative = (project_path(root, absolute) or file.replace("\\", "/")) if file else "<cppcheck>"
        findings.add(Finding(relative, line, column, check, error.get("msg", "").replace(str(root), "<root>")))
    return findings


def run_cppcheck_phase(ctx: Context, env: dict[str, str], update_baseline: bool = False) -> AnalysisOutcome:
    if ctx.dry_run:
        print_status("  [dry-run] cppcheck on every source of engine/cpp and tests/cpp")
        return AnalysisOutcome(ran=True)

    tool = ctx.tools.get("cppcheck", "cppcheck")
    findings: set[Finding] = set()
    files = 0
    for group, sources in source_groups(ctx.root).items():
        if not sources:
            continue
        files += len(sources)
        xml = ctx.logs / f"cppcheck_{group}.xml"
        xml.unlink(missing_ok=True)
        code, text = run_capture(command(ctx, tool, group, sources, xml), env, ctx.root)
        (ctx.logs / f"cppcheck_{group}_output.log").write_text(text, encoding="utf-8")
        if code != 0 or not xml.is_file():
            return AnalysisOutcome(files=files, detail=(
                f"cppcheck failed (exit {code}); see cppcheck_{group}_output.log."))
        findings |= parse_xml(ctx.root, xml.read_text(encoding="utf-8", errors="replace"))
    if not files:
        return AnalysisOutcome(detail="No C++ sources found.")
    return conclude(ctx, "cppcheck", "cppcheck", findings, files, BASELINE, update_baseline)
