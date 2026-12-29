# Same-entity leftovers: what is left when both sides edit one function

`same_entity_both_sides` is the biggest code reason `yonk bench --why` gives
for files Yonk still leaves conflicted: a conflict block lies inside a named
entity that both sides changed, and the line merge of that entity conflicts.
This page samples 40 of those files and classifies each, to see how many are
real conflicts and how many a statement-level merge inside the entity would
take cleanly. It changes no merge code; the fixes are follow-up beads.

## Method

`yonk bench --limit 300 --why --json` (yonk 0.0.1 built from main on
2026-12-13) on the pinned commits of `bench/repos.toml`:

| Repo | `same_entity_both_sides` files | Sampled |
|---|---|---|
| expressjs/express | 103 | 15 |
| nestjs/nest | 13 | 13 |
| chartjs/Chart.js | 12 | 12 |

All Chart.js and nest files are in the sample; the 15 express files spread
over 15 merges and over `lib/`, `test/` and `examples/`. For each file the
merge base, both parents and the merge commit's own version (the human
resolution) were extracted, the file was merged again with `yonk merge
--conflict-style diff3`, and every conflict block was read against the human
resolution. A file with several blocks gets the class of its hardest block.

Classes:

- `true_conflict`: both sides changed the same statements in incompatible
  ways, or the person had to rewrite one side's edit to fit the other.
- `disjoint_statements`: the sides touch different statements of one body;
  the line merge conflicts only because the changed lines are adjacent.
- `compatible_same_statement`: both sides edit one statement, in different
  tokens or list items, and the edits combine.
- `formatting_whitespace`: at the conflict, one side's change is whitespace
  or layout only.
- `delete_vs_edit`: one side deletes a member, statement or block the other
  side edits. A real conflict (the person decides); `--why` now reports it as
  `delete_vs_edit` when every conflict block in an entity has one side empty
  (bead yonk-2ve7).
- `other`: not an entity merge question (add/add file, a caught break).

## Results

| Class | Files | Share | Mergeable by a finer merge |
|---|---|---|---|
| `true_conflict` | 18 | 45% | no |
| `delete_vs_edit` | 9 | 22.5% | no |
| `disjoint_statements` | 6 | 15% | yes: statement-level merge |
| `formatting_whitespace` | 3 | 7.5% | yes: whitespace-insensitive merge (not Python) |
| `compatible_same_statement` | 2 | 5% | yes: token-level merge of one statement |
| `other` | 2 | 5% | no |

11 of 40 files (27.5%) are safely mergeable by a finer merge inside the
entity; 27 (67.5%) are real conflicts a person must resolve. Most of the nest
rows come from one merge (5d1b19b) of a vitest and ESM migration branch with
feature work, and most express rows from merging 4.x into the 5.0 branch:
both are rewrites that no merge algorithm should resolve.

Two rows are worth a note. Row 36 is not a leftover: git merges the file
cleanly but drops the `deprecate` import that theirs' new code still calls,
so Yonk's conflict is a caught break, which `--why` reports as
`caught_break` (it used to file it under `same_entity_both_sides`). Row 18 merges cleanly at statement level, but the
added assertion keeps theirs' chai style in a file ours moved to vitest
(vitest accepts it).

## Fixtures

One minimal case per mergeable class, plus two guards that must stay
conflicts, under `tests/fixtures/same-entity/`. Each is marked
`expect_conflict` today; `crates/yonk/tests/same_entity_fixtures.rs` asserts
the current outcome, so the follow-up that fixes a class flips its fixture.

- [disjoint_statements](../../tests/fixtures/same-entity/disjoint_statements/README) (rows 3, 15, 18, 24, 25, 33); row 3 merges since bead yonk-8pj0, which undoes ours' whitespace-only line inside a mixed hunk (`whitespace::undo_touching`) and folds the hunk both sides made identically into base before the statement merge (whole-file fixture `tests/fixtures/whitespace/js_chartjs_148c66f_title`)
- [compatible_same_statement](../../tests/fixtures/same-entity/compatible_same_statement/README) (rows 11, 40)
- [formatting_whitespace](../../tests/fixtures/same-entity/formatting_whitespace/README) (rows 1, 35, 39): merges cleanly since bead yonk-4h9e (`crates/yonk-core/src/merge/whitespace.rs`; JS, TS and Go only); since bead yonk-bm7z a side that only joins or splits lines (row 39: theirs joins an `if` onto one line) yields too, when every changed line break is provably layout for JS and Go semicolon insertion; since bead yonk-nvpg the joining side keeps its one line when the other side only edited inside the joined lines (row 39 now matches the human merge)
- [guard_true_conflict](../../tests/fixtures/same-entity/guard_true_conflict/README): must conflict
- [guard_delete_vs_edit](../../tests/fixtures/same-entity/guard_delete_vs_edit/README): must conflict

## Classified sample

| # | Repo | Commit | Path | Class | Note |
|---|---|---|---|---|---|
| 1 | chartjs/Chart.js | [924a5d0](https://github.com/chartjs/Chart.js/commit/924a5d0abcc6d2889cd499ff2cc2812b438c873d) | `src/core/core.legend.js` | `formatting_whitespace` | Both sides drop one of two blank lines; they differ only in trailing whitespace |
| 2 | chartjs/Chart.js | [76d284c](https://github.com/chartjs/Chart.js/commit/76d284c4aeefe81216b2e00f4e356f69f6d308b0) | `src/core/core.scale.js` | `true_conflict` | Ours renames `this` to `me` on the line theirs rewrites with new arguments |
| 3 | chartjs/Chart.js | [148c66f](https://github.com/chartjs/Chart.js/commit/148c66fe957e1211d65f975b72945a66118a514e) | `src/core/core.title.js` | `disjoint_statements` | Ours adds `var me = this` and edits the call; theirs edits the comment line between them |
| 4 | chartjs/Chart.js | [8e8cc5b](https://github.com/chartjs/Chart.js/commit/8e8cc5b61f86fa9a29e26902c024af7c003b513e) | `test/core.tooltip.tests.js` | `true_conflict` | Both add different assertions (`toBeCloseToPixel` vs `toBeCloseTo`) at the same spot |
| 5 | chartjs/Chart.js | [1402106](https://github.com/chartjs/Chart.js/commit/14021069c39814f0dba119acc1ca03f36700ff22) | `src/controllers/controller.doughnut.js` | `delete_vs_edit` | Ours deletes the `draw` and `setHoverStyle` members, theirs edits `setHoverStyle`; human kept the deletion |
| 6 | chartjs/Chart.js | [1402106](https://github.com/chartjs/Chart.js/commit/14021069c39814f0dba119acc1ca03f36700ff22) | `src/controllers/controller.polarArea.js` | `delete_vs_edit` | Same as row 5 in the polar-area controller |
| 7 | chartjs/Chart.js | [a8df9d9](https://github.com/chartjs/Chart.js/commit/a8df9d9891b243d18204f95f76661b34361d6414) | `src/core/core.helpers.js` | `true_conflict` | Both add a different `/* global */` comment on the same line; human kept ours |
| 8 | chartjs/Chart.js | [6df9b24](https://github.com/chartjs/Chart.js/commit/6df9b24ecda2f739192435ac5d4ab9da8b9c716e) | `test/scale.linear.tests.js` | `true_conflict` | Ours rewrites the test body; theirs adds assertions to the old body |
| 9 | chartjs/Chart.js | [6df9b24](https://github.com/chartjs/Chart.js/commit/6df9b24ecda2f739192435ac5d4ab9da8b9c716e) | `test/scale.logarithmic.tests.js` | `true_conflict` | Same as row 8 |
| 10 | chartjs/Chart.js | [6df9b24](https://github.com/chartjs/Chart.js/commit/6df9b24ecda2f739192435ac5d4ab9da8b9c716e) | `test/scale.time.tests.js` | `true_conflict` | Same as row 8, plus both rewrite `beforeEach` |
| 11 | chartjs/Chart.js | [b4a06f6](https://github.com/chartjs/Chart.js/commit/b4a06f6e3408beffb18633be1eb08b0f24c41146) | `src/core/core.controller.js` | `compatible_same_statement` | Ours drops an argument, theirs fixes the typo `destory` in the same call |
| 12 | chartjs/Chart.js | [af1adf6](https://github.com/chartjs/Chart.js/commit/af1adf6b84f6494f8b448a58df6d49f2bdff9165) | `gulpfile.js` | `true_conflict` | Ours replaces the watch task with `watchTask`, theirs extends the old one |
| 13 | nestjs/nest | [5d1b19b](https://github.com/nestjs/nest/commit/5d1b19bca65c7b25dd5dc27c0a6384b8015ee43d) | `integration/nest-application/sse/e2e/express.spec.ts` | `true_conflict` | Vitest/ESM migration (ours) against new SSE tests (theirs) in the same `describe` |
| 14 | nestjs/nest | [5d1b19b](https://github.com/nestjs/nest/commit/5d1b19bca65c7b25dd5dc27c0a6384b8015ee43d) | `integration/nest-application/sse/e2e/fastify.spec.ts` | `true_conflict` | Same as row 13 for Fastify |
| 15 | nestjs/nest | [5d1b19b](https://github.com/nestjs/nest/commit/5d1b19bca65c7b25dd5dc27c0a6384b8015ee43d) | `packages/common/pipes/validation.pipe.ts` | `disjoint_statements` | Ours inserts `this.errorFormat = ...` right before the statement theirs rewrites |
| 16 | nestjs/nest | [5d1b19b](https://github.com/nestjs/nest/commit/5d1b19bca65c7b25dd5dc27c0a6384b8015ee43d) | `packages/core/injector/module-ref.ts` | `true_conflict` | Both restructure the same `new Promise(async ...)` differently |
| 17 | nestjs/nest | [5d1b19b](https://github.com/nestjs/nest/commit/5d1b19bca65c7b25dd5dc27c0a6384b8015ee43d) | `packages/core/nest-application-context.ts` | `true_conflict` | Both replace the same async promise executor, differently |
| 18 | nestjs/nest | [5d1b19b](https://github.com/nestjs/nest/commit/5d1b19bca65c7b25dd5dc27c0a6384b8015ee43d) | `packages/core/test/helpers/router-method-factory.spec.ts` | `disjoint_statements` | Theirs adds one assertion inside the run of assertions ours restyles (chai to vitest) |
| 19 | nestjs/nest | [5d1b19b](https://github.com/nestjs/nest/commit/5d1b19bca65c7b25dd5dc27c0a6384b8015ee43d) | `packages/core/test/router/legacy-route-converter.spec.ts` | `other` | Both branches added the file (add/add); not an entity merge |
| 20 | nestjs/nest | [5d1b19b](https://github.com/nestjs/nest/commit/5d1b19bca65c7b25dd5dc27c0a6384b8015ee43d) | `packages/core/test/router/router-execution-context.spec.ts` | `true_conflict` | sinon to vitest (ours) against new socket setup on the same statements (theirs) |
| 21 | nestjs/nest | [5d1b19b](https://github.com/nestjs/nest/commit/5d1b19bca65c7b25dd5dc27c0a6384b8015ee43d) | `packages/core/test/router/sse-stream.spec.ts` | `true_conflict` | Both rewrite the same tests |
| 22 | nestjs/nest | [5d1b19b](https://github.com/nestjs/nest/commit/5d1b19bca65c7b25dd5dc27c0a6384b8015ee43d) | `packages/microservices/client/client-kafka.ts` | `true_conflict` | Both replace the same async promise executor, differently |
| 23 | nestjs/nest | [5d1b19b](https://github.com/nestjs/nest/commit/5d1b19bca65c7b25dd5dc27c0a6384b8015ee43d) | `packages/microservices/test/client/client-redis.spec.ts` | `true_conflict` | Theirs adds sinon spies next to declarations ours moved to vitest; human dropped them |
| 24 | nestjs/nest | [5d1b19b](https://github.com/nestjs/nest/commit/5d1b19bca65c7b25dd5dc27c0a6384b8015ee43d) | `packages/microservices/test/server/server-kafka.spec.ts` | `disjoint_statements` | Ours edits the assertion, theirs the `listen` call on the line before |
| 25 | nestjs/nest | [5d1b19b](https://github.com/nestjs/nest/commit/5d1b19bca65c7b25dd5dc27c0a6384b8015ee43d) | `packages/websockets/test/exceptions/ws-exceptions-handler.spec.ts` | `disjoint_statements` | Both delete a `console.log`; ours also rewrites the next statement |
| 26 | expressjs/express | [dde1f7d](https://github.com/expressjs/express/commit/dde1f7d6e8d8058edb8c95c8a75a5a58444369de) | `lib/response.js` | `true_conflict` | Both rewrite `res.clearCookie` body; ours also deletes a doc comment theirs edits |
| 27 | expressjs/express | [c96c690](https://github.com/expressjs/express/commit/c96c690dc087d121137c97318215e03a432395c5) | `test/res.location.js` | `true_conflict` | Both add an overlapping, diverged copy of the same security tests |
| 28 | expressjs/express | [e9f9aae](https://github.com/expressjs/express/commit/e9f9aaeebd13d0ca57e59828a96eb88cb61888bd) | `test/utils.js` | `delete_vs_edit` | Ours deletes `utils.flatten` tests, theirs edits them |
| 29 | expressjs/express | [318fd4b](https://github.com/expressjs/express/commit/318fd4b543ffbebf97bf0b6c49188afae45741f5) | `test/app.router.js` | `delete_vs_edit` | Ours deletes the `*` route tests theirs edits; one assertion rewritten on both sides |
| 30 | expressjs/express | [c7d528c](https://github.com/expressjs/express/commit/c7d528cdc00c2b1b8a40e89b607d73247c602d8c) | `test/app.listen.js` | `delete_vs_edit` | Ours turns `app.del` into `app.get`, theirs deletes the route |
| 31 | expressjs/express | [302a615](https://github.com/expressjs/express/commit/302a6152b4f655bf7f49fe32f5b5676483efb159) | `lib/express.js` | `delete_vs_edit` | Ours deletes the removed-middleware shim, theirs documents it |
| 32 | expressjs/express | [62e12fe](https://github.com/expressjs/express/commit/62e12fe7105b552e70f32a9b288dcaf695f04737) | `test/Router.js` | `true_conflict` | Both rewrite the same `.use` tests |
| 33 | expressjs/express | [c319fe2](https://github.com/expressjs/express/commit/c319fe260ade6c05321948960cb9185fdbbf2487) | `lib/application.js` | `disjoint_statements` | Ours adds `var Router` before the line where theirs fixes `setPrototyeOf` |
| 34 | expressjs/express | [1dbfee6](https://github.com/expressjs/express/commit/1dbfee66235c6a4e2f8e440264f71f31ddbe75d4) | `lib/utils.js` | `delete_vs_edit` | Ours deletes `isAbsolute`, theirs edits it |
| 35 | expressjs/express | [531f024](https://github.com/expressjs/express/commit/531f024e486c13eb6d7e2bc0966ea95b1567197a) | `test/res.send.js` | `formatting_whitespace` | Theirs restyles lines (spaces, semicolons) ours edits; plus adjacent `.end`/`.expect` edits |
| 36 | expressjs/express | [8a5ecd3](https://github.com/expressjs/express/commit/8a5ecd3d893482bb04de44368d3b95825ab3de41) | `lib/request.js` | `other` | Git merges cleanly but drops the `deprecate` import theirs now uses: a caught break, not a leftover |
| 37 | expressjs/express | [b809498](https://github.com/expressjs/express/commit/b809498cf8ceb43f64ea3c23e0a266d354d4f37a) | `lib/router/index.js` | `delete_vs_edit` | Ours deletes `_optionsFor`, theirs rewrites it |
| 38 | expressjs/express | [4aa2801](https://github.com/expressjs/express/commit/4aa2801054c6142b0d642c98b2af4037522fa9ca) | `examples/mvc/controllers/pet/index.js` | `delete_vs_edit` | Ours deletes `exports.engine`, theirs changes it |
| 39 | expressjs/express | [db4448d](https://github.com/expressjs/express/commit/db4448dda88f23dccb6f4f6f19481dda0b39e31a) | `examples/cookies/app.js` | `formatting_whitespace` | Theirs joins an `if` onto one line; ours rewrote the surrounding requires |
| 40 | expressjs/express | [097cd0c](https://github.com/expressjs/express/commit/097cd0c242debb3c7f369fab68fc8461bd4e891c) | `test/req.signedCookies.js` | `compatible_same_statement` | Both change `request` to supertest in one `var` list; ours also adds `cookieParser` |
