"""Unit tests for the C++ validation tool (run: python devkit/scripts/run_cpp_validation.py --self-test).

The debugger loop is exercised with fake debugger scripts, so no real lldb/gdb is needed.
"""

from __future__ import annotations

import os
import stat
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path
from types import SimpleNamespace

from cpp_validation import cli, coverage, cppcheck, findings, host, tidy, toolchain
from cpp_validation.common import find_on_path
from cpp_validation.context import Context
from cpp_validation.debugger import Backend, as_int_set, run_tests_under_debugger, session_timeout_seconds
from cpp_validation.ctest_tools import parse_ctest_xml

POSIX = os.name == "posix"


def no_tools(_name: str):
    return None


def tools(*names: str):
    return lambda name: f"/usr/bin/{name}" if name in names else None


class HostProfileTests(unittest.TestCase):
    def test_triplets(self):
        self.assertEqual(host.default_triplet("windows", "x64"), "x64-windows-static")
        self.assertEqual(host.default_triplet("linux", "x64"), "x64-linux")
        self.assertEqual(host.default_triplet("linux", "arm64"), "arm64-linux")
        self.assertEqual(host.default_triplet("macos", "arm64"), "arm64-osx")

    def test_unsupported_host(self):
        with self.assertRaises(host.HostError):
            host.detect_system("FreeBSD")
        with self.assertRaises(host.HostError):
            host.detect_arch("riscv64")

    def test_compiler_choice(self):
        self.assertEqual(host.choose_compiler("windows", "auto", no_tools)[2], "clang-cl")
        self.assertEqual(host.choose_compiler("linux", "auto", tools("clang", "clang++"))[2], "clang")
        self.assertEqual(host.choose_compiler("linux", "auto", tools("gcc"))[2], "gcc")
        self.assertEqual(host.choose_compiler("macos", "auto", no_tools)[:2], ("clang", "clang++"))
        with self.assertRaises(host.HostError):
            host.choose_compiler("macos", "gcc", no_tools)

    def test_debugger_choice(self):
        both = tools("gdb", "lldb")
        self.assertEqual(host.choose_debugger("linux", "auto", "gcc", both), "gdb")
        self.assertEqual(host.choose_debugger("linux", "auto", "clang", both), "lldb")
        self.assertEqual(host.choose_debugger("linux", "auto", "clang", tools("gdb")), "gdb")
        self.assertIsNone(host.choose_debugger("linux", "auto", "gcc", no_tools))
        self.assertIsNone(host.choose_debugger("linux", "none", "gcc", both))
        self.assertEqual(host.choose_debugger("windows", "auto", "clang-cl", both), "lldb")
        with self.assertRaises(host.HostError):
            host.choose_debugger("windows", "gdb", "clang-cl", both)

    def test_validation_layer_default(self):
        mac = host.build_profile(which=no_tools, system_name="Darwin", machine="arm64")
        lin = host.build_profile(which=no_tools, system_name="Linux", machine="x86_64")
        self.assertFalse(mac.validation_layers)
        self.assertTrue(lin.validation_layers)
        self.assertFalse(host.build_profile(which=no_tools, system_name="Linux", machine="x86_64",
                                            validation=False).validation_layers)


class CMakeArgumentTests(unittest.TestCase):
    def make_ctx(self, system_name: str, machine: str, **kw) -> Context:
        profile = host.build_profile(which=tools("clang", "clang++", "lldb"), system_name=system_name,
                                     machine=machine, **kw)
        return Context(root=Path("/repo"), profile=profile, config="RelWithDebInfo", generator=host.GENERATOR,
                       tools={"mt.exe": "C:/kits/mt.exe"})

    def test_windows_arguments(self):
        args = toolchain.cmake_common_args(self.make_ctx("Windows", "AMD64"), Path("/repo/build/x"))
        self.assertIn("-DCMAKE_C_COMPILER=clang-cl", args)
        self.assertIn("-DVCPKG_TARGET_TRIPLET=x64-windows-static", args)
        self.assertIn("-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded", args)
        self.assertTrue(any(a.startswith("-DCMAKE_MT:FILEPATH=") for a in args))
        self.assertIn("-DRENDERER_FORCE_VALIDATION=ON", args)

    def test_a_long_checkout_path_moves_the_vcpkg_build_trees(self):
        long_root = Path("D:/a/Coreverse-Engine/Coreverse-Engine")
        short = toolchain.vcpkg_short_roots(long_root, {})
        self.assertEqual(len(short), 2)
        self.assertTrue(short[0].startswith("--x-buildtrees-root="))
        self.assertTrue(short[1].startswith("--x-packages-root="))
        self.assertEqual(toolchain.vcpkg_short_roots(Path("D:/coreverse-engine"), {}), [])

    def test_the_short_root_can_be_chosen_or_switched_off(self):
        root = Path("D:/a/Coreverse-Engine/Coreverse-Engine")
        chosen = toolchain.vcpkg_short_roots(root, {"CV_VCPKG_SHORT_ROOT": "C:/vs"})
        self.assertEqual(chosen, ["--x-buildtrees-root=C:/vs/bt", "--x-packages-root=C:/vs/pk"])
        self.assertEqual(toolchain.vcpkg_short_roots(root, {"CV_VCPKG_SHORT_ROOT": "off"}), [])
        # A short path is moved only when asked to.
        self.assertEqual(len(toolchain.vcpkg_short_roots(Path("D:/x"), {"CV_VCPKG_SHORT_ROOT": "C:/vs"})), 2)

    def test_linux_arguments(self):
        args = toolchain.cmake_common_args(self.make_ctx("Linux", "x86_64"), Path("/repo/build/x"))
        self.assertIn("-DCMAKE_CXX_COMPILER=clang++", args)
        self.assertIn("-DVCPKG_TARGET_TRIPLET=x64-linux", args)
        self.assertFalse(any("MSVC_RUNTIME" in a or "CMAKE_MT" in a for a in args))

    def test_macos_has_no_validation_by_default(self):
        args = toolchain.cmake_common_args(self.make_ctx("Darwin", "arm64"), Path("/repo/build/x"))
        self.assertIn("-DVCPKG_TARGET_TRIPLET=arm64-osx", args)
        self.assertFalse(any("vulkan-validation" in a or "RENDERER_FORCE_VALIDATION" in a for a in args))

    def test_sanitizer_options(self):
        env = {"ASAN_OPTIONS": "x", "UBSAN_OPTIONS": "y"}
        toolchain.sanitizer_env("asan", env)
        self.assertIn("detect_leaks=0", env["ASAN_OPTIONS"])
        self.assertNotIn("UBSAN_OPTIONS", env)
        toolchain.sanitizer_env("ubsan", env)
        self.assertIn("halt_on_error=1", env["UBSAN_OPTIONS"])
        self.assertNotIn("ASAN_OPTIONS", env)


class TidyTests(unittest.TestCase):
    ROOT = Path(os.path.abspath("repo"))

    def test_one_command_per_project_source(self):
        source = str(self.ROOT / "engine" / "cpp" / "a.cpp")
        database = [
            {"file": source, "output": "x/Debug/a.obj"},
            {"file": source, "output": "x/Release/a.obj"},
            {"file": str(self.ROOT / "build" / "moc_a.cpp")},
            {"file": str(self.ROOT / "third_party" / "b.cpp")},
        ]
        chosen = tidy.select_commands(self.ROOT, database, "Release")
        self.assertEqual([entry["output"] for entry in chosen], ["x/Release/a.obj"])

    def test_only_findings_beyond_the_baseline_are_new(self):
        source = self.ROOT / "tests" / "cpp" / "a.cpp"
        output = "\n".join([
            f"{source}:3:1: warning: bad name [readability-identifier-naming]",
            f"{source}:9:1: warning: bad name [readability-identifier-naming]",
            f"{source}:9:1: warning: bad name [readability-identifier-naming]",
            f"{source}:12:2: error: no such file [clang-diagnostic-error]",
            "note: not a finding",
        ])
        findings = tidy.parse_findings(self.ROOT, output)
        self.assertEqual(len(findings), 3)
        key = "tests/cpp/a.cpp|readability-identifier-naming|bad name"
        new = tidy.new_findings(findings, {key: 1})
        self.assertEqual([finding.line for finding in new], [9, 12])


class BaselinePathTests(unittest.TestCase):
    def test_one_baseline_per_platform(self):
        ctx = SimpleNamespace(root=Path("repo"), profile=SimpleNamespace(system="linux"))
        path = findings.platform_baseline(ctx, Path("baselines/cppcheck.json"))
        self.assertEqual(path, Path("repo/baselines/cppcheck-linux.json"))


class CppcheckTests(unittest.TestCase):
    ROOT = Path(os.path.abspath("repo"))

    def test_xml_findings_and_analysis_failures(self):
        xml = (
            '<results><errors>'
            '<error id="useStlAlgorithm" severity="style" msg="m">'
            '<location file="engine/cpp/a.cpp" line="3" column="1"/></error>'
            '<error id="syntaxError" severity="error" msg="s">'
            '<location file="engine/cpp/a.cpp" line="9" column="1"/></error>'
            '<error id="checkersReport" severity="information" msg="i"/>'
            '</errors></results>'
        )
        findings = cppcheck.parse_xml(self.ROOT, xml)
        self.assertEqual(len(findings), 2)
        accepted = {finding.key: 1 for finding in findings}
        # A file that could not be analysed fails the phase even if it is in the baseline.
        self.assertEqual([f.check for f in tidy.new_findings(findings, accepted)], ["syntaxError"])

    def test_qt_library_only_for_qt_sources(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ("engine/cpp/editor/a.cpp", "engine/cpp/renderer/b.cpp"):
                (root / name).parent.mkdir(parents=True, exist_ok=True)
                (root / name).touch()
            groups = cppcheck.source_groups(root)
            self.assertEqual(groups["qt"], ["engine/cpp/editor/a.cpp"])
            self.assertEqual(groups["plain"], ["engine/cpp/renderer/b.cpp"])


class ThreadSanitizerTests(unittest.TestCase):
    def test_environment(self):
        env = {"TSAN_OPTIONS": "stale", "ASAN_OPTIONS": "stale"}
        toolchain.sanitizer_env("tsan", env)
        self.assertNotIn("ASAN_OPTIONS", env)
        self.assertIn("halt_on_error=1", env["TSAN_OPTIONS"])
        self.assertIn("tsan-suppressions.txt", env["TSAN_OPTIONS"])


class LeakSanitizerTests(unittest.TestCase):
    def test_environment(self):
        env: dict[str, str] = {"LSAN_OPTIONS": "stale"}
        toolchain.sanitizer_env("lsan", env)
        self.assertIn("detect_leaks=1", env["ASAN_OPTIONS"])
        self.assertIn("lsan-suppressions.txt", env["LSAN_OPTIONS"])

    def test_other_phases_do_not_look_for_leaks(self):
        env: dict[str, str] = {"LSAN_OPTIONS": "stale"}
        toolchain.sanitizer_env("asan", env)
        self.assertIn("detect_leaks=0", env["ASAN_OPTIONS"])
        self.assertNotIn("LSAN_OPTIONS", env)


class CoverageTests(unittest.TestCase):
    def test_coverage_only_runs_when_asked_for(self):
        default, _ = cli.selected_phases(cli.parse_args([]))
        self.assertNotIn("coverage", [name for name, _ in default])
        asked, _ = cli.selected_phases(cli.parse_args(["--phase", "coverage"]))
        self.assertEqual([name for name, _ in asked], ["coverage"])

    def test_modules_are_summed_and_listed_least_covered_first(self):
        root = Path(tempfile.gettempdir())

        def entry(path: str, covered: int, count: int):
            return {"filename": str(root / path), "summary": {"lines": {"covered": covered, "count": count}}}

        export = {"data": [{"files": [
            entry("engine/cpp/math/include/a.hpp", 9, 10), entry("engine/rust/crates/ecs/src/lib.rs", 1, 10),
            entry("engine/rust/crates/ecs/src/world.rs", 1, 10)]}]}
        modules = coverage.aggregate(export, root)
        self.assertEqual(modules["engine/rust/crates/ecs"]["lines"], (2, 20))
        self.assertEqual(modules["engine/cpp/math"]["lines"], (9, 10))
        table = coverage.format_table("All", modules).splitlines()
        self.assertIn("36.7%", table[0])
        self.assertIn("engine/rust/crates/ecs", table[1])


class LabelExclusionTests(unittest.TestCase):
    def test_label_exclusion_arguments(self):
        from cpp_validation.ctest_tools import label_exclusion

        profile = host.build_profile(which=no_tools, system_name="Linux", machine="x86_64")
        ctx = Context(root=Path("/repo"), profile=profile, config="RelWithDebInfo", generator=host.GENERATOR)
        self.assertEqual(label_exclusion(ctx), [])
        ctx.exclude_labels = ("gpu",)
        self.assertEqual(label_exclusion(ctx), ["-LE", "^gpu$"])
        ctx.exclude_labels = ("gpu", "editor")
        self.assertEqual(label_exclusion(ctx), ["-LE", "^gpu$|^editor$"])


class OutputParsingTests(unittest.TestCase):
    def test_lldb_exit_status(self):
        backend = Backend("lldb", "lldb", True)
        self.assertEqual(backend.exit_status("Process 12 exited with status = 3 (0x00000003)"), 3)
        self.assertIsNone(backend.exit_status("(lldb) run\nProcess 12 stopped"))

    def test_gdb_exit_status_is_octal(self):
        backend = Backend("gdb", "gdb", False)
        self.assertEqual(backend.exit_status("[Inferior 1 (process 7) exited normally]"), 0)
        self.assertEqual(backend.exit_status("[Inferior 1 (process 7) exited with code 12]"), 10)
        self.assertIsNone(backend.exit_status("Program received signal SIGSEGV"))

    def test_infrastructure_crash_detection(self):
        self.assertTrue(Backend("lldb", "lldb", True).infrastructure_crashed("PLEASE submit a bug report to ..."))
        self.assertFalse(Backend("lldb", "lldb", True).infrastructure_crashed("Process 1 stopped, SIGSEGV"))
        self.assertTrue(Backend("gdb", "gdb", False).infrastructure_crashed("ptrace: Operation not permitted."))

    def test_property_helpers(self):
        self.assertEqual(as_int_set([77, "x", 3]), {77, 3})

    def test_timeout_default_and_override(self):
        os.environ.pop("CV_DEBUGGER_TIMEOUT", None)
        os.environ.pop("CV_LLDB_TIMEOUT", None)
        self.assertEqual(session_timeout_seconds(120), 60)
        os.environ["CV_DEBUGGER_TIMEOUT"] = "25"
        try:
            self.assertEqual(session_timeout_seconds(120), 25)
        finally:
            del os.environ["CV_DEBUGGER_TIMEOUT"]

    def test_junit_summary(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "r.xml"
            path.write_text('<testsuite tests="25" failures="1" errors="0" skipped="2"/>')
            self.assertEqual(parse_ctest_xml(path), (25, 1, 0, 2))
            self.assertEqual(parse_ctest_xml(Path(tmp) / "missing.xml"), (0, 1, 0, 0))

    def test_find_on_path_finds_dlls(self):
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "clang_rt.asan_dynamic-x86_64.dll").write_bytes(b"x")
            search = os.pathsep.join(["/nonexistent", tmp])
            self.assertIsNotNone(find_on_path("clang_rt.asan_dynamic-x86_64.dll", search))
            self.assertIsNone(find_on_path("other.dll", search))


@unittest.skipUnless(POSIX, "fake debugger scripts need a POSIX shebang")
class DebuggerLoopTests(unittest.TestCase):
    """A fake 'lldb' (a Python script) stands in for the debugger."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)
        (self.dir / "tests").mkdir(parents=True)

    def tearDown(self):
        self.tmp.cleanup()

    def script(self, name: str, body: str) -> Path:
        path = self.dir / name
        path.write_text(f"#!{sys.executable}\n" + textwrap.dedent(body))
        path.chmod(path.stat().st_mode | stat.S_IXUSR)
        return path

    def run_loop(self, debugger_body: str, program_exit: int = 0, timeout: float = 2.0, strict: bool = False):
        program = self.script("prog", f"import sys\nprint('program ran')\nsys.exit({program_exit})\n")
        debugger = self.script("fake-lldb", debugger_body)
        tests = [{"name": "demo", "command": [str(program)],
                  "properties": [{"name": "WORKING_DIRECTORY", "value": str(self.dir)}]}]
        backend = Backend("lldb", str(debugger), True)
        return run_tests_under_debugger(
            build_dir=self.dir, tests=tests, log_path=self.dir / "log.txt", backend=backend,
            env=dict(os.environ), exe_suffix="", config="RelWithDebInfo", strict=strict,
            session_timeout=timeout)

    def test_normal_pass(self):
        summary = self.run_loop("print('Process 1 exited with status = 0 (0x0)')\n")
        self.assertEqual((summary.passed, summary.failed), (1, 0))
        self.assertTrue(summary.ok)
        self.assertEqual(summary.without_debugger, [])

    def test_program_failure_is_a_failure(self):
        summary = self.run_loop("print('Process 1 exited with status = 1 (0x1)')\n")
        self.assertEqual((summary.passed, summary.failed), (0, 1))

    def test_hung_debugger_falls_back_to_plain_run(self):
        summary = self.run_loop("import time\ntime.sleep(30)\n", timeout=1.0)
        self.assertEqual((summary.passed, summary.failed), (1, 0))
        self.assertEqual(summary.without_debugger, ["demo"])

    def test_hung_debugger_with_failing_program_fails(self):
        summary = self.run_loop("import time\ntime.sleep(30)\n", program_exit=2, timeout=1.0)
        self.assertEqual((summary.passed, summary.failed), (0, 1))

    def test_strict_mode_fails_a_hung_debugger(self):
        summary = self.run_loop("import time\ntime.sleep(30)\n", timeout=1.0, strict=True)
        self.assertEqual((summary.passed, summary.failed), (0, 1))

    def test_debugger_crash_falls_back(self):
        summary = self.run_loop("print('PLEASE submit a bug report to https://x')\nraise SystemExit(3)\n")
        self.assertEqual(summary.without_debugger, ["demo"])
        self.assertTrue(summary.ok)

    def test_missing_executable_fails(self):
        backend = Backend("lldb", "/bin/true", True)
        tests = [{"name": "ghost", "command": [str(self.dir / "nope")], "properties": []}]
        summary = run_tests_under_debugger(
            build_dir=self.dir, tests=tests, log_path=self.dir / "log.txt", backend=backend,
            env=dict(os.environ), exe_suffix="", config="RelWithDebInfo", strict=False)
        self.assertEqual(summary.failed, 1)


if __name__ == "__main__":
    unittest.main()
