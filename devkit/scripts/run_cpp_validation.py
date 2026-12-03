#!/usr/bin/env python3
"""Coreverse Engine C++ validation: every CTest test under a debugger (lldb/gdb), then the
AddressSanitizer and UndefinedBehaviorSanitizer builds. Windows, Linux and macOS, standard
library only.

    python devkit/scripts/run_cpp_validation.py                 # all phases
    python devkit/scripts/run_cpp_validation.py --phase asan    # one phase
    python devkit/scripts/run_cpp_validation.py --dry-run       # show what would run
    python devkit/scripts/run_cpp_validation.py --self-test     # unit tests of this tool

Windows: start it from a Visual Studio x64 Developer Command Prompt (clang-cl needs the
MSVC environment). Details: docs/src/cpp-validation.md
"""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from cpp_validation.cli import main  # noqa: E402

if __name__ == "__main__":
    raise SystemExit(main())
