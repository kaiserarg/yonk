# Seeded bugs in TypeScript monorepos: failing tests missed by `yonk verify`

Bead yonk-z9wn5.11, December 2026. 40 small bugs per repo, the same bugs for
`yonk verify` and Vitest's own `--changed`. *Missed* is a test that fails
because of the bug and that the tool would not have run.

**Missed failing tests**

- apollo-server: Yonk missed 550 of 2,405, in 9 of the 40 bugs.
  `vitest --changed` missed 0.
- core (Vue): both missed 0 of 2,623.
- trpc: no result. The run does not fit our time limit (see "trpc" below).

All 550 had one cause: Yonk could not parse `class ApolloServer<in out TContext>`.
It is fixed since, and the table below is still the run before the fix (see
"Fixed since").

**Test files skipped**

- core: Yonk 43.7%, `vitest --changed` 56.5%.
- apollo-server: Yonk 69.0%, `vitest --changed` 40.6%. Part of Yonk's 69.0% is
  tests it should have run.

<!-- table:begin -->
| Repo (commit) | Yonk: missed | test files skipped | caught | `vitest --changed`: missed | test files skipped | caught | Failing tests | Bugs (in imported packages) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| core (`cb2be66e95`) | 0 | 43.7% | 2,623 | 0 | 56.5% | 2,623 | 2,623 | 40 (27) |
| trpc | none: over our time limit. It meets the selection rule (194 s per clean run with 4 workers), but 3 clean runs, 20 stability runs and at least 40 bug runs over 2 clones are at least 33 suite lengths, about 1 h 47 min. A build step here stops at 60 min, and results are saved only per repo | | | | | | | |
| apollo-server (`a1803e74b8`) | 550 | 69.0% | 1,855 | 0 | 40.6% | 2,405 | 2,405 | 40 (38) |
<!-- table:end -->

Rebuild the table with
`python3 -I bench/verify/mutants.py --render bench/verify/mutants-ts.json`.
There is no total: the repos differ too much for one number to mean anything.

## Method

- **Repos.** The rule is in `mutants-ts.toml`, committed before the first run:
  permissive licence, workspaces, Vitest or Jest, at least 5 packages that
  import each other by name, a full run under 10 minutes, and at least one repo
  with a path alias. All three use Vitest and a path alias.
- **Bugs.** The same kinds of edit as in `mutants.md`: a flipped comparison,
  `+` for `-` or the reverse, a negated condition, or a changed returned
  constant. The seed (0) fixes the order, and sites are tried until 40 make a
  test fail. At least half must be in a package that another package imports:
  27 of 40 in core, 38 of 40 in apollo-server.
- **A failing test** is a file path plus the test's full name. A file that
  fails without a failing test in it counts as one.
- **The selections were compared, not run.** The full suite runs once per bug
  to learn which tests fail, and those are compared with what each tool lists.
  Both tools pick whole test files, so the share skipped is of test files,
  averaged over the repo's bugs.
- **Unstable tests.** Before any bug, the clean suite ran 23 times: 3 alone and
  20 at the load bugs are tried at. No test failed in either repo, so none was
  left out.
- **Yonk** was built at commit `b83820eb21`, which the JSON records.

| Repo | Tried | Used | No test failed | Hung (killed) |
|---|---:|---:|---:|---:|
| core | 50 | 40 | 9 | 1 |
| apollo-server | 54 | 40 | 14 | 0 |

### trpc

trpc meets the selection rule; the limit is ours. A clean run took 194 s with 4
workers. The benchmark needs 3 clean runs, 20 stability runs over 2 clones and
at least 40 bug runs over 2 clones: at least 3 + 10 + 20 = 33 suite lengths, or
about 1 h 47 min before reruns and setup. A build step here stops at 60
minutes, and results are saved only when a repo is complete. So nothing is
known about misses in trpc.

## Every miss and its cause

`vitest --changed`: none. Yonk: 550 failing tests in nine apollo-server bugs.
Files are under `packages/server/src/`.

| Bug | Place | Kind | Missed |
|---|---|---|---:|
| `apollo-server-02` | `requestPipeline.ts:581` | condition | 2 of 4 |
| `apollo-server-03` | `requestPipeline.ts:161` | compare | 2 of 15 |
| `apollo-server-06` | `requestPipeline.ts:597` | condition | 112 of 290 |
| `apollo-server-13` | `requestPipeline.ts:244` | condition | 152 of 356 |
| `apollo-server-15` | `requestPipeline.ts:615` | condition | 93 of 252 |
| `apollo-server-21` | `determineApolloConfig.ts:28` | arithmetic | 2 of 2 |
| `apollo-server-22` | `requestPipeline.ts:124` | condition | 170 of 411 |
| `apollo-server-24` | `requestPipeline.ts:127` | condition | 16 of 37 |
| `apollo-server-32` | `plugin/inlineTrace/index.ts:149` | compare | 1 of 6 |

`ApolloServer.ts` imports all three files, the last one through a dynamic
`import()`. Its line 199 is:

```ts
export class ApolloServer<in out TContext extends BaseContext = BaseContext> {
```

`in` and `out` are variance annotations, valid since TypeScript 4.7. The grammar
Yonk uses (tree-sitter-typescript 0.23.2) allows only `const` before a type
parameter, so the whole file fails to parse: `yonk outline` reports
"syntax error at line 199". Yonk then loses the link from the changed code
through `ApolloServer.ts` to the tests. It still finds tests that reach the
code another way, so it reports a normal selection and does not fall back to
the full suite. Nothing in the output warns of the gap.

Checked at the time with Yonk built from the benchmark's branch (its base is `3eaf03b1`), on the pinned
apollo-server commit:

- All nine bugs miss the same number of tests as recorded.
- With only `in out ` deleted from line 199, all nine miss 0. For
  `apollo-server-22`, Yonk then picks 28 test files instead of 10.

### Fixture

```ts
// package.json: {"name": "fx", "devDependencies": {"vitest": "*"}}

// src/dep.ts
export function f() { return 1 }

// src/server.ts
import { f } from './dep'
export class S<in out T> { run() { return f() } }

// src/index.ts
export { S } from './server'

// src/s.test.ts
import { expect, test } from 'vitest'
import { S } from './index'
test('s', () => { expect(new S().run()).toBe(1) })

// src/dep.test.ts
import { expect, test } from 'vitest'
import { f } from './dep'
test('f', () => { expect(f()).toBe(1) })
```

Commit it, make `f` return 2, and run `yonk verify --base HEAD --json`. Before
the fix:

| `server.ts` | `mode` | `tests` |
|---|---|---|
| `class S<in out T>` | `selected` | `src/dep.test.ts` |
| `class S<T>` | `selected` | `src/dep.test.ts`, `src/s.test.ts` |

Both tests fail, so the first selection misses one. `dep.test.ts` is needed to
show it: without it nothing is selected, and Yonk runs the full suite with the
reason "changed code reaches no test".

## Fixed since

December 2026, after the run above:

- `in`, `out` and `in out` on type parameters parse. `yonk verify` blanks the
  words before reading such a file; `yonk merge` reads it as before.
- A file `yonk verify` cannot parse, in any language, may use anything it names:
  what it imports and, in Python, Rust and Java, each symbol and file whose
  name its text holds (in Go, the symbols of its own and imported packages). A file it cannot read at all depends on every file
  of its language. These guesses only add tests: a change that reaches tests
  through them alone runs the whole suite.

The 40 apollo-server bugs were selected again on the same commit. Only the
selections were run: the failing tests are those recorded above.

| Yonk | Missed failing tests | Bugs with a miss | Test files selected, mean |
|---|---:|---:|---:|
| before | 550 of 2,405 | 9 | 15.2 |
| after | 0 of 2,405 | 0 | 31.1 |

The fixture below now selects both tests.

## Limits

- These are 40 bugs in each of two repos. No misses in core does not mean none
  elsewhere.
- An unparsed file's links are now guessed from its text. A computed import in
  it is still not followed, as in any file.

## Follow-ups

Still needs filing as a bead.

- **P2: save seeded-bug results within a repo, then run trpc.** `mutants.py`
  saves only finished repos. Save the clean runs and each bug as they finish,
  so that a long repo can run in parts.
