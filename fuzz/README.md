# Fuzzing Yonk

The first target, `merge_files`, feeds arbitrary bytes to
`yonk_core::merge_files`, which must never panic (no panics on user input).
It also asserts a few properties that hold for any input: a side that didn't
change yields the other side, and a conflict outcome has at least one block.

Input layout: byte 0 picks the path, and so the language (`.ts`, `.tsx`,
`.js`, `.jsx`, `.py`, `.go`, `.txt`, `.mjs`); its high bit also lowers
`max_file_bytes` to 64 so the too-large fallback is fuzzed. The remaining
bytes are split on NUL into base, ours and theirs, decoded lossily as UTF-8.
`seeds/merge_files/` holds one small 3-way merge per language.

A second target, `delete_vs_change`, hunts false clean merges. Its bytes
drive the generator in `crates/yonk-core/src/merge/delete_vs_change.rs`
(shared with the property test `merge::delete_vs_change_tests`): one side
deletes a function or method, sometimes with its import, and the other edits,
moves, renames, wraps in an `if` block or a class, unwraps, turns into a Go
closure or moves out of its class that same code, in TypeScript, JavaScript,
Python and Go. The merge must conflict, or be clean only where git's line
merge is clean and byte-identical to it. `seeds/delete_vs_change/` holds one
seed per language; run it like `merge_files`, with `-max_len=64`.

A third target, `structured`, feeds the structured mergers (JSON, YAML, TOML,
lockfiles, Markdown, changelogs and the other formats listed in
`fuzz_targets/structured.rs`) directly and through `merge_files`, and asserts
that divergent edits of one value conflict. `seeds/structured/` holds its
seeds; run it like `merge_files`, with `-max_len=4096`.

This crate has its own `[workspace]`, so `cargo test --workspace` never
builds libFuzzer. CI covers it instead: the `fuzz` job
(`.github/workflows/fuzz.yml`, called from `ci.yml`) runs fmt, clippy and a
plain build, then the stable instrumented build below, and fuzzes each
target (`merge_files`, `delete_vs_change` and `structured`) for 60 s from
its seeds; a crash fails CI and uploads `fuzz/artifacts/`. Start the
workflow by hand from the Actions tab to fuzz longer (`seconds` input).

## With cargo-fuzz (nightly)

```bash
cargo install cargo-fuzz
cd fuzz
mkdir -p corpus/merge_files && cp seeds/merge_files/* corpus/merge_files/
cargo +nightly fuzz run merge_files -- -max_total_time=60 -max_len=4096
```

Crashes land in `fuzz/artifacts/merge_files/`; replay one with
`cargo +nightly fuzz run merge_files fuzz/artifacts/merge_files/<file>`.

## On stable (no sanitizers)

The target also builds and runs on stable Rust with coverage
instrumentation passed as codegen flags. `--target` keeps the flags off build
scripts:

```bash
cd fuzz
cargo build   # the plain build check
RUSTFLAGS="-Cpasses=sancov-module -Cllvm-args=-sanitizer-coverage-level=4 \
  -Cllvm-args=-sanitizer-coverage-inline-8bit-counters \
  -Cllvm-args=-sanitizer-coverage-pc-table \
  -Cllvm-args=-sanitizer-coverage-trace-compares \
  -Cdebug-assertions -Coverflow-checks" \
  cargo build --release --target x86_64-unknown-linux-gnu
mkdir -p corpus && cp seeds/merge_files/* corpus/
./target/x86_64-unknown-linux-gnu/release/merge_files corpus \
  -max_total_time=60 -max_len=4096 -artifact_prefix=artifacts/
```

## A short run (recorded 2026-12-12)

The stable recipe above, from the three seeds: 120 s then 60 s more,
about 1.0 million executions (about 6,000/s), coverage grew from 2003 to 2082
edges and the corpus to about 1,300 inputs, with no crash, panic or
assertion failure. A further 120 s on the main that has the xdiff port and
class-member splitting (about 530,000 executions, coverage 2186 to 2269
edges) found none either.

## Property tests

The fuzzer looks for panics. False clean merges (the worst bug) are hunted
by the property tests in `crates/yonk-core/tests/property.rs`:

```bash
cargo test -p yonk-core --test property
PROPTEST_CASES=20000 PROPTEST_RNG_SEED=7 cargo test -p yonk-core --test property
cargo test -p yonk-core --test property -- --ignored   # known false conflicts
```

## delete_vs_change (recorded 2026-12-12)

The stable recipe with `-max_len=64`, on the merged branch (main at #116):
from the four seeds, 576 s then 61 s more on the same corpus, about 2.17
million executions (about 3,400/s), coverage 2,616 edges, corpus about 500
inputs, with no false clean merge, wrong clean merge, false conflict on an
untouched target, or panic. An earlier 601 s run (2.11 million executions)
before merging main found none either.
