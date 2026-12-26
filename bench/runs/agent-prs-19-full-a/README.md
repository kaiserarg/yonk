# Full agent-PR bench, group A (bead yonk-dx4j1.2)

`bench/run.sh` with git, Yonk, weave 0.7.1 and Mergiraf 0.20.0 over every corpus entry of
the first four repos the 19-repo run did not finish
(`bench/runs/20261225T164533Z-agent-prs-19-repos/`). A repo is here only when all three
tools finished every one of its entries.

## Repos

All four repos finished, for all three tools, with 0 of the 317 entries skipped. None is left out:

- calcom/cal.com: 80 pairs (the corpus has no landed merges of it).
- airbytehq/airbyte: 41 pairs (the corpus has no landed merges of it).
- temporalio/temporal: 18 landed merges and 80 pairs.
- microsoft/typescript-go: 18 landed merges and 80 pairs.

The run took two sessions. The first was stopped by its time limit during temporal's
pairs, after Yonk had finished them; the second kept that Yonk result and ran weave and
Mergiraf on the pairs from the start, with the same binaries. temporal's `extract` ran
beside the start of the typescript-go bench. Every other step ran one at a time.

## Results

Files over the finished repos. `merges` are landed merges, `pairs` are two open PRs merged
with each other, `code` is TS/JS, Python and Go.

| Files | Tool | Git conflicts | Removed | Added over git | Caught breaks | Flagged by `yonk check` |
|---|---|--:|--:|--:|--:|--:|
| all | yonk | 188 | 67 | 0 | 0 | 0 |
| all | weave | 188 | 48 | 16 | 0 | 0 |
| all | mergiraf | 188 | 67 | 0 | 0 | 3 |
| merges | yonk | 0 | 0 | 0 | 0 | 0 |
| merges | weave | 0 | 0 | 4 | 0 | 0 |
| merges | mergiraf | 0 | 0 | 0 | 0 | 0 |
| pairs | yonk | 188 | 67 | 0 | 0 | 0 |
| pairs | weave | 188 | 48 | 12 | 0 | 0 |
| pairs | mergiraf | 188 | 67 | 0 | 0 | 3 |
| code | yonk | 102 | 42 | 0 | 0 | 0 |
| code | weave | 102 | 37 | 14 | 0 | 0 |
| code | mergiraf | 102 | 58 | 0 | 0 | 3 |

The removed files were not all read by hand here, so "removed" does not mean "right". The
19-repo run has the hand checks, in its `checks.json`.

## Added conflicts

Files a tool leaves conflicted and git merges clean. Base, ours, theirs and the result
were read for each. git's result was right in every one (read, not
compiled), and Yonk and Mergiraf give the
same bytes as git.

- calcom/cal.com `c9718fab687b`, `packages/app-store/stripepayment/lib/PaymentService.ts`, weave: theirs renames the class `PaymentService` to `StripePaymentService` and adds a factory function, ours changes the body of one of its methods. weave conflicts the whole class (`rename_vs_edit_guard`), and says itself that no lines collide. git keeps the rename and the new body.
- airbytehq/airbyte `19ffbf849823`, `airbyte-integrations/connectors/source-ashby/manifest.yaml`, weave: ours adds a cursor under `definitions` and uses it in existing streams, theirs adds 10 streams and a `streams` key inside `definitions`. weave takes the top-level `definitions` and `streams` for deleted by theirs (`modify_delete_guard`) and conflicts both; theirs deleted neither. git's result, read as YAML, is exactly both sides' changes.
- airbytehq/airbyte `cd5f39805f4d`, `docs/ai-agents/README.md`, weave: ours adds a frontmatter key and two headings above the cards, theirs rewords the introduction and three cards. weave takes the cards for moved to the new heading and conflicts them (`statement_fold`). git has both edits.

The 2026-12-24 run has the first and the third too. The second is new: weave merged that
file clean then, with the same weave version. Run alone on the saved base, ours and theirs, weave
conflicts it every time (6 of 6), so it is not a matter of load. A likely cause, not
proven, is that the older bench did not send plain `*.yaml` files to the driver.

temporalio/temporal, all weave, the same nine files as in the 2026-12-24 run. In each, one side
renames a function and weave conflicts the whole function; git's result has the new name and
nothing left of the old one:

- temporalio/temporal `576984dc7ddb`, `service/history/history_engine2_test.go`, weave: ours renames two tests (`..._RejectsCompletedSnapshot`, `..._RejectsRunningSnapshot`, now `Ignores`) and their assertions. theirs doesn't touch either.
- temporalio/temporal `7724b7312e8c`, `service/history/workflow/mutable_state_impl.go`, weave: ours renames `closeTransactionInvalidateChasmTasksOnClose`. theirs changes the continue-as-new code far above it.
- temporalio/temporal `7724b7312e8c`, `service/history/workflow/mutable_state_impl_test.go`, weave: the test of that method, renamed by ours with its seven calls. theirs changes another test.
- temporalio/temporal `f7f48805d3a2`, `service/history/workflow/mutable_state_impl.go`, weave: the same rename against the same theirs, with another PR as ours.
- temporalio/temporal `f7f48805d3a2`, `service/history/workflow/mutable_state_impl_test.go`, weave: the same renamed test again.
- temporalio/temporal `7beab7ea495c`, `service/worker/workerdeployment/version_workflow_test.go`, weave: ours renames `Test_RegisterWorker_IncrementsRevisionNumber_WhenRevivingDeletedVersion` and changes what it expects, theirs changes the two lines of the same test that mock an activity. The only one where both sides edit the function, on different lines; git has both edits.
- temporalio/temporal `a0612b2b61d7`, `service/worker/workerdeployment/version_workflow_test.go`, weave: the same three versions of the file as in the line above, with another PR as ours.
- temporalio/temporal `af6d399a195f`, `service/matching/matching_engine_test.go`, weave: theirs renames `TestQueryWorkflowStickyWithoutExclusiveDirective` and rewrites it. ours doesn't touch it.
- temporalio/temporal `f74dc6185b05`, `common/worker_versioning/worker_versioning.go`, weave: theirs renames `checkTaskQueueVersionMembership` and `validatePinnedVersionInTaskQueue` and has them return more. ours changes only `StampFromCapabilities`, and calls neither anywhere else.

microsoft/typescript-go, all weave and all in landed merges, the same four files as in the 2026-12-24 run. In each, ours moves
three `describe` suites (`getCompletionsAtPosition`, `getReferencedSymbolsForNode`,
`getSignatureUsage`) from `Checker - ` to `LanguageService - ` names at the top of the file. theirs
touches none of them, and weave conflicts all three. The merges that landed have git's bytes:

- microsoft/typescript-go `87f191abf5e6`, `_packages/native-preview/test/sync/api.test.ts`, weave: theirs only adds a new suite, `Checker - getSymbolsInScope`.
- microsoft/typescript-go `87f191abf5e6`, `_packages/native-preview/test/async/api.test.ts`, weave: the async copy of the same change.
- microsoft/typescript-go `bbdf7a24bee7`, `_packages/native-preview/test/sync/api.test.ts`, weave: theirs only changes two `emitSkipped` values in `Program - emit`.
- microsoft/typescript-go `bbdf7a24bee7`, `_packages/native-preview/test/async/api.test.ts`, weave: the async copy of the same change.

## Caught breaks

0 caught breaks, for every tool: the bench found no file that a tool leaves conflicted and whose clean git result is broken.

git does have one broken clean merge here, which Yonk repairs without a conflict, so it is
not counted: in calcom/cal.com `34b030efe76e`,
`packages/app-store/_utils/payments/handlePaymentSuccess.ts`, both sides add the same
import of `safeStringify` in different places. git keeps it twice (a duplicate
identifier), Yonk once. That is Yonk's only clean result that differs from git's in these repos.

## Clean merges `yonk check` flags

A file git leaves conflicted, the tool merges, and `yonk check` finds broken. Each was
read, and each is a real false clean merge.

- calcom/cal.com `e08aa861ba54`, `packages/emails/billing-email-service.ts`, mergiraf: both sides add `sendProrationInvoiceEmails` and `sendProrationReminderEmails`. The result declares each twice and does not compile.
- calcom/cal.com `3ac4342a75d6`, `packages/emails/billing-email-service.ts`, mergiraf: the same two functions, declared twice again.
- airbytehq/airbyte `eb9daf2a7c2c`, `airbyte-integrations/connectors/source-granola/unit_tests/mock_server/test_notes.py`, mergiraf: theirs deletes `_SLICE_BOUNDS` and `_notes_within`, the tests ours adds use them. The result keeps the uses without the definitions, a `NameError` when they run.

Yonk and weave leave all three conflicted. Yonk and weave have no flagged clean merge.

## Driver errors

0 driver errors, for weave and for Mergiraf, in every finished repo.

## Against the 19-repo replay

No differences. The files git leaves conflicted, and those each tool leaves of them, are
the same as in `replay.json` of the 19-repo run.

## Build and commands

- Yonk: release build of `961aa46d3f64d098d5ff956f8b651c2f39d0d884`, the commit of the
  19-repo run. The binary has the same sha256 as that run's, in `build.json`, so the rows
  can be combined.
- weave-driver 0.7.1 (`cargo install --locked --git`, tag `v0.7.1`), mergiraf 0.20.0
  (`bench/tools.sh install mergiraf`), git 2.43.0, on 4 CPUs with `--jobs 2`.
- Other work ran on the machine, so don't compare the times of the tools.

```bash
R=bench/runs/agent_pairs_replay.py
T="--yonk YONK --weave PATH/weave-driver --mergiraf PATH/mergiraf"
python3 -I $R corpus --out CORPUS --only calcom/cal.com,airbytehq/airbyte,temporalio/temporal,microsoft/typescript-go
# Per half, such as calcom/cal.com+pairs:
python3 -I $R prepare --config CORPUS --work WORK --only HALF
bash bench/run.sh --config CORPUS --only HALF --filter blob:none --jobs 2 --why \
  --tools git,yonk,weave,mergiraf $T --work WORK --out HALF.json --markdown HALF.md
python3 -I $R extract --config CORPUS --work WORK --only HALF $T
python3 -I $R strip WORK

D=bench/runs/agent-prs-19-full-a
python3 -I bench/aggregate.py combine $D/corpus.toml $D out.json out.md --tools git,yonk,weave,mergiraf   # combined.json
python3 -I $R report $D          # the table above
python3 $D/test_run.py           # checks all of this, offline
```

For every half, `prepare` found no commit missing and no other merge base, and `extract`
left the same files conflicted as the bench (0 mismatches).
