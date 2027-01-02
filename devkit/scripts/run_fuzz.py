#!/usr/bin/env python3
"""Run the fuzz targets (docs/src/fuzzing.md). The same command locally and in CI.

  python3 devkit/scripts/run_fuzz.py --seconds 60            every target, one minute each
  python3 devkit/scripts/run_fuzz.py --only rust --target ffi_vfs_path --seconds 600

Crashing inputs are written to logs/fuzz/. Exit code 1 if any target failed.
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LOGS = ROOT / "logs" / "fuzz"
RUST_TARGETS = ("project_documents", "serialization_json", "serialization_binary", "ffi_vfs_path")
CPP_TESTS = ("Renderer.JsonParseDoesNotCrash", "Renderer.ShaderReflectionDoesNotCrash",
             "Renderer.AcceptedTextureCanBeWrittenAgain")


def run(command: list[str], env: dict[str, str] | None = None) -> bool:
    print("$ " + " ".join(command), flush=True)
    return subprocess.run(command, cwd=ROOT, env=env, check=False).returncode == 0


def fuzz_rust(targets: list[str], seconds: int) -> list[str]:
    failed = []
    for target in targets:
        corpus = ROOT / "fuzz" / "rust" / "corpus" / target
        artifacts = LOGS / target
        corpus.mkdir(parents=True, exist_ok=True)
        artifacts.mkdir(parents=True, exist_ok=True)
        # The first directory collects new inputs; the others are only read.
        inputs = [corpus, ROOT / "fuzz" / "seeds" / target]
        regressions = ROOT / "fuzz" / "regressions" / target
        if regressions.is_dir():
            inputs.append(regressions)
        if not run(["cargo", "fuzz", "run", "--fuzz-dir", "fuzz/rust", target, *map(str, inputs), "--",
                    f"-max_total_time={seconds}", "-timeout=10", "-max_len=65536",
                    f"-artifact_prefix={artifacts}{os.sep}"]):
            failed.append(target)
    return failed


def fuzz_cpp(tests: list[str], seconds: int) -> list[str]:
    build = ROOT / "build" / "fuzz-cpp"
    if not run(["cmake", "-S", "fuzz/cpp", "-B", str(build), "-G", "Ninja", "-DCMAKE_BUILD_TYPE=RelWithDebInfo",
                "-DCMAKE_C_COMPILER=clang", "-DCMAKE_CXX_COMPILER=clang++", "-DFUZZTEST_FUZZING_MODE=on"]):
        return ["cpp configure"]
    if not run(["cmake", "--build", str(build), "--target", "renderer_fuzz_test"]):
        return ["cpp build"]
    failed = []
    for test in tests:
        artifacts = LOGS / test
        artifacts.mkdir(parents=True, exist_ok=True)
        env = {**os.environ, "FUZZTEST_REPRODUCERS_OUT_DIR": str(artifacts)}
        if not run([str(build / "renderer_fuzz_test"), f"--fuzz={test}", f"--fuzz_for={seconds}s"], env):
            failed.append(test)
    return failed


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--only", choices=("rust", "cpp"), help="default: both")
    parser.add_argument("--target", help="one target or test name")
    parser.add_argument("--seconds", type=int, default=60, help="fuzzing time per target (default: 60)")
    args = parser.parse_args(argv)

    if sys.platform != "linux":
        print("Fuzzing is supported on Linux only; use WSL2 or CI.")
        return 2
    if args.target and args.target not in (*RUST_TARGETS, *CPP_TESTS):
        parser.error(f"unknown target; one of: {', '.join((*RUST_TARGETS, *CPP_TESTS))}")
    if args.seconds < 1:
        parser.error("--seconds must be at least 1")

    rust = [t for t in RUST_TARGETS if args.only != "cpp" and args.target in (None, t)]
    cpp = [t for t in CPP_TESTS if args.only != "rust" and args.target in (None, t)]
    needed = (["cargo", "cargo-fuzz"] if rust else []) + (["cmake", "ninja", "clang", "clang++"] if cpp else [])
    missing = [name for name in needed if shutil.which(name) is None]
    if missing:
        print("Missing on PATH: " + ", ".join(missing))
        return 2

    failed = fuzz_rust(rust, args.seconds) if rust else []
    failed += fuzz_cpp(cpp, args.seconds) if cpp else []
    print("FAILED: " + ", ".join(failed) if failed else "All fuzz targets passed.")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
