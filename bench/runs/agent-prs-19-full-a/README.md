# Full agent-PR bench, group A (bead yonk-dx4j1.2)

`bench/run.sh` with git, Yonk, weave 0.7.1 and Mergiraf 0.20.0 over every corpus entry of
the first four repos the 19-repo run did not finish
(`bench/runs/20261225T164533Z-agent-prs-19-repos/`). A repo is here only when all three
tools finished every one of its entries.

## Repos

Finished, for all three tools and with 0 entries skipped:

- calcom/cal.com: 80 pairs (the corpus has no landed merges of it).
- airbytehq/airbyte: 41 pairs (the corpus has no landed merges of it).

Not finished, so none of their entries are reported:

- temporalio/temporal: time limit. Its 18 landed merges finished for all three tools and Yonk finished the 80 pairs, but weave was stopped during the pairs and Mergiraf did not start on them.
- microsoft/typescript-go: time limit. It is last in the order and the bench did not start on it.

## Results

Files over the finished repos. `merges` are landed merges, `pairs` are two open PRs merged
with each other, `code` is TS/JS, Python and Go.

| Files | Tool | Git conflicts | Removed | Added over git | Caught breaks | Flagged by `yonk check` |
|---|---|--:|--:|--:|--:|--:|
| all | yonk | 111 | 37 | 0 | 0 | 0 |
| all | weave | 111 | 25 | 3 | 0 | 0 |
| all | mergiraf | 111 | 37 | 0 | 0 | 3 |
| merges | yonk | 0 | 0 | 0 | 0 | 0 |
| merges | weave | 0 | 0 | 0 | 0 | 0 |
| merges | mergiraf | 0 | 0 | 0 | 0 | 0 |
| pairs | yonk | 111 | 37 | 0 | 0 | 0 |
| pairs | weave | 111 | 25 | 3 | 0 | 0 |
| pairs | mergiraf | 111 | 37 | 0 | 0 | 3 |
| code | yonk | 43 | 18 | 0 | 0 | 0 |
| code | weave | 43 | 19 | 1 | 0 | 0 |
| code | mergiraf | 43 | 33 | 0 | 0 | 3 |

The removed files were not all read by hand here, so "removed" does not mean "right". The
19-repo run has the hand checks, in its `checks.json`.

## Added conflicts

Files a tool leaves conflicted and git merges clean. Base, ours, theirs and the result
were read for each. git's result was right in every one, and Yonk and Mergiraf give the
same bytes as git.

- calcom/cal.com `c9718fab687b`, `packages/app-store/stripepayment/lib/PaymentService.ts`, weave: theirs renames the class `PaymentService` to `StripePaymentService` and adds a factory function, ours changes the body of one of its methods. weave conflicts the whole class (`rename_vs_edit_guard`), and says itself that no lines collide. git keeps the rename and the new body.
- airbytehq/airbyte `19ffbf849823`, `airbyte-integrations/connectors/source-ashby/manifest.yaml`, weave: ours adds a cursor under `definitions` and uses it in existing streams, theirs adds 10 streams and a `streams` key inside `definitions`. weave takes the top-level `definitions` and `streams` for deleted by theirs (`modify_delete_guard`) and conflicts both; theirs deleted neither. git's result, read as YAML, is exactly both sides' changes.
- airbytehq/airbyte `cd5f39805f4d`, `docs/ai-agents/README.md`, weave: ours adds a frontmatter key and two headings above the cards, theirs rewords the introduction and three cards. weave takes the cards for moved to the new heading and conflicts them (`statement_fold`). git has both edits.

The 2026-12-24 run has the first and the third too. The second is new: weave merged that
file clean then, with the same weave version. Run alone on the saved base, ours and theirs, weave
conflicts it every time (6 of 6), so it is not a matter of load. A likely cause, not
proven, is that the older bench did not send plain `*.yaml` files to the driver.

## Caught breaks

0 caught breaks, for every tool: no tool left a conflict in a file where git's clean result is broken.

git does have one broken clean merge here, which Yonk repairs without a conflict, so it is
not counted: in calcom/cal.com `34b030efe76e`,
`packages/app-store/_utils/payments/handlePaymentSuccess.ts`, both sides add the same
import of `safeStringify` in different places. git keeps it twice (a duplicate
identifier), Yonk once. That is Yonk's only clean result that differs from git's in the two repos.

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

