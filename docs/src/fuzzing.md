# Fuzzing

Fuzzing feeds generated input to the code that reads data it did not write. Linux only (WSL2 works);
the normal build does not know about any of it.

| Targets | Tool | Code under test |
|---|---|---|
| `fuzz/rust/` | cargo-fuzz (nightly Rust) | project documents, JSON and binary readers, VFS paths through the FFI |
| `fuzz/cpp/` | Google FuzzTest (Clang) | `Json.cpp`, shader reflection, texture files |

```bash
cargo +nightly install --locked cargo-fuzz
python3 devkit/scripts/run_fuzz.py --seconds 60
python3 devkit/scripts/run_fuzz.py --only cpp --target Renderer.JsonParseDoesNotCrash --seconds 600
```

The C++ run needs `clang`, `cmake` and `ninja`, and downloads FuzzTest on first use. For the Rust run
with a non-default toolchain, set `RUSTUP_TOOLCHAIN=nightly`.

CI (`.github/workflows/fuzz.yml`) runs 60 seconds per target on pull requests and 15 minutes nightly.

## When a target fails

The input is in `logs/fuzz/<target>/` (in CI: the `fuzz-crashes-*` artifact).

1. Reproduce. Rust: `cargo +nightly fuzz run --fuzz-dir fuzz/rust <target> <file>`. C++: the log
   prints the failing value and how to replay it.
2. Fix the bug.
3. Keep the input. Rust: copy it to `fuzz/regressions/<target>/`, which every later run reads. C++:
   add the value to the seeds of the `FUZZ_TEST` in `fuzz/cpp/renderer_fuzz_test.cc`.
