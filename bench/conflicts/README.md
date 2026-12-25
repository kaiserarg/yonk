# The real conflicts a rival merges and Yonk left

In the benchmark run `bench/runs/20261224T133608Z-agent-prs-all`, Yonk left 85 files in
conflict that weave or Mergiraf merged. `cases.json` lists them. This replays all of
them with today's `yonk` and says, file by file, whether it now merges them and whether
the result is right, so a new merge rule is measured in minutes instead of days.

```bash
cargo build --release -p yonk
python3 -I bench/conflicts/replay.py                       # the whole list
python3 -I bench/conflicts/replay.py --only calcom/cal.com --shape toplevel_region
python3 -I bench/conflicts/replay.py --show 9d991139ed:packages/features/booking-audit/lib/actions/RejectedAuditActionService.ts
python3 -I bench/conflicts/replay.py --save                # write status.json
```

The first run took 1 min 57 s on a 4-core cloud machine: it clones 12 repos and keeps
about 60 MB in `~/.cache/yonk-conflicts` (`--cache DIR` for another folder outside this
repo). A second run took 35 s and needs no network.

## Today

yonk f00624a6d8, saved in `status.json`. A file counts as its worse side order.

| Why Yonk left it | Files | right | conflict |
|---|--:|--:|--:|
| same_entity_both_sides | 44 | 8 | 36 |
| toplevel_region | 14 | 0 | 14 |
| same_entity_both_sides/nested_insert | 7 | 0 | 7 |
| delete_vs_edit | 6 | 0 | 6 |
| structured_clash/json_config | 5 | 0 | 5 |
| parse_error | 2 | 0 | 2 |
| same_entity_both_sides/both_inserted | 2 | 0 | 2 |
| structured_clash/gha_pins | 2 | 0 | 2 |
| crossfile_kept | 1 | 0 | 1 |
| structured_clash/package_lock_json | 1 | 0 | 1 |
| structured_clash/toml_config | 1 | 0 | 1 |
| all | 85 | 8 | 77 |

These 8 files already merge, with a result that was read by hand and is right:

- calcom/cal.com: `packages/features/booking-audit/lib/actions/AttendeeAddedAuditActionService.ts` (9d991139ed)
- calcom/cal.com: `packages/features/booking-audit/lib/actions/RejectedAuditActionService.ts` (9d991139ed)
- calcom/cal.com: `packages/features/booking-audit/lib/actions/RescheduleRequestedAuditActionService.ts` (9d991139ed)
- temporalio/temporal: `service/matching/physical_task_queue_manager.go` (01e92a35ad)
- temporalio/temporal: `service/matching/physical_task_queue_manager.go` (295b6d96da)
- temporalio/temporal: `service/matching/physical_task_queue_manager.go` (68dccb7f96)
- temporalio/temporal: `service/matching/physical_task_queue_manager.go` (d3c05279e1)
- temporalio/temporal: `service/matching/physical_task_queue_manager.go` (de77180e26)

## What the states mean

- `right`: the same bytes as a result somebody read and found right.
- `right (same tokens)`: the same code as a right result in another layout. Only for
  `.ts`, `.go`, `.json`, `.js`, `.jsx` and `.tsx` files; line breaks that can change the
  meaning still count.
- `needs a check`: merged, but nobody has read this result. It never counts as right.
- `wrong`: a result somebody read and found to be a false clean merge. Exit code 1.
- `failed`, `cannot rebuild`: yonk or git stopped, or the commits are gone. Exit code 2.

## Adding a verdict

Read the file with `--show`. For a result that needs a check it also prints a line with
its hashes: set the verdict (`right`, `false_clean` or `unsure`) and add the line to the
file's `results` in `cases.json`. Keep `"tool": "yonk"`: `--make-cases`, which rebuilds
the list from the benchmark run, keeps only those lines.

`sha256` is the hash of the file's bytes. `same_code_sha256` is the hash of its code
without the layout, or `null` where that cannot be told. Older lines call it `tokens`,
which GitGuardian reads as a leaked secret, so a pull request that adds one fails.
`replay.py` reads both names, but write only the new one. The old lines stay as they are:
a diff that renames them still shows them to the scanner, and whether it passes could not
be tried.

Never commit source from these repos: some are not under an open-source license. Only
hashes, paths and commit ids belong here.

Nobody has read any result for these 12 files, so a merge of one always needs a check:

- calcom/cal.com: `apps/web/modules/bookings/components/BookingDetailsSheet.tsx` (0abdfbd4bc)
- calcom/cal.com: `.github/workflows/devin-conflict-resolver.yml` (195b320836)
- calcom/cal.com: `packages/features/selectedCalendar/repositories/SelectedCalendarRepository.test.ts` (35f94ea9d1)
- calcom/cal.com: `packages/features/ee/billing/service/billingProvider/IBillingProviderService.ts` (54f1d3e95f)
- calcom/cal.com: `packages/features/ee/billing/service/billingProvider/StripeBillingService.ts` (54f1d3e95f)
- calcom/cal.com: `packages/features/booking-audit/client/components/BookingHistory.tsx` (83c9ab4ef9)
- calcom/cal.com: `apps/web/modules/event-types/components/tabs/setup/EventSetupTab.tsx` (d6a5d430af)
- calcom/cal.com: `packages/features/handleMarkNoShow.ts` (eccbfa00ff)
- calcom/cal.com: `apps/web/lib/apps/installation/[[...step]]/getServerSideProps.ts` (fb53fa4c30)
- calcom/cal.com: `apps/web/modules/ee/workflows/components/WorkflowStepContainer.tsx` (fb53fa4c30)
- calcom/cal.com: `apps/web/modules/embed/components/Embed.tsx` (fb53fa4c30)
- calcom/cal.com: `apps/web/modules/shell/navigation/NavigationItem.tsx` (fb53fa4c30)

For 4 more, the only verdict is `unsure`:

- getsentry/sentry: `src/sentry/tasks/context_engine_index.py` (7bfe1ab74a)
- getsentry/sentry: `static/app/views/settings/project/projectAttributeDetails.tsx` (d08c96a88d)
- getsentry/sentry: `static/app/components/events/groupingInfo/groupingVariant.tsx` (e6a0ea2b08)
- langchain-ai/langgraph: `libs/langgraph/pyproject.toml` (10ddd37a4f)

## Limits

Each merge is rebuilt in a tiny repo with the files both sides changed, every
`.gitattributes` and every `package.json`, but no history. Yonk learns from history whose
changelog entries go first, and replays refactors recorded in commit messages; neither
happens here.

Tests: `python3 -m unittest discover -s bench/conflicts`
