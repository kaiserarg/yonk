# Benchmark wins: regression fixtures

Conflicts that plain git reports and Yonk merges cleanly, taken from the
merge commits the Dec 12 2026 benchmark (`bench/latest.json`, run
`20261212T125118Z` on Yonk `7adab79`) lists under
`merges_with_removed_conflicts` for expressjs/express, nestjs/nest and
prometheus/prometheus. They are the wins the launch cites, so a refactor must
not lose them silently.

`crates/yonk/tests/bench_wins.rs` runs every case through the merge driver
(`yonk merge base ours theirs <path>`) and checks that it merges clean with
exactly the bytes of `expected.<ext>`, and that `git merge-file` still
conflicts on the same three files (so each case stays a real win).
The fixture corpus test (`crates/yonk-core/tests/fixtures.rs`) also picks
the cases up as a group directory and runs the semantic checks on them.

## Layout

One directory per conflicted file, named `<repo>-<commit>-<file>`:

- `base.<ext>`, `ours.<ext>`, `theirs.<ext>`: the file at the merge base, the
  first parent and the second parent of the merge commit;
- `expected.<ext>`: Yonk's clean merge;
- `path`: the file's path in the upstream repo, passed to the driver as git's
  `%P`.

## How the cases were picked and cut down

- Every conflicted file of the listed merge commits was replayed on Yonk
  `3833c10` (the base of this change); the cases here are the code files where
  `git merge-file` conflicts and Yonk merges clean.
- Each was judged exact or benign against the human resolution (the commit's
  own tree): identical, or different only in import or require order, a kept
  unused `require`, or a method's position in its class.
- Left out: the three false clean merges of the run (express `c319fe260ade`
  `lib/application.js`, prometheus `f6beddd492fd`
  `cmd/prometheus/features_test.go`, nest `5d1b19bca65c`
  `server-redis.spec.ts`; they have their own beads), express `62e12fe7105b`
  `lib/express.js` (Yonk keeps a block one side deleted and the other edited;
  under review as a possible false clean merge), and the `History.md`
  changelog merges (not code).
- The files are cut down to the lines that matter. Each cut removed a block of
  lines and was kept only if git still conflicted, no new conflict hunk
  appeared, Yonk still merged clean, and Yonk's output was the original output
  minus exactly that block. The license header stays where the file had one.
  These are modified excerpts, not the upstream files.

## Cases

| Directory | Repo | Commit | File | Verdict |
|---|---|---|---|---|
| `express-121fe9982b62-lib_express` | expressjs/express | `121fe9982b62` | `lib/express.js` | exact |
| `express-402ec83157db-test_utils` | expressjs/express | `402ec83157db` | `test/utils.js` | exact |
| `express-4aa2801054c6-examples_error-pages_index` | expressjs/express | `4aa2801054c6` | `examples/error-pages/index.js` | benign (one blank line) |
| `express-501e24e0a941-lib_application` | expressjs/express | `501e24e0a941` | `lib/application.js` | benign (require order; the human also rewrote two lines) |
| `express-531f024e486c-test_app.use` | expressjs/express | `531f024e486c` | `test/app.use.js` | benign (keeps an unused `require`) |
| `express-62e12fe7105b-lib_utils` | expressjs/express | `62e12fe7105b` | `lib/utils.js` | benign (require order) |
| `express-9bf1247716c1-lib_response` | expressjs/express | `9bf1247716c1` | `lib/response.js` | benign (require order) |
| `express-c319fe260ade-lib_utils` | expressjs/express | `c319fe260ade` | `lib/utils.js` | benign (keeps an unused `require`) |
| `express-c96c690dc087-test_app.router` | expressjs/express | `c96c690dc087` | `test/app.router.js` | benign (one blank line) |
| `express-db4a061ed624-test_app` | expressjs/express | `db4a061ed624` | `test/app.js` | exact |
| `nest-5d1b19bca65c-packages_core_nest-application` | nestjs/nest | `5d1b19bca65c` | `packages/core/nest-application.ts` | benign (method order) |
| `nest-5d1b19bca65c-packages_core_router_router-execution-context` | nestjs/nest | `5d1b19bca65c` | `packages/core/router/router-execution-context.ts` | benign (import form) |
| `nest-5d1b19bca65c-packages_core_router_router-response-controller` | nestjs/nest | `5d1b19bca65c` | `packages/core/router/router-response-controller.ts` | benign (import form) |
| `nest-e3337210c3a6-packages_platform-socket.io_adapters_io-adapter` | nestjs/nest | `e3337210c3a6` | `packages/platform-socket.io/adapters/io-adapter.ts` | better than the human (who duplicated an import) |
| `prometheus-29946d1eb06e-cmd_prometheus_main_test` | prometheus/prometheus | `29946d1eb06e` | `cmd/prometheus/main_test.go` | exact |
| `prometheus-85782d1300bc-cmd_prometheus_features_test` | prometheus/prometheus | `85782d1300bc` | `cmd/prometheus/features_test.go` | exact |
| `prometheus-f6beddd492fd-promql_parser_ast` | prometheus/prometheus | `f6beddd492fd` | `promql/parser/ast.go` | correct three-way result; the human dropped the field for reasons outside this file (see below) |

### `prometheus-f6beddd492fd-promql_parser_ast`: why the clean merge is right

Added by bead yonk-6b33, filed as a possible false clean merge. Ours
(`release-3.16`) adds an unexported field `unquotedUTF8Names bool` to
`AggregateExpr`, `BinaryExpr` and `VectorSelector`. Theirs (`main`) added the
same field (PR #19683) and later removed it again (`813f9e101`, "enable
unquoted UTF-8 names by default"). Its only net change to this file is the
blank line that removal left before `AggregateExpr.PosRange`. So in a three-way
merge theirs never touches the field. Git conflicts on `AggregateExpr` only
because that blank line and ours' insertion land at the same spot. Git keeps
the field cleanly in the other two structs.

Yonk merges `AggregateExpr` member by member. Both sides put the same blank
line before `PosRange` (the `o == t` arm of the unit loop in
`crates/yonk-core/src/merge.rs`), and only ours adds `unquotedUTF8Names`, so
the result is ours, byte for byte. The human resolution drops the field in
all three structs because `main` replaced the feature-flag implementation in
other files (`lex.go`, `parse.go`, `printer.go`). Nothing in base, ours or
theirs of this file shows that. A conflict here would come only from where
the leftover blank line happens to sit, not from anything theirs did to the
field. The kept field is unexported and unused, which Go compiles, so the
clean result builds as well as git's clean hunks do. The file is cut after
`VectorSelector` (base line 235). Everything after that is identical in all
three versions.

## Licenses

- expressjs/express: MIT License, Copyright (c) 2009-2014 TJ Holowaychuk,
  (c) 2013-2014 Roman Shtylman, (c) 2014-2015 Douglas Christopher Wilson.
- nestjs/nest: MIT License, Copyright (c) 2017-present Kamil Mysliwiec.
- prometheus/prometheus: Apache License 2.0, Copyright The Prometheus Authors.
  The excerpts are modified (cut down) from the upstream files.
