# Edit benchmark: entity edits vs search-and-replace

`yonk bench edit [PATH...]` measures editing code by entity name (`yonk edit
replace <path>::<name>`) against the way agents edit today: a
search-and-replace tool where `old_string` must occur exactly once in the
file, byte for byte (Claude Code's `Edit` tool and its equivalents). The
code is in `crates/yonk/src/bench/edit.rs`. It writes nothing to disk.

```bash
cargo run --release -p yonk -- bench edit crates            # text table
cargo run --release -p yonk -- bench edit --json crates     # one JSON document
cargo run --release -p yonk -- bench edit --markdown crates # markdown table
cargo run --release -p yonk -- bench edit --limit 20 .      # at most 20 entities per file
```

## Method

The benchmark walks the given files and directories (default `.`; `.git`,
`target`, `node_modules`, `vendor`, `third_party` and virtualenvs are
skipped) and keeps every file yonk parses (TypeScript/TSX, JavaScript,
Python, Go, Rust, Java). For every entity yonk's outline reports as a
function or method and that spans two lines or more, it simulates one agent
edit: the entity's text with a marker comment (`// yonk-bench: edited`, `#`
in Python) inserted before its last line, at the indentation of the line
before. The edited file must parse; entities whose edit does not are
skipped and counted (none were in the runs below).

For each entity it measures:

1. **Exact search-and-replace.** `old_string` is the entity's text
   verbatim (doc comments, decorators and attributes included, as
   `yonk show` prints it). It fails when that text occurs more than once in
   the file.
2. **Search-and-replace with whitespace drift.** The agent reproduces
   `old_string` from a view or from memory, with one drift at a time:
   - *tabs*: leading tabs written as four spaces;
   - *dedent*: the indent all lines share stripped (a method copied out of
     its class);
   - *trailing*: trailing whitespace stripped;
   - *eol*: LF sent for a file with CRLF line endings (a no-op for LF files).

   A drift that changes nothing for an entity counts as a success. A drifted
   text that is unique but sits somewhere other than the entity counts as a
   failure (a silent wrong-place edit; none occurred).
3. **Minimal unique snippet.** The fewest leading lines of the entity that
   occur exactly once in the file: what a careful agent sends as
   `old_string`.
4. **Entity edit.** `symbol::resolve` by the entity's full name
   (`Class.method`), then `yonk_core::edit::replace`, `apply` and `verify`,
   exactly the path `yonk edit replace` takes. It succeeds when verify
   passes and the result is the intended file, compared after stripping
   trailing whitespace (re-indenting drops it). Ambiguous names, missing
   names, verify refusals and wrong results are counted apart. The
   benchmark also asks what the member's *short* name (`reset` for
   `A.reset`) resolves to, for an agent that sends only that.
5. **Request size.** What the agent sends: search-and-replace is
   `old_string + new_string`; the entity edit is `path::name + new text`.
   Tokens are estimated as bytes / 4.
6. **Latency.** Wall time per edit, in process: search-and-replace is
   find, uniqueness check and splice (no parse); the entity edit is
   resolve (one parse), splice and verify (a second parse).

## Results

Run on 2026-12-12, release build, one core of a 4-core Linux container.
Three corpora:

- **yonk `crates/`**: this repository's Rust code (plus a few TS, Python
  and Go fixture files under `crates/`).
- **fixtures**: the `base.*` file of every directory under `tests/fixtures/`
  (Go, Java, JS, Python, Rust, TS; real-repo merge regressions and
  hand-written cases) plus `crates/yonk-core/src/parse/fixtures`, *minus*
  webpack's `types.d.ts`, reported on its own because its 457 entities
  would dominate the TypeScript numbers.
- **webpack `types.d.ts`**: `tests/fixtures/bench_regress_webpack_94d8741/base.ts`,
  a 370 KB declaration file with tab indentation.

Failure rates (share of all benchmarked entities):

| Corpus | Entities | S&R exact: not unique | Tabs drift | Dedent drift | Trailing-ws drift | EOL drift | Entity edit fails |
|---|---:|---:|---:|---:|---:|---:|---:|
| yonk `crates/` | 5143 | 0.3% | 0.3% | 53.4% | 0.0% | 0.0% | 0.0% (1 ambiguous; 0 wrong results) |
| fixtures | 603 | 0.3% | 41.6% | 19.6% | 0.0% | 1.5% | 0.0% |
| webpack `types.d.ts` | 457 | 19.3% | 100.0% | 99.6% | 0.0% | 0.0% | 0.2% (1 ambiguous) |

Fixtures by language:

| Language | Entities | S&R exact fail | Tabs drift fail | Dedent drift fail | EOL drift fail | Entity edit fail | Request bytes S&R / entity |
|---|---:|---:|---:|---:|---:|---:|---:|
| go | 251 | 0.0% | 100.0% | 0.0% | 0.8% | 0.0% | 717159 / 380364 (0.53x) |
| java | 19 | 0.0% | 0.0% | 100.0% | 0.0% | 0.0% | 3890 / 3372 (0.87x) |
| javascript | 70 | 0.0% | 0.0% | 5.7% | 2.9% | 0.0% | 37624 / 23913 (0.64x) |
| python | 115 | 1.7% | 0.0% | 33.9% | 1.7% | 0.0% | 38765 / 27612 (0.71x) |
| rust | 61 | 0.0% | 0.0% | 63.9% | 1.6% | 0.0% | 12635 / 10589 (0.84x) |
| tsx | 7 | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 1868 / 1416 (0.76x) |
| typescript | 80 | 0.0% | 0.0% | 21.2% | 2.5% | 0.0% | 14764 / 12764 (0.86x) |

Short names, minimal snippets, request size and latency:

| Corpus | Members: short name ambiguous | Short name hits another entity | Min unique snippet (median) | Request bytes S&R / entity | Latency S&R p50 / p95 | Latency entity edit p50 / p95 |
|---|---:|---:|---:|---:|---:|---:|
| yonk `crates/` | 9.2% of 2765 | 1.2% | 1 line, 61 B | 6.98 MB / 3.84 MB (0.55x; ~1.75M / ~0.96M tokens) | 96 us / 797 us | 7.3 ms / 39 ms |
| fixtures | 19.0% of 137 | 1.5% | 1 line, 36 B | 827 KB / 460 KB (0.56x) | 1.2 us / 10 ms | 113 us / 219 ms |
| webpack `types.d.ts` | 40.9% of 455 | 0.0% | 1 line, 33 B | 194 KB / 141 KB (0.73x) | 163 us / 309 us | 95 ms / 159 ms |

### Rerun on 2026-12-13 (main `7ce5b11`)

Same three corpora, same commands, on current main. The corpora grew: this
repo has more Rust, and Yonk now splits TypeScript interface, object type and
enum members into their own entities, so webpack's `types.d.ts` yields 1,479
entities instead of 457.

| Corpus | Entities | S&R exact: not unique | Tabs drift | Dedent drift | EOL drift | Entity edit fails | Request bytes S&R / entity | Latency entity edit p50 / p95 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| yonk `crates/` | 7,993 | 0.3% | 0.3% | 52.4% | 0.0% | 1 ambiguous, 0 wrong | 0.55x | 8.6 ms / 44 ms |
| fixtures | 635 | 0.3% | 40.9% | 20.5% | 1.4% | 0 | 0.56x | 0.2 ms / 232 ms |
| webpack `types.d.ts` | 1,479 | 28.5% | 100.0% | 99.9% | 0.0% | 1 ambiguous, 0 wrong | 0.80x | 103 ms / 160 ms |

The conclusions below hold: the entity edit landed on 10,105 of 10,107
entities and refused the other 2 as ambiguous names, with no wrong result,
while search-and-replace fails wherever the agent's copy drifts. Uniqueness
failures in webpack's declaration file rose to 28.5% because the member
entities now counted include many identical one-line signatures.

### What the numbers say

- **Exact search-and-replace rarely fails on uniqueness in ordinary code**
  (0.3%), but does in repetitive code: 19.3% of the methods in webpack's
  declaration file have byte-identical text in another class (`apply(compiler:
  Compiler): void;` under the same doc comment). The entity edit addresses
  those by class and lands every one.
- **Whitespace drift is where search-and-replace breaks.** Any drift that
  touches the entity's text makes a byte-exact match fail, so the drift
  rates are simply the share of entities each drift applies to: every Go
  function (gofmt indents with tabs), every member of a class, `impl` or
  `mod` under dedent (53% of this repo's functions), every entity of a CRLF
  file under LF. The entity edit takes no `old_string`, so it cannot drift;
  it re-indents what it is sent.
- **The entity edit gives the intended file every time but one** (an
  ambiguous name, reported as an error). A first run found 35 silent wrong
  results (issue 1 below); the fix landed with `yonk edit`, and the rerun
  has none.
- **Request size: the entity edit sends about half the bytes of a
  full-entity search-and-replace** (0.55x), because it does not repeat the
  old text. That comparison favors the entity edit: a careful agent sends
  a small unique snippet instead of the whole entity (median one line,
  33 to 61 bytes), and for a one-line change that is far smaller than the
  whole new entity `yonk edit replace` needs. The entity edit wins on size
  when the agent rewrites most of an entity, not for a one-line tweak.
- **Latency: the entity edit is two full parses**, so it costs
  milliseconds where search-and-replace costs microseconds: 60 us to 1 ms
  on small files, 7 ms median on this repo's Rust files, around 100 to
  140 ms on 350 KB files (webpack's `types.d.ts`, Prometheus's Go). Both
  are small against an agent's turn, but the entity edit is not free.
- **Short names are a trap.** An agent that sends `reset` instead of
  `A.reset` gets an ambiguity error for 9% to 41% of members, which is
  safe. For 1.2% to 1.5% it silently gets a *different* entity: a
  top-level entity whose full name is that short name wins the lookup.

## Limits of the simulation

- The edit is synthetic: one comment line inserted before the entity's last
  line. Real edits change code, rename things, and grow or shrink entities;
  none of that changes uniqueness or drift, but it does change request
  sizes.
- The drift model is byte-exact. Some agent harnesses normalize line
  endings or quotes before matching, and agents that copy from an exact
  file view rarely drift on indentation; the drift rates are what a strict
  matcher does *when* the drift happens, not how often agents drift.
- Each drift is applied to the whole entity; a real agent's `old_string`
  is usually a few lines, which makes drift less likely to bite and
  uniqueness more likely to fail.
- The corpora are small and skewed: this repo is almost all Rust, the
  fixtures are what yonk's merge tests needed (several are the same file
  at different commits; only `base.*` is counted), and the regression
  fixtures include a few very large real-world files that dominate the
  latency tails.
- yonk's outline decides what is a function or method. The Rust pack
  reports the items of a `mod` (constants included, e.g. `tests.TS_LCOV`)
  as methods, so some "methods" here are `const` strings.
- Latency is measured in process with no file I/O, on a shared container;
  treat it as an order of magnitude.

## Issues found in the edit primitives

Found by this benchmark. Issue 1 is fixed; 2 and 3 are filed as beads.

1. **Fixed.** **`edit::reindent` shifted an entity that contains lines less indented
   than its first line**. Seen with Rust `"\` string continuations and
   raw strings at column 0; a flush-left Python triple-quoted string inside
   a method would do the same. The common
   indent of such text is empty, so `replace` adds the target indent to
   every line: replacing a method with its own text moves it right by one
   indent level and changes the string's contents. The file still parses,
   so `verify` passes: a silent wrong edit (35 of 5104 entities in
   `crates/` on the first run). `reindent` now swaps only the first
   non-blank line's indent and leaves less-indented lines byte for byte;
   the rerun on `crates/` (5143 entities) has 0 wrong results.
2. **Same-named entities of different kinds are ambiguous with no way
   out.** `merge/unbound.rs` has both `fn definitions` and
   `mod definitions`; `resolve("definitions")` is ambiguous and there is no
   kind qualifier to pick one. Duplicate same-kind names resolve through
   positional keys (`init#2` for Go's second `init`), which shift when an
   earlier duplicate is deleted.
3. **A short name silently resolves to another entity** when a top-level
   entity's full name equals it (`show::lookup` tries full names first):
   1.2% to 1.5% of members. For `yonk edit`, a write path, an exact
   full-name match that differs from what other members' short names would
   give could warrant at least a note.
