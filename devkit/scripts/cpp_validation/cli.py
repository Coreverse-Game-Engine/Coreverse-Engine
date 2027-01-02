"""Command line interface and phase orchestration."""

from __future__ import annotations

import argparse
import os
import time
from dataclasses import dataclass, replace
from pathlib import Path
from typing import Sequence

from . import coverage, cppcheck, tidy, toolchain
from .common import print_status, remove_tree, run_logged, which_tool
from .context import Context
from .ctest_tools import discover_tests, run_ctest_phase
from .debugger import Backend, run_tests_under_debugger, truthy
from .host import CONFIG_DEFAULT, GENERATOR, HostError, build_profile

PHASES = (
    ("debugger", "Debugger"),
    ("asan", "AddressSanitizer"),
    ("lsan", "LeakSanitizer"),
    ("ubsan", "UndefinedBehaviorSanitizer"),
    ("tsan", "ThreadSanitizer"),
    ("coverage", "Coverage"),
    ("tidy", "clang-tidy"),
    ("cppcheck", "cppcheck"),
)
# Not part of "all phases": they need tools that the other phases do not.
OPT_IN_PHASES = {"coverage"}
PHASE_ALIASES = {"lldb": "debugger", "gdb": "debugger"}   # --phase lldb is the old spelling


@dataclass
class PhaseResult:
    name: str
    configured: bool = False
    built: bool = False
    tested: bool = False
    test_count: int = 0
    failures: int = 0
    skipped: int = 0
    detail: str = ""
    not_applicable: str = ""     # why the phase cannot run on this host; it then does not fail the run

    @property
    def ok(self) -> bool:
        if self.not_applicable:
            return True
        return self.configured and self.built and self.tested and self.failures == 0


def repo_root() -> Path:
    # devkit/scripts/cpp_validation/cli.py -> repository root
    return Path(__file__).resolve().parents[3]


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="run_cpp_validation.py",
        description="Coreverse Engine C++ validation: tests under a debugger, AddressSanitizer, LeakSanitizer, UBSan, TSan, "
                    "clang-tidy and cppcheck (Windows, Linux, macOS).",
    )
    parser.add_argument("--phase", action="append",
                        choices=[name for name, _ in PHASES] + sorted(PHASE_ALIASES),
                        help="run only this phase (repeatable); default: all phases except coverage. "
                             "'lldb' and 'gdb' select the debugger phase")
    parser.add_argument("--debugger", choices=("auto", "lldb", "gdb", "none"), default="auto",
                        help="debugger of the debugger phase (default: auto; gdb is Linux only)")
    parser.add_argument("--compiler", choices=("auto", "clang", "gcc", "clang-cl"), default="auto",
                        help="C/C++ compiler (Windows always uses clang-cl, macOS Apple clang)")
    parser.add_argument("--config", default=CONFIG_DEFAULT, help=f"CMake configuration (default {CONFIG_DEFAULT})")
    parser.add_argument("--triplet", help="vcpkg triplet override (default depends on host)")
    parser.add_argument("--validation", dest="validation", action="store_true", default=None,
                        help="request the Vulkan validation layers (default: on, except on macOS)")
    parser.add_argument("--no-validation", dest="validation", action="store_false",
                        help="do not install/request the Vulkan validation layers")
    parser.add_argument("--exclude-label", action="append", default=[], metavar="LABEL",
                        help="skip the CTest tests with this label (repeatable), e.g. gpu on machines "
                             "without a Vulkan device")
    parser.add_argument("--no-editor", action="store_true", help="do not build the Qt editor (and its tests)")
    parser.add_argument("--clean-vcpkg", action="store_true",
                        help="delete the whole vcpkg_installed directory first (full dependency rebuild)")
    parser.add_argument("--keep-build", action="store_true",
                        help="keep the build/validation-* directories of earlier runs (faster re-runs)")
    parser.add_argument("--strict-debugger", action="store_true",
                        help="a test whose debugger session crashed or hung counts as failed "
                             "(also CV_DEBUGGER_STRICT=1)")
    parser.add_argument("--update-tidy-baseline", action="store_true",
                        help="record the current clang-tidy findings as the accepted baseline")
    parser.add_argument("--update-cppcheck-baseline", action="store_true",
                        help="record the current cppcheck findings as the accepted baseline")
    parser.add_argument("--dry-run", action="store_true",
                        help="print what would run (commands, directories) without running anything")
    parser.add_argument("--self-test", action="store_true", help="run the unit tests of this package and exit")
    return parser.parse_args(argv)


def selected_phases(args: argparse.Namespace) -> tuple[list[tuple[str, str]], str | None]:
    """(phases in canonical order, debugger forced by --phase lldb/gdb or None)."""
    forced: str | None = None
    names: set[str] = set()
    for item in args.phase or [name for name, _ in PHASES if name not in OPT_IN_PHASES]:
        if item in PHASE_ALIASES:
            forced = item
            item = PHASE_ALIASES[item]
        names.add(item)
    return [(name, label) for name, label in PHASES if name in names], forced


def write_summary(ctx: Context, results: list[PhaseResult], started: float) -> bool:
    elapsed = time.monotonic() - started
    profile = ctx.profile
    all_ok = all(result.ok for result in results)
    lines = [
        "Coreverse Engine - C++ validation summary",
        f"Host: {profile.system} / {profile.arch}",
        f"Configuration: {ctx.config}",
        f"Generator: {ctx.generator}",
        f"Compiler: {profile.compiler_label}",
        f"Debugger: {profile.debugger or '(none)'}",
        f"Excluded CTest labels: {', '.join(ctx.exclude_labels) or '(none)'}",
        f"vcpkg triplet / CRT: {profile.triplet} / {profile.crt_note}",
        f"Elapsed: {elapsed:.1f} seconds",
        "",
    ]
    for result in results:
        if result.not_applicable:
            lines.append(f"{result.name.upper()}: SKIPPED | {result.not_applicable}")
            continue
        status = "PASS" if result.ok else "FAIL / INCOMPLETE"
        lines.append(
            f"{result.name.upper()}: {status} | configured={result.configured} "
            f"built={result.built} tested={result.tested} "
            f"tests={result.test_count} failures={result.failures} skipped={result.skipped}"
        )
        if result.detail:
            lines.append(f"  Detail: {result.detail}")
    lines.extend(["", "FINAL: " + ("ALL PHASES PASSED" if all_ok else "ONE OR MORE PHASES FAILED OR WERE INCOMPLETE")])
    if not ctx.dry_run:
        (ctx.logs / "summary.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")
    return all_ok


def run_debugger_phase(ctx: Context, env: dict[str, str]) -> tuple[bool, int, int, int]:
    if ctx.dry_run:
        print_status(f"  [dry-run] ctest --show-only=json-v1, then every test under {ctx.profile.debugger}")
        return True, 0, 0, 0
    json_path = ctx.logs / "debugger_ctest_tests.json"
    tests = discover_tests(ctx, env, json_path, ctx.logs / "debugger_ctest_discovery.log")
    if not tests:
        print_status("  No CTest tests were discovered for the debugger phase.")
        return False, 0, 1, 0
    name = ctx.profile.debugger or "lldb"
    backend = Backend(name=name, executable=ctx.tools[name], trust_exit_code=(name == "lldb"))
    log_path = ctx.logs / "debugger_under_debugger.log"
    summary = run_tests_under_debugger(
        build_dir=ctx.build_dir("debugger"), tests=tests, log_path=log_path, backend=backend, env=env,
        exe_suffix=ctx.profile.exe_suffix, config=ctx.config, strict=ctx.strict_debugger,
    )
    print_status(f"  {name} C++ tests: {summary.passed} passed, {summary.failed} failed, "
                 f"{summary.skipped} skipped; {summary.total} discovered")
    if summary.without_debugger:
        print_status(f"  WARNING: {len(summary.without_debugger)} test(s) ran without the debugger "
                     f"({name} crashed or hung): " + ", ".join(summary.without_debugger))
    print_status(f"  Detailed log: {log_path}")
    return summary.ok, summary.total, summary.failed, summary.skipped


def main(argv: Sequence[str] | None = None) -> int:
    args = parse_args(argv)

    if args.self_test:
        import unittest

        suite = unittest.defaultTestLoader.loadTestsFromName("cpp_validation.tests.test_validation")
        return 0 if unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful() else 1

    phases, forced_debugger = selected_phases(args)
    selected = {name for name, _ in phases}
    started = time.monotonic()
    root = repo_root()

    debugger_request = forced_debugger or args.debugger
    try:
        profile = build_profile(
            compiler=args.compiler, debugger=debugger_request, triplet=args.triplet,
            validation=args.validation, which=which_tool,
        )
    except HostError as exc:
        print_status(f"ERROR: {exc}")
        return 2

    ctx = Context(
        root=root, profile=profile, config=args.config, generator=GENERATOR, dry_run=args.dry_run,
        clean_vcpkg=args.clean_vcpkg, keep_build=args.keep_build, build_editor=not args.no_editor,
        exclude_labels=tuple(args.exclude_label),
        strict_debugger=args.strict_debugger or truthy(
            os.environ.get("CV_DEBUGGER_STRICT") or os.environ.get("CV_LLDB_STRICT") or "0"),
        env=os.environ.copy(),
    )

    print_status("Coreverse Engine C++ validation")
    print_status(f"Repository: {root}")
    print_status(f"Host: {profile.system}/{profile.arch}, compiler {profile.compiler_label}, "
                 f"triplet {profile.triplet}, debugger {profile.debugger or '(none)'}")
    if ctx.dry_run:
        print_status("DRY RUN: nothing is executed or deleted.")

    if not (root / "CMakeLists.txt").is_file():
        print_status("ERROR: devkit/scripts is not inside a repository with a root CMakeLists.txt.")
        return 2

    # Verify the repository and toolchain before removing any existing output.
    ready = toolchain.check_prerequisites(ctx, selected)
    if not ready and not ctx.dry_run:
        print_status("Prerequisites are missing; nothing was changed.")
        return 2

    env = toolchain.build_environment(ctx) if ready else ctx.env.copy()

    # Clean only this runner's build trees and logs; regular build presets stay untouched.
    if not ctx.keep_build:
        for path in [ctx.build_dir("debugger"), ctx.build_dir("lldb"), ctx.build_dir("asan"), ctx.build_dir("ubsan"),
                     ctx.build_dir("tidy"), ctx.build_dir("tsan"), ctx.build_dir("coverage")]:
            if path.exists():
                print_status(f"Cleaning: {path}")
                if not ctx.dry_run:
                    remove_tree(path)

    # vcpkg_installed is shared and kept between runs (see prepare_vcpkg_installed).
    toolchain.prepare_vcpkg_installed(ctx)
    if not ctx.dry_run:
        if ctx.logs.exists():
            remove_tree(ctx.logs)
        ctx.logs.mkdir(parents=True, exist_ok=True)
        toolchain.write_tool_versions(ctx)
        (ctx.logs / "summary.txt").write_text(
            "Coreverse Engine C++ validation started\n"
            f"Repository: {root}\nConfiguration: {ctx.config}\nGenerator: {ctx.generator}\n"
            f"Triplet: {profile.triplet}\n\n", encoding="utf-8")

    if "asan" in selected:
        toolchain.warn_missing_asan_runtime(ctx, env)

    results: list[PhaseResult] = []
    total = len(phases)
    for phase, display in phases:
        result = PhaseResult(name=display)
        results.append(result)
        position = f"[{len(results)}/{total}] {display}"
        if phase == "tsan" and profile.system == "windows":
            result.not_applicable = "ThreadSanitizer does not exist on Windows; run this phase on Linux (WSL2) or CI."
            print_status(f"\n{position}: SKIPPED. {result.not_applicable}")
            continue

        if phase == "lsan" and profile.system != "linux":
            result.not_applicable = "The LeakSanitizer phase runs on Linux only; run it on Linux (WSL2) or CI."
            print_status(f"\n{position}: SKIPPED. {result.not_applicable}")
            continue

        if phase == "coverage" and profile.system != "linux":
            result.not_applicable = "The coverage phase runs on Linux only; run it on Linux (WSL2) or CI."
            print_status(f"\n{position}: SKIPPED. {result.not_applicable}")
            continue

        print_status("")
        if phase == "cppcheck":
            print_status(f"{position}: analyse the C++ sources")
            result.configured = result.built = True     # it reads the sources only
            outcome = cppcheck.run_cppcheck_phase(ctx, env, update_baseline=args.update_cppcheck_baseline)
            result.tested = outcome.ran
            result.test_count = outcome.files
            result.failures = outcome.new_findings
            if not outcome.ran or outcome.new_findings:
                result.detail = outcome.detail
            continue

        print_status(f"{position}: configure")
        result.configured = toolchain.configure_phase(ctx, phase, env, run_logged)
        if not result.configured:
            result.detail = "CMake configure failed; see configure log."
            continue

        print_status(f"{position}: build all CMake targets")
        result.built = toolchain.build_phase(ctx, phase, env, run_logged)
        if not result.built:
            result.detail = "Build failed; see build log."
            continue

        if phase == "tidy":
            print_status(f"{position}: analyse the C++ sources")
            outcome = tidy.run_tidy_phase(ctx, env, update_baseline=args.update_tidy_baseline)
            result.tested = outcome.ran
            result.test_count = outcome.files
            result.failures = outcome.new_findings
            if not outcome.ran or outcome.new_findings:
                result.detail = outcome.detail
            continue

        if phase == "coverage":
            print_status(f"{position}: run the tests and measure C++ and Rust coverage")
            coverage_env = env.copy()
            toolchain.apply_validation_layer_env(ctx, coverage_env, phase)
            toolchain.sanitizer_env(phase, coverage_env)
            measured = coverage.run_coverage_phase(ctx, coverage_env)
            result.tested = measured.ok
            result.test_count = measured.tests
            result.failures = measured.failures
            result.skipped = measured.skipped
            result.detail = "\n".join(filter(None, [
                "" if measured.ok else "Tests or coverage tools failed; see coverage_*.log.", measured.summary]))
            continue

        print_status(f"{position}: execute the complete CTest suite")
        phase_env = env.copy()
        toolchain.apply_validation_layer_env(ctx, phase_env, phase)
        toolchain.sanitizer_env(phase, phase_env)
        if phase == "debugger":
            ok, count, failures, skipped = run_debugger_phase(ctx, phase_env)
        elif phase == "tsan":
            # The Vulkan loader, layer and drivers are not instrumented: CPU tests only.
            cpu_only = replace(ctx, exclude_labels=tuple(dict.fromkeys((*ctx.exclude_labels, "gpu"))))
            ok, count, failures, skipped = run_ctest_phase(cpu_only, phase, phase_env)
        elif phase == "lsan":
            # CPU tests without a window: Vulkan drivers and GUI libraries keep allocations
            # until the process exits, which would bury the engine's own leaks.
            narrowed = replace(ctx, exclude_labels=tuple(dict.fromkeys((*ctx.exclude_labels, "gpu", "gui"))))
            ok, count, failures, skipped = run_ctest_phase(narrowed, phase, phase_env)
        else:
            ok, count, failures, skipped = run_ctest_phase(ctx, phase, phase_env)
        result.tested = ok
        result.test_count = count
        result.failures = failures
        result.skipped = skipped
        if not ok:
            result.detail = "One or more tests failed, were skipped unexpectedly, or test execution was incomplete."

    all_ok = write_summary(ctx, results, started)
    print_status("")
    if ctx.dry_run:
        print_status("DRY RUN finished; nothing was executed.")
        return 0 if ready else 2
    print_status("ALL SELECTED PHASES PASSED." if all_ok else "ONE OR MORE PHASES FAILED OR WERE INCOMPLETE.")
    if not ctx.dry_run:
        print_status(f"Summary: {ctx.logs / 'summary.txt'}")
        print_status(f"Logs: {ctx.logs}")
    return 0 if all_ok else 1
