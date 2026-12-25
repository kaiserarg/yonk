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

yonk 61e0cebe12 (public main), saved in `status.json`. A file counts as its worse side order.

| Why Yonk left it | Files | right | right (same tokens) | conflict |
|---|--:|--:|--:|--:|
| same_entity_both_sides | 44 | 18 | 2 | 24 |
| toplevel_region | 14 | 2 | 0 | 12 |
| same_entity_both_sides/nested_insert | 7 | 1 | 0 | 6 |
| delete_vs_edit | 6 | 3 | 0 | 3 |
| structured_clash/json_config | 5 | 2 | 0 | 3 |
| parse_error | 2 | 0 | 0 | 2 |
| same_entity_both_sides/both_inserted | 2 | 0 | 0 | 2 |
| structured_clash/gha_pins | 2 | 0 | 0 | 2 |
| crossfile_kept | 1 | 0 | 0 | 1 |
| structured_clash/package_lock_json | 1 | 0 | 0 | 1 |
| structured_clash/toml_config | 1 | 0 | 0 | 1 |
| all | 85 | 26 | 2 | 57 |

These 28 files merge, with a result that was read by hand and is right. In two of them
(`sidebarsClassicML.ts`, `replication_events_test.go`) only the layout differs from the result
that was read:

- anthropics/claude-code-action: `src/github/context.ts` (414662af4d)
- anthropics/claude-code-action: `src/github/context.ts` (49b890aa19)
- anthropics/claude-code-action: `base-action/src/index.ts` (5870f107f5)
- anthropics/claude-code-action: `src/entrypoints/run.ts` (e8531714a8)
- anthropics/claude-code-action: `src/modes/tag/index.ts` (f71e811ce5)
- calcom/cal.com: `apps/web/public/static/locales/en/common.json` (3ac4342a75)
- calcom/cal.com: `packages/features/booking-audit/lib/service/BookingAuditViewerService.ts` (83c9ab4ef9)
- calcom/cal.com: `apps/web/modules/embed/components/Embed.tsx` (9cad9ea170)
- calcom/cal.com: `packages/features/booking-audit/lib/actions/AttendeeAddedAuditActionService.ts` (9d991139ed)
- calcom/cal.com: `packages/features/booking-audit/lib/actions/RejectedAuditActionService.ts` (9d991139ed)
- calcom/cal.com: `packages/features/booking-audit/lib/actions/RescheduleRequestedAuditActionService.ts` (9d991139ed)
- calcom/cal.com: `apps/web/public/static/locales/en/common.json` (e08aa861ba)
- getsentry/sentry: `static/app/components/core/form/generatedFieldRegistry.ts` (058396f9a2)
- getsentry/sentry: `static/app/views/settings/project/projectAttributes.tsx` (d08c96a88d)
- microsoft/typescript-go: `internal/checker/utilities.go` (2bb4ef1563)
- microsoft/vscode-pull-request-github: `src/github/createPRViewProvider.ts` (7e4f872f11)
- microsoft/vscode-pull-request-github: `src/common/settingKeys.ts` (ccf580ca56)
- microsoft/vscode-pull-request-github: `src/@types/vscode.proposed.chatParticipantAdditions.d.ts` (e1d55e345c)
- mlflow/mlflow: `docs/sidebarsClassicML.ts` (20e6e109ed)
- mlflow/mlflow: `mlflow/server/js/src/assistant/AssistantChatPanel.test.tsx` (6b6302c88f)
- mlflow/mlflow: `mlflow/tracing/constant.py` (9e9ad6bce5)
- temporalio/temporal: `service/matching/physical_task_queue_manager.go` (01e92a35ad)
- temporalio/temporal: `service/matching/physical_task_queue_manager.go` (295b6d96da)
- temporalio/temporal: `service/matching/physical_task_queue_manager.go` (68dccb7f96)
- temporalio/temporal: `common/wideevents/replication_events_test.go` (a3c18a4280)
- temporalio/temporal: `service/history/replication/replication_events.go` (a3c18a4280)
- temporalio/temporal: `service/matching/physical_task_queue_manager.go` (d3c05279e1)
- temporalio/temporal: `service/matching/physical_task_queue_manager.go` (de77180e26)

## Still in conflict, by what would clear them

Each of the 57 files is under its hardest conflict. This is a reading of the three versions, not a
test run. Ticket numbers are the ones this repository names; "built" means the code is on main and
these files still conflict.

| Kind | Files | Ticket |
|---|--:|---|
| Both sides added the file or block, and the incoming branch once held our exact version | 9 | yonk-cw5k9.17 (built): `yonk resolve` keeps the later side |
| One side moved code into a helper, the other edited that code | 7 | no ticket |
| Both sides edited the import block | 7 | no ticket number here; drafted as rule 1 of [E1](UNSOLVED.md#bead-e1) |
| A formatter ran on one side and also changed punctuation | 4 | no ticket (yonk-cw5k9.6, built, allows only spaces and trailing commas) |
| Each side adds a different statement or element at the same place | 4 | no ticket (yonk-cw5k9.26, built, covers keys and calls, but declines `defaults.py`) |
| Both sides edited, and one or both also reformatted | 3 | no ticket |
| Different words of one statement | 2 | no ticket |
| One side removes a parameter, the other adds one beside it | 1 | no ticket number here; drafted as rule 2 of [E1](UNSOLVED.md#bead-e1) |
| Single cases | 3 | no ticket |
| Both sides rewrote the same code or value | 9 | must stay a conflict |
| One side deleted code that the other side still uses or changed | 4 | must stay a conflict |
| Both sides added the same block, one with more, and no history says why | 2 | must stay a conflict |
| Generated files | 2 | must stay a conflict: run the generator |
| all | 57 | |

**Both sides added the file or block, and the incoming branch once held our exact version** (9). Must stay a conflict in the merge driver, which sees three files and no history. The branch history was searched: in all 9, an earlier commit of the incoming branch has our file byte for byte. `yonk resolve` itself was not run here.

- temporalio/temporal: `chasm/lib/namespacereplication/fx.go` (8b7fe00d20)
- temporalio/temporal: `chasm/lib/namespacereplication/statemachine_test.go` (8b7fe00d20)
- vercel/next.js: `packages/next/src/server/lib/switchyard-route-table.ts` (2d316fa3f3, 5f3076cc2b)
- vercel/next.js: `packages/next/src/server/switchyard/routing/decide_test.go` (5f3076cc2b)
- vercel/next.js: `packages/next/src/server/switchyard/routing/testdata/decide.json` (2d316fa3f3, 5f3076cc2b)
- vercel/next.js: `test/production/app-dir/switchyard-go/next.config.ts` (2d316fa3f3)
- vercel/next.js: `test/production/app-dir/switchyard-go/switchyard-go.test.ts` (8e95d01ca0)

**One side moved code into a helper, the other edited that code** (7). Three files have this conflict. The other 4 (`activityBarViewProvider.ts` and `pullRequestOverview.ts`) merge cleanly alone: Yonk holds them only because `pullRequestReviewCommon.ts`, which they use, conflicts in the same merge. Their clean results will need a check.

- getsentry/sentry: `src/sentry/integrations/slack/requests/event.py` (e3179e84e8)
- microsoft/vscode-pull-request-github: `src/github/activityBarViewProvider.ts` (5569a802f3, c00fd6ed48)
- microsoft/vscode-pull-request-github: `src/github/pullRequestOverview.ts` (5569a802f3, c00fd6ed48)
- microsoft/vscode-pull-request-github: `src/github/pullRequestReviewCommon.ts` (5569a802f3, c00fd6ed48)

**Both sides edited the import block** (7). One import moved, added or renamed on each side, or the same import with another blank line. `merge/import_edits.rs` is still empty.

- calcom/cal.com: `apps/web/modules/embed/components/Embed.tsx` (fb53fa4c30)
- calcom/cal.com: `apps/web/modules/event-types/components/tabs/advanced/EventAdvancedTab.tsx` (d5ba338004)
- calcom/cal.com: `packages/features/bookings/repositories/BookingRepository.ts` (31e5ad97e6)
- calcom/cal.com: `packages/features/ee/billing/service/billingProvider/IBillingProviderService.ts` (54f1d3e95f)
- calcom/cal.com: `packages/features/ee/billing/service/billingProvider/StripeBillingService.ts` (54f1d3e95f)
- calcom/cal.com: `packages/features/selectedCalendar/repositories/SelectedCalendarRepository.test.ts` (35f94ea9d1)
- getsentry/sentry: `static/app/components/exports/useDataExport.ts` (0bf7e17b6a)

**A formatter ran on one side and also changed punctuation** (4). The formatter added or removed a leading `|`, a `;` or `,` between type members, or parentheses around JSX.

- calcom/cal.com: `apps/web/lib/apps/installation/[[...step]]/getServerSideProps.ts` (fb53fa4c30)
- calcom/cal.com: `apps/web/modules/ee/workflows/components/WorkflowStepContainer.tsx` (fb53fa4c30)
- calcom/cal.com: `apps/web/modules/shell/navigation/NavigationItem.tsx` (fb53fa4c30)
- calcom/cal.com: `packages/features/bookings/lib/handleNewBooking/getAuditActionSource.ts` (b86288b0ce)

**Each side adds a different statement or element at the same place** (4). Two `const` lines in a workflow script, two commented `register(..)` calls, two JSX siblings, two Go `if` blocks.

- calcom/cal.com: `.github/workflows/devin-conflict-resolver.yml` (195b320836)
- getsentry/sentry: `src/sentry/options/defaults.py` (6ae8065726)
- getsentry/sentry: `static/app/views/dashboards/controls.tsx` (980c0072c1)
- microsoft/typescript-go: `internal/compiler/program.go` (45029031a4)

**Both sides edited, and one or both also reformatted** (3). The edits are in different places, but new indentation or sorted class names make every line differ.

- calcom/cal.com: `apps/web/modules/bookings/components/BookingDetailsSheet.tsx` (0abdfbd4bc)
- calcom/cal.com: `apps/web/modules/event-types/components/tabs/setup/EventSetupTab.tsx` (d6a5d430af)
- calcom/cal.com: `packages/features/booking-audit/client/components/BookingHistory.tsx` (83c9ab4ef9)

**Different words of one statement** (2). A renamed property beside a new function form; a new argument beside a simpler condition.

- calcom/cal.com: `packages/features/bookings/lib/payment/handleNoShowFee.test.ts` (c9718fab68)
- getsentry/sentry: `src/sentry/dashboards/endpoints/organization_dashboard_details.py` (c5f7fbb2ed)

**One side removes a parameter, the other adds one beside it** (1). `merge/list_removals.rs` is still empty.

- getsentry/sentry: `static/app/views/issueList/actions/utils.tsx` (b964f51d73)

**Single cases** (3). `common.json`: one side adds a key the file already has. `insights-call-history-view.tsx`: a version does not parse for Yonk. `index.ts`: one side only removed a blank line from code the other replaced.

- calcom/cal.com: `apps/web/modules/insights/views/insights-call-history-view.tsx` (fb53fa4c30)
- calcom/cal.com: `apps/web/public/static/locales/en/common.json` (55ee17465b)
- continuedev/continue: `src/index.ts` (49754406b3)

**Both sides rewrote the same code or value** (9). Someone has to choose: `Promise.all` or `Promise.allSettled`, `border` or `borderColor`, two lower bounds for one package, two gates for one job. The earlier check of `triage.yml` found one side enough, but only by knowing what the job needs.

- calcom/cal.com: `packages/emails/billing-email-service.ts` (3ac4342a75, e08aa861ba)
- calcom/cal.com: `packages/features/handleMarkNoShow.ts` (eccbfa00ff)
- getsentry/sentry: `src/sentry/tasks/context_engine_index.py` (7bfe1ab74a)
- getsentry/sentry: `static/app/components/events/groupingInfo/groupingVariant.tsx` (e6a0ea2b08)
- getsentry/sentry: `static/app/views/explore/metrics/metricPanel/index.tsx` (e8a4ee5da1)
- getsentry/sentry: `static/app/views/settings/project/projectAttributeDetails.tsx` (d08c96a88d)
- langchain-ai/langgraph: `libs/langgraph/pyproject.toml` (10ddd37a4f)
- mlflow/mlflow: `.github/workflows/triage.yml` (01a8519c96)

**One side deleted code that the other side still uses or changed** (4). The rivals merge these into undefined names or a call of a deleted method.

- airbytehq/airbyte: `airbyte-integrations/connectors/source-granola/unit_tests/mock_server/test_notes.py` (eb9daf2a7c)
- getsentry/sentry: `tests/sentry/dynamic_sampling/per_org/test_calculations.py` (461c234fc8)
- microsoft/vscode-pull-request-github: `src/github/activityBarViewProvider.ts` (b635b2f1f1)
- microsoft/vscode-pull-request-github: `src/github/pullRequestOverview.ts` (b635b2f1f1)

**Both sides added the same block, one with more, and no history says why** (2). The shorter side may have removed the rest on purpose.

- mlflow/mlflow: `.github/actions/check-component-ids/componentId-registry.js` (2c1bb2ccd4)
- temporalio/temporal: `service/frontend/namespace_handler.go` (064b4a513c)

**Generated files** (2). `package-lock.json`: `yonk lock fix`. The TypeScript baseline has to be generated again; Yonk does not recognise it as generated yet (yonk-cw5k9.18, built, does so for other files).

- cline/cline: `package-lock.json` (fc576a26b2)
- microsoft/typescript-go: `testdata/baselines/reference/compiler/declarationEmitConstObjectLiteralGenericMethod1.js` (544f4d48a7)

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
