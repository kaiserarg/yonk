# Instructions for coding agents

Yonk merges code function by function instead of line by line, so that parallel work stops hitting
false merge conflicts. [CONTRIBUTING.md](CONTRIBUTING.md) has the rules for every change: read it
first, and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) before you change core code. In short:

- **Fallback is sacred.** Any error in entity-level merging falls back to a line-level merge, never
  to a crash or a wrong clean merge. A conflict is always an acceptable answer.
- **Stay in scope.** Each command has its own module, `crates/yonk/src/<cmd>.rs`, and each core
  feature its own in `crates/yonk-core/src/`. Keep edits to `Cargo.toml`, `lib.rs` and `main.rs` small.
- **Tests with every change**, table-driven or as fixtures under `tests/fixtures/` where that fits.
- **No `unsafe`, no panics on user input, no network access at runtime.** Parse each version once:
  the merge driver is called thousands of times a day.
- **A new or changed subcommand**: run `UPDATE_AGENT_DOCS=1 cargo test -p yonk --lib agent_docs`.
  Never edit the command tables by hand.
- Commit messages are conventional: `feat(core): ...`, `fix(cli): ...`, `test: ...`, `docs: ...`.

## Tests

The whole suite takes over 20 minutes, so run what you need:

```bash
cargo test -p yonk-core --test suite packets::   # one file, crates/yonk-core/tests/packets.rs
bash scripts/ci/fast-gate.sh                     # fmt, clippy, and the tests of the files you changed
```

Everything runs on GitHub before a commit lands on main (`.github/workflows/landing.yml`). Packages,
other systems, fuzzing and speed are checked on main at night.
