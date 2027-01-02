# Language packs

A language pack teaches Yonk one language: how to recognise its files, which
tree-sitter grammar parses them, and which syntax nodes are entities
(functions, classes, methods, types, constants, imports). The merge engine,
the semantic checks and the stats never name a language; they ask the pack.
Adding a language therefore touches no core merge code.

Built-in packs: TypeScript, TSX, JavaScript (`parse/ecma.rs`), Python
(`parse/python.rs`), Go (`parse/go.rs`), Java (`parse/java.rs`), Rust
(`parse/rust.rs`). A test-only toy pack (`parse/toy.rs`) shows the smallest
complete pack.

## What a pack is

One file, `crates/yonk-core/src/parse/<lang>.rs`, implementing the
`LanguagePack` trait from `crates/yonk-core/src/parse/mod.rs`:

| Method | Required | What it does |
| --- | --- | --- |
| `name()` | yes | Stable lower-case id (`"rust"`), unique. It is `Language::name()` and the key in the stats file, so never rename it. |
| `extensions()` | yes | Lower-case extensions without the dot (`&["rs"]`). No two packs may share one. |
| `filenames()` | no (none) | Exact file names without a directory (`&["BUILD", "Dockerfile"]`) for files with no telling extension. Case-sensitive, checked before extensions, so `BUILD.bazel` can be listed even if another pack owns `.bazel`. An entry may hold one `*` for one or more characters (`Dockerfile.*`, `*.Dockerfile`); exact names win over globs. No two packs may share one. |
| `grammar()` | yes | The tree-sitter grammar (`tree_sitter_rust::LANGUAGE.into()`). |
| `collect(root, src, items)` | yes | The entity queries: push one `Item { kind, name, start, end }` per named top-level entity. |
| `fallback()` | no | Another `Language` to retry with on a syntax error (TypeScript retries as TSX). One retry only. |
| `nests_members()` | no (`true`) | `true` if methods live inside a class entity (`Class.method`), `false` if they stand at top level (Go's `Recv.method`). |
| `may_repeat(name)` | no (`false`) | Names a scope may define several times (Go's `init`, `_`); the duplicate-definition check skips them. |
| `call_key(stmt, src)` | no (none) | The key of a top-level call with one of its own, callee and first string (`app.get('/users')`). A deleted call without one is matched to its edited copy by what it calls. |
| `match_options()` | no (default) | Entity-matching tuning, today the rename threshold (`0.0 < t <= 1.0`, default `0.8`): how similar a body under a new name must be to count as a rename. Raise it for terse languages whose short bodies look alike; out-of-range values fall back to the default. |
| `container_changed(versions)` | no (`false`) | Safety net for flat containers the engine can't see (Go's `const ( ... )` groups): `true` if an entity sits in a different container in two of base, ours, theirs and the merged result. A clean entity merge then falls back to lines. |
| `is_identifier(kind)` | no | Node kinds counted as identifiers by the semantic checks. The default covers the common tree-sitter names. |

The file ends with the pack list the registry reads:

```rust
pub(super) const PACKS: &[&dyn LanguagePack] = &[&Rust];
```

## Adding a language, step by step

1. **Dependency.** Add the grammar crate to `crates/yonk-core/Cargo.toml`
   (one line, additive) and let `cargo` update `Cargo.lock`. The grammar
   must load with the workspace's `tree-sitter` version (the registry test
   checks this).
2. **Pack file.** Create `crates/yonk-core/src/parse/<lang>.rs` with a unit
   struct, its `impl LanguagePack`, and `PACKS`. Start from `toy.rs`.
3. **Register it.** Add one line, `<lang>,`, to the `language_packs!` list
   in `crates/yonk-core/src/parse/mod.rs`, in alphabetical order. That is
   the only shared-file edit.
4. **Fixtures.** Add `crates/yonk-core/src/parse/fixtures/sample.<ext>`
   (every entity kind the pack knows, doc comments, a top-level statement)
   and, if the language has classes or impl blocks, `members.<ext>`.
5. **Tests**, in a `#[cfg(test)] mod tests` at the bottom of the pack file,
   using the helpers in `parse/conformance.rs` (see the checklist).
6. **Gate.** `bash scripts/verify.sh`.

Nothing else changes: `Language::from_path` finds the pack by file name or extension,
`merge_files` and `check` take it from there, and the stats report it under
its `name()`.

## Writing `collect`

`collect` gets the root of an error-free tree (a tree with any `ERROR` or
`MISSING` node is rejected before it is called, and the merge falls back to
lines). Walk the root's named children and push an `Item` for each entity.

- **Names are identities.** Two versions' entities match by `(kind, name)`.
  Use the declared name; qualify members as `Owner.member`. Duplicates are
  numbered `#2`, `#3` for you.
- **Kinds.** `Function`, `Class` (the header up to the first member),
  `Method` (members, and anything the engine should treat as a class
  member), `Type`, `Constant`, `Import` (adjacent imports fold into one
  entity). Anything you don't push becomes an `Interstitial`.
- **Spans.** Items must not overlap. Tiling snaps them to whole lines and
  fills the gaps, so the entities always reproduce the file byte for byte.
- **Leading comments and annotations.** Use `leading_start(&children, i,
  src)` so doc comments and decorators directly above an entity belong to
  it. If your grammar names them differently (Rust: `line_comment`,
  `block_comment`, `attribute_item`), use `leading_start_with` and pass a
  predicate.
- **Classes.** `push_class` splits a class into a header entity, one
  `Method` per member and interstitials for the rest. Return `None` from its
  `member_name` callback for nodes that are not members.
- **Helpers** in `parse/mod.rs`: `named_children`, `text`, `field_text`.
- **No panics on user input.** Return early on missing fields
  (`let Some(name) = ... else { continue };`), never `unwrap`.

## Checklist

A pack PR is ready when:

- [ ] The file is `parse/<lang>.rs`; the only shared-file edits are the
      registry line, the grammar dependency and `Cargo.lock`.
- [ ] `name()` is lower-case and new; extensions are lower-case, dotless and
      unclaimed; file names (if any) are bare and unclaimed
      (`language_pack_registry_is_consistent` passes).
- [ ] `conformance::assert_tiles` passes on the fixtures and on edge cases:
      empty file, no trailing newline, CRLF line endings, comments only.
- [ ] `conformance::named` lists the expected `(kind, name)` pairs for the
      fixture.
- [ ] `conformance::assert_rejects` holds for a few syntax errors.
- [ ] Two sides adding different entities at the same place merge cleanly
      with `conformance::assert_entity_merge` (check `merge_lines` conflicts
      on the same input, so the test proves something).
- [ ] Both sides editing one entity still conflicts
      (`conformance::assert_conflicts`): no false clean merge.
- [ ] Doc comments and annotations stay attached to their entity.
- [ ] `nests_members` and `may_repeat` match the language's rules.
- [ ] No `unwrap` or indexing that user input could break; no `unsafe`.

## Fixture layout

```
crates/yonk-core/src/parse/
  <lang>.rs            the pack and its tests
  fixtures/
    sample.<ext>       one of every entity kind
    members.<ext>      class members, fields, nested types (if any)
```

Load fixtures with `include_str!("fixtures/sample.<ext>")` from the pack's
test module.

## How the registry works

`parse/mod.rs` holds:

```rust
language_packs! {
    ecma,
    go,
    java,
    python,
    rust,
    #[cfg(test)]
    toy,
}
```

The macro declares each module and collects its `PACKS` into one constant
list. Each pack gets a slot in the per-thread parser cache, so a parser is
built once per grammar per thread. `Language` is a small copyable handle
holding the pack's name; `Language::TypeScript` and friends are constants for
the built-ins, and any pack is reachable through `Language::from_path`,
`Language::from_name` and `Language::all`. `yonk setup` writes a
`*.<ext> merge=yonk` line for every extension and a `<name> merge=yonk` line
(e.g. `BUILD merge=yonk` or `Dockerfile.* merge=yonk`, matched at any depth)
for every file name of every registered pack (test-only packs excluded), so a
new pack is routed to the merge driver without touching the CLI.
