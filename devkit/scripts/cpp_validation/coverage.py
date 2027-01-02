"""The "coverage" phase: C++ coverage with llvm-cov, Rust coverage with cargo-llvm-cov.

Both tools export the same JSON (LLVM's), so one summary covers both languages. The phase only
measures: there is no threshold, and it fails only when tests or tools fail.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
from dataclasses import dataclass
from pathlib import Path

from .common import print_status, tail_text
from .context import Context
from .ctest_tools import run_ctest_phase

TOOLS = ("llvm-profdata", "llvm-cov", "cargo-llvm-cov")
METRICS = ("lines", "functions", "branches")
# Third-party code, generated files and the tests themselves are not what is being measured.
CPP_IGNORE = r"(third_party|vcpkg_installed|/build/validation-coverage/|/tests/)"
RUST_IGNORE = r"(third_party|/tests/|/tests\.rs$|/benches/|/examples/)"


@dataclass
class CoverageResult:
    ok: bool
    tests: int = 0
    failures: int = 0
    skipped: int = 0
    summary: str = ""


def module_of(path: str, root: Path) -> str:
    """engine/cpp/<module> or the crate directory; other files by their top directory."""
    try:
        parts = Path(path).resolve().relative_to(root.resolve()).parts
    except ValueError:
        return "(outside the repository)"
    if parts[:1] == ("engine",) and len(parts) > 3:
        return "/".join(parts[:4] if parts[1] == "rust" else parts[:3])
    return parts[0]


def aggregate(export: dict, root: Path) -> dict[str, dict[str, tuple[int, int]]]:
    """{module: {metric: (covered, total)}} of an llvm-cov JSON export."""
    modules: dict[str, dict[str, tuple[int, int]]] = {}
    for data in export.get("data", []):
        for entry in data.get("files", []):
            totals = modules.setdefault(module_of(entry["filename"], root), {m: (0, 0) for m in METRICS})
            for metric in METRICS:
                values = entry.get("summary", {}).get(metric, {})
                covered, total = totals[metric]
                totals[metric] = (covered + values.get("covered", 0), total + values.get("count", 0))
    return modules


def _percent(pair: tuple[int, int]) -> str:
    covered, total = pair
    return f"{100.0 * covered / total:5.1f}% ({covered}/{total})" if total else "n/a"


def format_table(language: str, modules: dict[str, dict[str, tuple[int, int]]]) -> str:
    """Totals first, then the modules from the least to the most covered lines."""
    total = {
        m: (sum(v[m][0] for v in modules.values()), sum(v[m][1] for v in modules.values())) for m in METRICS
    }

    def row(name: str, values: dict[str, tuple[int, int]]) -> str:
        return f"  {name:<40}" + "".join(f" {m} {_percent(values[m]):<22}" for m in METRICS).rstrip()

    def line_ratio(item: tuple[str, dict[str, tuple[int, int]]]) -> float:
        covered, count = item[1]["lines"]
        return covered / count if count else 1.0

    rows = [row(f"{language} TOTAL", total)]
    rows += [row(name, values) for name, values in sorted(modules.items(), key=line_ratio)]
    return "\n".join(rows)


def find_binaries(build_dir: Path) -> list[Path]:
    """The instrumented programs: everything executable in the build tree's bin directories."""
    return sorted(
        path for path in build_dir.glob("**/bin/**/*")
        if path.is_file() and os.access(path, os.X_OK) and ".so" not in path.suffixes
    )


def _run(command: list[str], log: Path, ctx: Context, env: dict[str, str], stdout: Path | None = None) -> bool:
    """stdout goes to its own file when it is data: warnings on stderr must not end up in it."""
    with log.open("a", encoding="utf-8") as err:
        err.write("$ " + " ".join(command) + "\n")
        err.flush()
        if stdout is None:
            code = subprocess.run(command, cwd=ctx.root, env=env, stdout=err, stderr=err, check=False).returncode
        else:
            with stdout.open("w", encoding="utf-8") as out:
                code = subprocess.run(command, cwd=ctx.root, env=env, stdout=out, stderr=err, check=False).returncode
    if code != 0:
        print_status(f"  FAILED: {Path(command[0]).name} (exit {code}). See {log}")
        print_status(tail_text(log))
    return code == 0


def _cpp_coverage(ctx: Context, env: dict[str, str], profiles: Path, log: Path) -> str | None:
    raw = sorted(profiles.glob("*.profraw"))
    binaries = find_binaries(ctx.build_dir("coverage"))
    if not raw or not binaries:
        print_status("  No C++ profiles or no binaries were found.")
        return None
    listing = profiles / "profiles.txt"
    listing.write_text("".join(f"{path}\n" for path in raw), encoding="utf-8")
    merged = profiles / "merged.profdata"
    if not _run([ctx.tools["llvm-profdata"], "merge", "-sparse", f"--input-files={listing}", "-o", str(merged)],
                log, ctx, env):
        return None
    objects = [str(binaries[0]), *(f"-object={path}" for path in binaries[1:])]
    report = ctx.logs / "coverage_cpp.json"
    if not _run([ctx.tools["llvm-cov"], "export", "-summary-only", f"-instr-profile={merged}",
                 f"-ignore-filename-regex={CPP_IGNORE}", *objects], log, ctx, env, stdout=report):
        return None
    return format_table("C++", aggregate(json.loads(report.read_text(encoding="utf-8")), ctx.root))


def _rust_coverage(ctx: Context, env: dict[str, str], log: Path) -> str | None:
    report = ctx.logs / "coverage_rust.json"
    command = [ctx.tools["cargo"], "llvm-cov", "--workspace", "--all-features", "--json", "--summary-only",
               "--ignore-filename-regex", RUST_IGNORE, "--output-path", str(report)]
    # Coverage needs no debug info, and without it the instrumented build is far smaller.
    env = {**env, "CARGO_PROFILE_DEV_DEBUG": "0", "CARGO_INCREMENTAL": "0"}
    if not _run(command, log, ctx, env):
        return None
    return format_table("Rust", aggregate(json.loads(report.read_text(encoding="utf-8")), ctx.root))


def run_coverage_phase(ctx: Context, env: dict[str, str]) -> CoverageResult:
    if ctx.dry_run:
        print_status("  [dry-run] ctest with LLVM_PROFILE_FILE, llvm-profdata, llvm-cov, cargo llvm-cov")
        return CoverageResult(ok=True)
    log = ctx.logs / "coverage_tools.log"
    profiles = ctx.build_dir("coverage") / "profraw"
    profiles.mkdir(parents=True, exist_ok=True)
    for old in profiles.glob("*.profraw"):   # --keep-build must not mix in an earlier run
        old.unlink()

    test_env = env.copy()
    # %m: one file set per binary, %p: per process.
    test_env["LLVM_PROFILE_FILE"] = str(profiles / "%m-%p.profraw")
    ok, count, failures, skipped = run_ctest_phase(ctx, "coverage", test_env)

    # Report what was measured even when a test failed: the logs are most useful then.
    print_status("  C++ coverage report")
    cpp = _cpp_coverage(ctx, env, profiles, log)
    print_status("  Rust tests with coverage (cargo llvm-cov)")
    rust = _rust_coverage(ctx, env, log)

    tables = [table for table in (cpp, rust) if table]
    text = "\n".join(tables)
    if text:
        (ctx.logs / "coverage_report.txt").write_text(text + "\n", encoding="utf-8")
        print_status(text)
    return CoverageResult(ok=ok and cpp is not None and rust is not None, tests=count, failures=failures,
                          skipped=skipped, summary=text)
