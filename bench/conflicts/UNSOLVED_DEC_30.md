# The 48 conflicts nobody had looked at in the run of 2026-12-30

The run `bench/runs/20261230T043347Z-agent-conflicts-19-repos` leaves 256 of 493 conflicted files with Yonk. 208 of them have a row in an earlier `UNSOLVED*.md` page. This page sorts the other 48: 39 whose file name no page mentions, and 9 whose name matched by chance (another file of that name, or the same file in another merge). It uses the kinds and letters of [UNSOLVED.md](UNSOLVED.md); R9 is new.

**29 of the 48 have one right answer, and 19 must stay conflicts.**

- **The largest kind is H1, 12 files:** a branch already held the other side's exact file and moved on. All 7 next.js files among them landed as theirs.
- **A rival merges 33 of the 48.** [Several of those results are wrong](#rivals).
- **No new wrong clean merge by Yonk was met.** `agentService.ts` (613fe2ad5a) merges clean when `yonk merge` gets the file alone. With `agentSessionRegistry.ts` also in the merge it stays a conflict, as [BENCHMARK.md](../../docs/BENCHMARK.md) says.
- **Two files merge clean alone and conflict in the merge** because of the cross-file rule: that one, and `statemachine_test.go`, whose clean result is theirs and right.

## Totals

| Kind | What it is | Files | Verdict | Draft |
|---|---|--:|---|---|
| H1 | One branch already holds the other side's exact file and moved on | 12 | one answer | [draft](#bead-h1) |
| A1 | Each side adds a different named thing at the same place | 5 | one answer | [draft](#bead-a1) |
| I2 | Import statements edited on both sides | 3 | one answer | [draft](#bead-i2) |
| E1 | Edits that touch but change different lines | 2 | one answer | [draft](#bead-e1) |
| G1 | Generated file: only its generator knows the answer | 2 | one answer | [draft](#bead-g1) |
| M1 | One side moves or replaces code, the other edits it | 2 | one answer | [draft](#bead-m1) |
| S1 | One side holds every change of the other and did more | 2 | one answer | [draft](#bead-s1) |
| O1 | One answer, single case | 1 | one answer | - |
| R6 | One side deleted or moved code that the other side changed or uses | 7 | leave it | - |
| R5 | Both sides rewrote the same code | 5 | leave it | - |
| R7 | Both sides added the same thing in two ways | 4 | leave it | - |
| R1 | Two different version numbers for one thing | 1 | leave it | - |
| R4 | Both sides reworded the same text | 1 | leave it | - |
| R9 | One side changes how every caller is written, the other adds callers | 1 | leave it | - |
| all | | 48 | | |

## How each file was judged

- The list is `replay.json`'s files with `yonk` in `left` whose merge and path share no row with any `UNSOLVED*.md` page.
- `replay.py --show` shows only the files of `cases.json`, so base, ours and theirs were fetched by commit from the public repositories, with the merges of the runs' `corpus.toml` files. "Ours" and "theirs" are the first and second parent. In long files the conflicting regions were read, not the whole file.
- "What stops Yonk" is from `yonk merge --json` on the three versions, built from main on 2026-12-30.
- H1 was checked in the last 120 commits of each branch that change the file. `yonk resolve`, which has the history rule, was run on these merges on 2027-01-01: [results](#h1-resolve).
- Rival results: the hand checks in `bench/runs/*/checks.json`, whose bytes are the ones `replay.json` records, except three Mergiraf results (`devin-conflict-resolver.yml`, `SelectedCalendarRepository.test.ts`, `handleMarkNoShow.ts`), read here from Mergiraf 0.20.0 run again.
- "One answer" is a reading, not a test run: no merged result was compiled.

## Rule drafts, best first

Each holds only what its files need. Acceptance for each: replay the listed files in both side orders, read each clean result by hand, and test every "must stay a conflict" case.

<a id="bead-h1"></a>
### H1: run `yonk resolve`'s history rule on these files and fix what stops it

- **Files:** the 12 under [H1](#files-h1).
- **Rule:** No new rule: [UNSOLVED.md](UNSOLVED.md#bead-h1) has it. Run `yonk resolve` in each of the merges, and extend it only for what it still leaves.
- **Must stay a conflict:** Everything in the merge driver, which sees no history. A merge where one conflicted file does not have the other side's version in the later branch's history.
- **Changes:** `crates/yonk/src/absorbed.rs`, `crates/yonk/src/resolve.rs`

<a id="bead-a1"></a>
### A1: keep removals and additions of different entries that sit together

- **Files:** the 5 under [A1](#files-a1). The two price files are the clearest and come first.
- **Solved on 2027-01-01:** the two price files. Removals beside additions already merged by key; what stopped them was one entry that both sides added with the same value and other blanks (`"key":     {` and `"key": {`). Such an entry is now taken as ours has it. Both files merge clean in both side orders, and each result, read as JSON, is the 3-way merge of the three versions. The merge commit itself can no longer be fetched, so the result was not compared with the landed file.
- **Rule:** (1) In a JSON object, merge entry by entry and field by field also where one side removes entries beside the other's new ones: a removed entry the other side left alone stays removed. (2) In code, keep both when each side adds its own import, declaration, `elif` branch on a different value, or method at one place.
- **Must stay a conflict:** A removed entry the other side changed. One key added twice with different values. Two branches whose conditions can both be true. List items where position matters, which includes bare strings unless the list is read as a set.
- **Changes:** `crates/yonk-core/src/structured/json.rs`, `crates/yonk-core/src/merge/list_append.rs`, `crates/yonk-core/src/merge/both_added_statements.rs`

<a id="bead-i2"></a>
### I2: merge import statements as sets of names

- **Files:** the 3 under [I2](#files-i2).
- **Rule:** When the conflicting region holds only imports, take each side's added and removed names and write each name once, one statement per module.
- **Must stay a conflict:** One name bound from two modules. A name one side removes and the other starts to use. A module imported for its side effects whose order a side changed. A region that holds anything but imports.
- **Changes:** `crates/yonk-core/src/merge/import_edits.rs`
- **Built on 2027-01-01** (`as_sets`). All three files merge clean in both side orders. Compared with what the two pull requests left on main: `SelectedCalendarRepository.test.ts` has the same lines and only the order of its imports differs; `test_redact_messages.py` imports the same names and has the same definitions, and the landed file is sorted and reformatted; `BookingRepository.ts` differs in one name, `Prisma`, which theirs imports as a value and the landed file as a type.

<a id="bead-e1"></a>
### E1: merge a line added beside a line the other side removes or replaces

- **Files:** the 2 under [E1](#files-e1).
- **Rule:** When one side only adds a whole statement and the other removes or replaces the statement next to it, keep the addition and the removal. `UsagePageView.test.tsx` also needs the parser to read `importOriginal<typeof import("x")>()`.
- **Must stay a conflict:** An added statement that uses a name the other side removes. An addition inside the removed statement. Code whose order matters to both, such as two writes to one value.
- **Changes:** `crates/yonk-core/src/merge/beside_statement.rs`, `crates/yonk-core/src/parse/`

<a id="bead-m1"></a>
### M1: apply an edit to code the other side moved or replaced

- **Files:** the 2 under [M1](#files-m1).
- **Rule:** When a body moved to another function of the same file, apply the other side's rename there (`event.py`). Leave `handleMarkNoShow.ts`, where the statement became a call of another kind, unless the call takes the edited value under the same name.
- **Must stay a conflict:** A moved copy that changed too. Two places the edit could go. An old name still used anywhere in the merged file.
- **Changes:** `crates/yonk-core/src/merge/moved.rs`, `crates/yonk-core/src/merge/moved_in_body.rs`

<a id="bead-s1"></a>
### S1: take the longer of two additions, only where nothing was there before

- **Files:** the 2 under [S1](#files-s1).
- **Rule:** When the base has nothing at the place and one side's added items are all in the other's, in the same order, keep the longer one for named items (an object key, a struct field). Today both files are a few lines of conflict.
- **Must stay a conflict:** Statements inside a function body, as `same_edit.rs` says (`longer_insert_in_body`). A file both added where the shorter side may have removed the extra item, which only history can tell. Two different values for one name.
- **Changes:** `crates/yonk-core/src/merge/same_edit.rs`

<a id="bead-g1"></a>
### G1: say "regenerate this file" for compiler baselines

- **Files:** the 2 under [G1](#files-g1). `package-lock.json` already gets that message.
- **Rule:** For a file under `testdata/baselines/`, keep the conflict and name the generator.
- **Must stay a conflict:** Both.
- **Changes:** `crates/yonk/src/generated.rs`

<a id="rivals"></a>
## The results of the rivals

Files that no rival merges are not listed. A rule here must not produce any result called wrong.

| Merge | File | Result, read against both edits |
|---|---|---|
| 607fc4d1bf | `ui/litellm-dashboard/src/app/(dashboard)/usage/_components/components/EntityUsage/EntityUsage.test.tsx` | Mergiraf wrong: ours' five tests render `EntityUsage` without the required prop |
| ad95a9a7cd | `litellm/types/llms/vertex_ai.py` | weave wrong: the class then has the field twice with two types, which mypy and pyright reject |
| eb9daf2a7c | `airbyte-integrations/connectors/source-granola/unit_tests/mock_server/test_notes.py` | Mergiraf wrong: `NameError` when the tests run |
| 195b320836 | `.github/workflows/devin-conflict-resolver.yml` | Mergiraf right: both declarations, and every other line of each side |
| 31e5ad97e6 | `packages/features/bookings/repositories/BookingRepository.ts` | Mergiraf wrong: three names imported twice |
| 35f94ea9d1 | `packages/features/selectedCalendar/repositories/SelectedCalendarRepository.test.ts` | Mergiraf right: each import once, ours' rename in the old tests, theirs' new tests whole |
| 3ac4342a75 | `packages/emails/billing-email-service.ts` | Mergiraf wrong: two functions declared twice |
| e08aa861ba | `packages/emails/billing-email-service.ts` | Mergiraf wrong: two functions declared twice |
| eccbfa00ff | `packages/features/handleMarkNoShow.ts` | Mergiraf right: theirs' condition and value on ours' call |
| fc576a26b2 | `package-lock.json` | Mergiraf right: every key is the side that changed it |
| 461c234fc8 | `tests/sentry/dynamic_sampling/per_org/test_calculations.py` | Mergiraf wrong: keeps the test, four names undefined |
| 7bfe1ab74a | `src/sentry/tasks/context_engine_index.py` | Mergiraf unsure: equal to theirs; the saved versions don't show whether an edit of ours is lost |
| d08c96a88d | `static/app/views/settings/project/projectAttributeDetails.tsx` | Mergiraf wrong: writes both props on three tags, though ours replaced theirs' (the run's check says unsure) |
| e3179e84e8 | `src/sentry/integrations/slack/requests/event.py` | weave right: the rename is applied where ours moved the call |
| e6a0ea2b08 | `static/app/components/events/groupingInfo/groupingVariant.tsx` | Mergiraf unsure: keeps both edits; whether theirs' tooltip is lost depends on other files |
| e8a4ee5da1 | `static/app/views/explore/metrics/metricPanel/index.tsx` | Mergiraf wrong: uses a constant without its import |
| 10ddd37a4f | `libs/langgraph/pyproject.toml` | Mergiraf unsure: writes both as two entries; neither side wrote that |
| 544f4d48a7 | `testdata/baselines/reference/compiler/declarationEmitConstObjectLiteralGenericMethod1.js` | Mergiraf wrong: turns 8 untouched lines from LF into CRLF |
| 613fe2ad5a | `src/vs/platform/agentHost/node/agentService.ts` | Mergiraf wrong: does not compile |
| b635b2f1f1 | `src/github/activityBarViewProvider.ts` | weave wrong: keeps the call without the method |
| b635b2f1f1 | `src/github/pullRequestOverview.ts` | weave and Mergiraf wrong: the call stays, the method is gone |
| 01a8519c96 | `.github/workflows/triage.yml` | Mergiraf right: equal to ours there |
| 2c1bb2ccd4 | `.github/actions/check-component-ids/componentId-registry.js` | weave right |
| 064b4a513c | `service/frontend/namespace_handler.go` | weave right |
| 8b7fe00d20 | `chasm/lib/namespacereplication/fx.go` | weave right |
| 8b7fe00d20 | `chasm/lib/namespacereplication/statemachine_test.go` | weave right |
| 2d316fa3f3 | `packages/next/src/server/lib/switchyard-route-table.ts` | weave right; Mergiraf wrong: `patternOf` defined twice |
| 2d316fa3f3 | `packages/next/src/server/switchyard/routing/testdata/decide.json` | weave right |
| 2d316fa3f3 | `test/production/app-dir/switchyard-go/next.config.ts` | weave wrong: brings `compress: false` back |
| 5f3076cc2b | `packages/next/src/server/lib/switchyard-route-table.ts` | weave right |
| 5f3076cc2b | `packages/next/src/server/switchyard/routing/decide_test.go` | weave right; Mergiraf right: equal to theirs |
| 5f3076cc2b | `packages/next/src/server/switchyard/routing/testdata/decide.json` | weave right |
| 8e95d01ca0 | `test/production/app-dir/switchyard-go/switchyard-go.test.ts` | weave right |

## Every file

<a id="files-h1"></a>
### H1: One branch already holds the other side's exact file and moved on

12 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | What stops Yonk |
|---|---|---|---|---|---|
| BerriAI/litellm+pairs | 02c1a30bdf | `litellm/proxy/management_helpers/utils.py` | H1 | one answer | The driver sees no history. Both add the same 57-line function and then call it differently |
| BerriAI/litellm+pairs | 7d954bfaf7 | `litellm/ui/litellm-dashboard/src/lib/http/schema.d.ts` | H1 | one answer | The line is too long for Yonk to merge inside it (`too-large`) |
| getsentry/sentry+pairs | d08c96a88d | `static/app/views/settings/project/projectAttributeDetails.tsx` | H1 | one answer | The driver sees no history |
| temporalio/temporal+pairs | 8b7fe00d20 | `chasm/lib/namespacereplication/fx.go` | H1 | one answer | The driver sees no history |
| temporalio/temporal+pairs | 8b7fe00d20 | `chasm/lib/namespacereplication/statemachine_test.go` | H1 | one answer | The cross-file rule: its new code uses a function that conflicts in `tasks.go`. Alone, the file merges to theirs |
| vercel/next.js | 2d316fa3f3 | `packages/next/src/server/lib/switchyard-route-table.ts` | H1 | one answer | The driver sees no history |
| vercel/next.js | 2d316fa3f3 | `packages/next/src/server/switchyard/routing/testdata/decide.json` | H1 | one answer | The driver sees no history |
| vercel/next.js | 2d316fa3f3 | `test/production/app-dir/switchyard-go/next.config.ts` | H1 | one answer | The driver sees no history |
| vercel/next.js | 5f3076cc2b | `packages/next/src/server/lib/switchyard-route-table.ts` | H1 | one answer | The driver sees no history |
| vercel/next.js | 5f3076cc2b | `packages/next/src/server/switchyard/routing/decide_test.go` | H1 | one answer | The driver sees no history |
| vercel/next.js | 5f3076cc2b | `packages/next/src/server/switchyard/routing/testdata/decide.json` | H1 | one answer | The driver sees no history |
| vercel/next.js | 8e95d01ca0 | `test/production/app-dir/switchyard-go/switchyard-go.test.ts` | H1 | one answer | The driver sees no history; the file also is `ambiguous` |

- `utils.py` (02c1a30bdf): theirs' history holds ours' exact file; theirs adds a `try` and passes `response`.
- `schema.d.ts` (7d954bfaf7): ours' history holds theirs' exact file; ours' union of routes has all of theirs' and one more.
- `projectAttributeDetails.tsx` (d08c96a88d): ours' history holds theirs' exact file; ours renames the prop `border` to `borderColor`.
- `fx.go` (8b7fe00d20): theirs' history holds ours' file; theirs adds one `fx.Provide`.
- `statemachine_test.go` (8b7fe00d20): theirs' history holds ours' file; theirs adds one test.
- `switchyard-route-table.ts` (2d316fa3f3): theirs' history holds ours' file; theirs adds `compress`.
- `decide.json` (2d316fa3f3): theirs' history holds ours' file; theirs adds one case.
- `next.config.ts` (2d316fa3f3): theirs' history holds ours' file; theirs then removed `compress: false`.
- `switchyard-route-table.ts` (5f3076cc2b): theirs' history holds ours' file; theirs adds `dynamic`.
- `decide_test.go` (5f3076cc2b): theirs' history holds ours' file; theirs adds three cases.
- `decide.json` (5f3076cc2b): theirs' history holds ours' file; theirs adds a table and its cases.
- `switchyard-go.test.ts` (8e95d01ca0): theirs' history holds ours' file; theirs adds tests.

<a id="h1-resolve"></a>
#### What `yonk resolve` does with the 12

Run on 2027-01-01: each merge made with `git merge` and the Yonk driver, in a clone with the whole history of the files in conflict, then `yonk resolve <path>`. **11 of 12 are solved**, with the same file in both side orders. Before this check it was 10: `schema.d.ts` is new. The 7 next.js files equal the landed file. The other 5 are in merges of two open pull requests that nobody made by hand, so there is no landed file to compare with.

| Merge | File | Result | Commit that held the other side's file, and why it is not chance |
|---|---|---|---|
| 02c1a30bdf | `utils.py` | solved, theirs; nothing landed | `5c5d1898f03b`; the only file in conflict, and theirs still has all of ours' edit |
| 7d954bfaf7 | `schema.d.ts` | solved, ours; nothing landed | `850d4e6f9c92`; the only file in conflict, and ours still has all of theirs' edit (new rule) |
| d08c96a88d | `projectAttributeDetails.tsx` | left | `projectAttributes.tsx`, which git leaves in conflict too, does not match: ours never held theirs' version of it |
| 8b7fe00d20 | `fx.go` | solved, theirs; nothing landed | `be55cc864d68`; not in the merge base |
| 8b7fe00d20 | `statemachine_test.go` | solved, theirs; nothing landed | `3050bf24f0e6`; not in the merge base |
| 2d316fa3f3 | `switchyard-route-table.ts` | solved, equal to the landed file | `9e67803a0d79`; every file in conflict matches |
| 2d316fa3f3 | `decide.json` | solved, equal to the landed file | `e8b74d0b73cd`; not in the merge base |
| 2d316fa3f3 | `next.config.ts` | solved, equal to the landed file | `27d6a84c5268`; not in the merge base |
| 5f3076cc2b | `switchyard-route-table.ts` | solved, equal to the landed file | `2f678d6dcb22`; every file in conflict matches |
| 5f3076cc2b | `decide_test.go` | solved, equal to the landed file | `e13630b307c2`; every file in conflict matches |
| 5f3076cc2b | `decide.json` | solved, equal to the landed file | `b6a5a8d85069`; not in the merge base |
| 8e95d01ca0 | `switchyard-go.test.ts` | solved, equal to the landed file | `8fed36a060e8`; not in the merge base |

- The size limit for merging inside a line and the cross-file rule stop only the merge driver. `yonk resolve` takes a whole file, so neither matters there.
- The rule got stricter too: a branch that held the other side's file and then went back to a version from before it is no longer taken for the later one. Until then `yonk resolve` kept such a file. None of the 12 files, nor the files of [UNSOLVED.md's H1](UNSOLVED.md#files-h1), lost its answer by this.

<a id="files-a1"></a>
### A1: Each side adds a different named thing at the same place

5 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | What stops Yonk |
|---|---|---|---|---|---|
| BerriAI/litellm+pairs | 7e1f17b503 | `litellm/proxy/_lazy_features.py` | A1 | one answer | Two different items added at one place in a list |
| BerriAI/litellm+pairs | 7e1f17b503 | `litellm/proxy/pass_through_endpoints/success_handler.py` | A1 | one answer | Both sides add at three shared places |
| BerriAI/litellm+pairs | ad15e7c87b | `litellm/model_prices_and_context_window_backup.json` | A1 | one answer, solved | One entry both sides added with other blanks, beside removals |
| BerriAI/litellm+pairs | ad15e7c87b | `model_prices_and_context_window.json` | A1 | one answer, solved | As in the backup file beside it |
| calcom/cal.com+pairs | 195b320836 | `.github/workflows/devin-conflict-resolver.yml` | A1 | one answer | Two declarations added at one place in a workflow's script |

- `_lazy_features.py` (7e1f17b503): each side adds its own route prefixes to one list.
- `success_handler.py` (7e1f17b503): each adds its own import, `elif` branch and method for a new provider.
- `model_prices_and_context_window_backup.json` (ad15e7c87b): ours removes two entries (and changes many elsewhere); theirs adds entries beside them; theirs alone changes one `source`.
- `model_prices_and_context_window.json` (ad15e7c87b): the same two edits as `model_prices_and_context_window_backup.json`.
- `devin-conflict-resolver.yml` (195b320836): ours adds `forksNeedingMaintainerAccess`, theirs adds `isManualTrigger`.

<a id="files-i2"></a>
### I2: Import statements edited on both sides

3 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | What stops Yonk |
|---|---|---|---|---|---|
| BerriAI/litellm+pairs | e1981b453b | `tests/unit/litellm_core_utils/test_redact_messages.py` | I2 | one answer | Two import blocks edited at one place |
| calcom/cal.com+pairs | 31e5ad97e6 | `packages/features/bookings/repositories/BookingRepository.ts` | I2 | one answer | Both sides reorder one import block, each its own way |
| calcom/cal.com+pairs | 35f94ea9d1 | `packages/features/selectedCalendar/repositories/SelectedCalendarRepository.test.ts` | I2 | one answer | Two import blocks rewritten |

- `test_redact_messages.py` (e1981b453b): ours and theirs each add imports and tests; theirs' tests go at the end.
- `BookingRepository.ts` (31e5ad97e6): ours and theirs sort the imports differently; theirs also imports `Prisma` as a value.
- `SelectedCalendarRepository.test.ts` (35f94ea9d1): ours reorders the imports; theirs adds imports and 20 tests; ours renames `featureIds` to `teamIds` in old tests.

<a id="files-e1"></a>
### E1: Edits that touch but change different lines

2 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | What stops Yonk |
|---|---|---|---|---|---|
| BerriAI/litellm+pairs | 607fc4d1bf | `ui/litellm-dashboard/src/app/(dashboard)/usage/_components/components/EntityUsage/EntityUsage.tsx` | E1 | one answer | A line added beside a line the other side removes |
| BerriAI/litellm+pairs | 607fc4d1bf | `ui/litellm-dashboard/src/app/(dashboard)/usage/_components/components/UsagePageView.test.tsx` | E1 | one answer | Yonk cannot parse `typeof import("...")` as a type argument, so it merges lines |

- `EntityUsage.tsx` (607fc4d1bf): ours adds `teamList`; theirs moves the `selectedTags` state, on the next line, into props.
- `UsagePageView.test.tsx` (607fc4d1bf): ours replaces `mockClear()` with new mocks; theirs adds another `mockClear()` below it.

<a id="files-g1"></a>
### G1: Generated file: only its generator knows the answer

2 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | What stops Yonk |
|---|---|---|---|---|---|
| cline/cline+pairs | fc576a26b2 | `package-lock.json` | G1 | one answer | A lockfile: Yonk says to regenerate it |
| microsoft/typescript-go+pairs | 544f4d48a7 | `testdata/baselines/reference/compiler/declarationEmitConstObjectLiteralGenericMethod1.js` | G1 | one answer | A compiler baseline that does not parse |

- `package-lock.json` (fc576a26b2): each side changes dependencies.
- `declarationEmitConstObjectLiteralGenericMethod1.js` (544f4d48a7): each side changes the generated output of one method.

<a id="files-m1"></a>
### M1: One side moves or replaces code, the other edits it

2 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | What stops Yonk |
|---|---|---|---|---|---|
| calcom/cal.com+pairs | eccbfa00ff | `packages/features/handleMarkNoShow.ts` | M1 | one answer | One side replaced the statement the other edited |
| getsentry/sentry+pairs | e3179e84e8 | `src/sentry/integrations/slack/requests/event.py` | M1 | one answer | A function removed on one side and edited on the other |

- `handleMarkNoShow.ts` (eccbfa00ff): ours moves the update into `bookingRepository.updateNoShowHost`; theirs passes `noShowHost` where `true` was.
- `event.py` (e3179e84e8): ours moves the body into another function; theirs renames a class it calls.

<a id="files-s1"></a>
### S1: One side holds every change of the other and did more

2 files. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | What stops Yonk |
|---|---|---|---|---|---|
| mlflow/mlflow+pairs | 2c1bb2ccd4 | `.github/actions/check-component-ids/componentId-registry.js` | S1 | one answer | Both added the file; no base to tell an added line from a removed one |
| temporalio/temporal+pairs | 064b4a513c | `service/frontend/namespace_handler.go` | S1 | one answer | One side's added block is the other's with more after it |

- `componentId-registry.js` (2c1bb2ccd4): theirs has every line of ours and one more key.
- `namespace_handler.go` (064b4a513c): both add the same four lines; theirs adds five more.

<a id="files-o1"></a>
### O1: One answer, single case

1 file. Verdict: one answer.

| Repo | Merge | File | Kind | Verdict | What stops Yonk |
|---|---|---|---|---|---|
| mlflow/mlflow+pairs | 01a8519c96 | `.github/workflows/triage.yml` | O1 | one answer | YAML: both change `needs` of one job |

- `triage.yml` (01a8519c96): ours gates the job on a new `triage_gate`, which already needs `label`; theirs adds `label` to the job's `needs`.

<a id="files-r6"></a>
### R6: One side deleted or moved code that the other side changed or uses

7 files. Verdict: leave it.

| Repo | Merge | File | Kind | Verdict | What stops Yonk |
|---|---|---|---|---|---|
| BerriAI/litellm+pairs | 3ca66fd1b7 | `tests/integration/contracts.json` | R6 | leave it | Git calls no driver for a file one side deleted |
| BerriAI/litellm+pairs | 607fc4d1bf | `ui/litellm-dashboard/src/components/EntityUsageExport/utils.ts` | R6 | leave it | One side moved most of the file away |
| airbytehq/airbyte+pairs | eb9daf2a7c | `airbyte-integrations/connectors/source-granola/unit_tests/mock_server/test_notes.py` | R6 | leave it | Both sides edited the end of one file; Yonk cannot match it (`ambiguous`) |
| getsentry/sentry+pairs | 461c234fc8 | `tests/sentry/dynamic_sampling/per_org/test_calculations.py` | R6 | leave it | One side deleted code where the other edited |
| microsoft/vscode+pairs | 613fe2ad5a | `src/vs/platform/agentHost/node/agentService.ts` | R6 | leave it | The cross-file rule: theirs calls a method ours deleted. Alone, the file merges |
| microsoft/vscode-pull-request-github+pairs | b635b2f1f1 | `src/github/activityBarViewProvider.ts` | R6 | leave it | The merged import block does not parse (`invalid-result`) |
| microsoft/vscode-pull-request-github+pairs | b635b2f1f1 | `src/github/pullRequestOverview.ts` | R6 | leave it | The merged import block does not parse (`invalid-result`) |

- `contracts.json` (3ca66fd1b7): ours deletes the file, theirs adds 21 lines to it.
- `utils.ts` (607fc4d1bf): ours cuts the file to 25 lines; theirs makes `string[]` `readonly` in the functions cut.
- `test_notes.py` (eb9daf2a7c): theirs deletes `_SLICE_BOUNDS`, which the tests ours adds use.
- `test_calculations.py` (461c234fc8): theirs deletes a test and its imports; ours changes the tests around it.
- `agentService.ts` (613fe2ad5a): ours deletes `unregister` in another file; theirs calls it.
- `activityBarViewProvider.ts` (b635b2f1f1): theirs deletes `updateReviewers`; ours adds a call to it.
- `pullRequestOverview.ts` (b635b2f1f1): as in `activityBarViewProvider.ts`.

<a id="files-r5"></a>
### R5: Both sides rewrote the same code

5 files. Verdict: leave it.

| Repo | Merge | File | Kind | Verdict | What stops Yonk |
|---|---|---|---|---|---|
| BerriAI/litellm+pairs | ad95a9a7cd | `litellm/litellm_core_utils/prompt_templates/factory.py` | R5 | leave it | Both rewrote the same conditions |
| BerriAI/litellm+pairs | ad95a9a7cd | `litellm/llms/gemini/chat/transformation.py` | R5 | leave it | Both rewrote the same conditions |
| BerriAI/litellm+pairs | ad95a9a7cd | `litellm/llms/vertex_ai/gemini/transformation.py` | R5 | leave it | Both rewrote the same conditions |
| getsentry/sentry+pairs | e6a0ea2b08 | `static/app/components/events/groupingInfo/groupingVariant.tsx` | R5 | leave it | Both rewrote one component call |
| getsentry/sentry+pairs | e8a4ee5da1 | `static/app/views/explore/metrics/metricPanel/index.tsx` | R5 | leave it | Both rewrote one call with other arguments |

- `factory.py` (ad95a9a7cd): ours replaces the `startswith` test with a new function; theirs renames the constant it tested.
- `transformation.py` (ad95a9a7cd): as in `factory.py`: ours calls `gemini_fetches_url_itself`, theirs renames the constant to a plural.
- `transformation.py` (ad95a9a7cd): as in `factory.py`, plus both change one signature and one call.
- `groupingVariant.tsx` (e6a0ea2b08): ours switches the component; theirs passes it a new `subjectNode`, which the new component does not show.
- `index.tsx` (e8a4ee5da1): both rename two helpers, with different arguments.

<a id="files-r7"></a>
### R7: Both sides added the same thing in two ways

4 files. Verdict: leave it.

| Repo | Merge | File | Kind | Verdict | What stops Yonk |
|---|---|---|---|---|---|
| BerriAI/litellm+pairs | ad95a9a7cd | `litellm/types/llms/vertex_ai.py` | R7 | leave it | Both add a field of one name to one class |
| calcom/cal.com+pairs | 3ac4342a75 | `packages/emails/billing-email-service.ts` | R7 | leave it | Both added the file, and they differ |
| calcom/cal.com+pairs | e08aa861ba | `packages/emails/billing-email-service.ts` | R7 | leave it | The same as in merge 3ac4342a75 |
| getsentry/sentry+pairs | 7bfe1ab74a | `src/sentry/tasks/context_engine_index.py` | R7 | leave it | Both added the file, and they differ |

- `vertex_ai.py` (ad95a9a7cd): ours adds `media_resolution` to the class, theirs adds it with another type in a new base class.
- `billing-email-service.ts` (3ac4342a75): ours waits with `allSettled` and logs failures, theirs with `Promise.all`.
- `billing-email-service.ts` (e08aa861ba): the same two files as in 3ac4342a75.
- `context_engine_index.py` (7bfe1ab74a): theirs moves the query out of ours' `try` and adds a retry.

<a id="files-r1"></a>
### R1: Two different version numbers for one thing

1 file. Verdict: leave it.

| Repo | Merge | File | Kind | Verdict | What stops Yonk |
|---|---|---|---|---|---|
| langchain-ai/langgraph+pairs | 10ddd37a4f | `libs/langgraph/pyproject.toml` | R1 | leave it | Two version bounds for one dependency |

- `pyproject.toml` (10ddd37a4f): `>=4.0.3` against `>=4.1.0a1`.

<a id="files-r4"></a>
### R4: Both sides reworded the same text

1 file. Verdict: leave it.

| Repo | Merge | File | Kind | Verdict | What stops Yonk |
|---|---|---|---|---|---|
| BerriAI/litellm+pairs | 906ed3cad5 | `tests/e2e/test_proxy_client.py` | R4 | leave it | The same docstring reworded twice |

- `test_proxy_client.py` (906ed3cad5): both describe the new test in the module docstring; the imports beside it differ too.

<a id="files-r9"></a>
### R9: One side changes how every caller is written, the other adds callers

1 file. Verdict: leave it.

| Repo | Merge | File | Kind | Verdict | What stops Yonk |
|---|---|---|---|---|---|
| BerriAI/litellm+pairs | 607fc4d1bf | `ui/litellm-dashboard/src/app/(dashboard)/usage/_components/components/EntityUsage/EntityUsage.test.tsx` | R9 | leave it | Two edits on touching lines, in five places |

- `EntityUsage.test.tsx` (607fc4d1bf): theirs makes a prop required and renders every test through a wrapper; ours adds and renames tests that render without it.

