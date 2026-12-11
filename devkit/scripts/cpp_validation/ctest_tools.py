"""CTest helpers: JUnit result parsing, test discovery and the plain CTest run."""

from __future__ import annotations

import json
import re
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import Any

from .common import path_arg, print_status, run_capture, run_logged, tail_text
from .context import Context
from .toolchain import diagnose_loader_failure


def label_exclusion(ctx: Context) -> list[str]:
    """`-LE <regex>` for --exclude-label (CTest ORs several -LE regexes only through one regex)."""
    if not ctx.exclude_labels:
        return []
    return ["-LE", "|".join(f"^{label}$" for label in ctx.exclude_labels)]


def parse_ctest_xml(xml_path: Path) -> tuple[int, int, int, int]:
    """(tests, failures, errors, skipped) of a CTest --output-junit file."""
    try:
        root = ET.parse(xml_path).getroot()
        return (
            int(root.attrib.get("tests", "0")),
            int(root.attrib.get("failures", "0")),
            int(root.attrib.get("errors", "0")),
            int(root.attrib.get("skipped", "0")),
        )
    except (OSError, ET.ParseError, ValueError):
        return 0, 1, 0, 0


def run_ctest_phase(
    ctx: Context, phase: str, env: dict[str, str]
) -> tuple[bool, int, int, int]:
    """Run the complete CTest suite of one build tree. Returns (ok, tests, failures, skipped)."""
    build_dir = ctx.build_dir(phase)
    xml_report = ctx.logs / f"{phase}_ctest.xml"
    output_log = ctx.logs / f"{phase}_ctest.log"
    console_log = ctx.logs / f"{phase}_ctest_console.log"
    command = [
        ctx.tools.get("ctest", "ctest"),
        "--test-dir", path_arg(build_dir),
        "-C", ctx.config,
        "--output-on-failure",
        "--no-tests=error",
        "--output-junit", path_arg(xml_report),
        "--output-log", path_arg(output_log),
    ]
    command += label_exclusion(ctx)
    code = run_logged(command, console_log, cwd=ctx.root, env=env, dry_run=ctx.dry_run)
    if ctx.dry_run:
        return True, 0, 0, 0
    count, failures, errors, skipped = parse_ctest_xml(xml_report)
    ok = code == 0 and count > 0 and failures == 0 and errors == 0
    if not ok:
        diagnose_loader_failure(ctx, phase, console_log, env)
        print_status(f"  CTEST FAILED or incomplete. See {console_log} and {output_log}")
        print_status(tail_text(console_log))
    return ok, count, failures + errors, skipped


def discover_tests(ctx: Context, env: dict[str, str], json_path: Path, log_path: Path) -> list[dict[str, Any]] | None:
    """`ctest --show-only=json-v1` of the debugger build tree. None when it fails."""
    command = [
        ctx.tools.get("ctest", "ctest"), "--test-dir", path_arg(ctx.build_dir("debugger")),
        "-C", ctx.config, "--show-only=json-v1",
    ]
    command += label_exclusion(ctx)
    code, text = run_capture(command, env, ctx.root)
    log_path.write_text(f"COMMAND: {' '.join(command)}\nEXIT CODE: {code}\n\n{text}", encoding="utf-8")
    if code != 0:
        print_status(f"  CTest discovery failed. See {log_path}")
        return None
    match = re.search(r"\{.*\}", text, re.DOTALL)
    if not match:
        print_status(f"  CTest discovery printed no JSON. See {log_path}")
        return None
    try:
        data = json.loads(match.group(0))
    except json.JSONDecodeError as exc:
        print_status(f"  CTest discovery JSON is invalid ({exc}). See {log_path}")
        return None
    json_path.write_text(json.dumps(data, indent=2), encoding="utf-8")
    tests = data.get("tests", [])
    return [t for t in tests if isinstance(t, dict)]
