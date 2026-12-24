# Agent-PR pairs: where weave or Mergiraf merges and Yonk does not

Bead yonk-9pd6z. The run, its totals and how to repeat it are in
[BENCHMARK.md](../BENCHMARK.md) under "2026-12-23: git, Yonk, weave and
Mergiraf on agent-PR pairs". The data is in
`bench/runs/20261223T132600Z-agent-prs-pairs/`. This note explains Yonk's losses:
the 80 files that git leaves conflicted, that weave 0.7.1 or Mergiraf 0.20.0
merges, and that Yonk leaves conflicted.

The run covers 14 of the corpus's 19 repos, so the groups below can change
order once the rest is in.

No result of Yonk's was found to be a false clean merge: of 68 removed
conflicts, 66 read as right and 2 as unsure (the table in
BENCHMARK.md says why). Some losses below are conflicts Yonk is right to keep:
3 of weave's results and 13 of Mergiraf's are false clean merges.

## The losses by reason

The reason is what `yonk bench --why` gives for the file. "Checked right",
"False clean" and "Unsure" count the rivals' results that were read by hand,
so a file both rivals merge can count twice.

| Why Yonk leaves it | Files | weave merges | Mergiraf merges | Checked right | False clean | Unsure |
|---|--:|--:|--:|--:|--:|--:|
| same_entity_both_sides | 39 | 9 | 38 | 33 | 6 | 0 |
| toplevel_region | 16 | 8 | 14 | 8 | 6 | 0 |
| same_entity_both_sides / nested_insert | 7 | 7 | 3 | 7 | 3 | 0 |
| structured_clash / json_config | 5 | 5 | 2 | 7 | 0 | 0 |
| delete_vs_edit | 4 | 4 | 4 | 8 | 0 | 0 |
| parse_error | 2 | 1 | 1 | 0 | 1 | 0 |
| same_entity_both_sides / both_inserted | 2 | 2 | 0 | 2 | 0 | 0 |
| structured_clash / gha_pins | 2 | 0 | 2 | 1 | 0 | 0 |
| crossfile_kept | 1 | 1 | 0 | 1 | 0 | 0 |
| structured_clash / package_lock_json | 1 | 0 | 1 | 1 | 0 | 0 |
| structured_clash / toml_config | 1 | 0 | 1 | 0 | 0 | 1 |

Most losses are `same_entity_both_sides`: both sides changed the same function,
import or literal, in different places inside it. Mergiraf merges below the
entity, node by node, and wins most of these.

## Follow-ups

Only shapes where base, ours and theirs alone settle the answer. Each fixture
holds `base`, `ours`, `theirs` and `expected`, in
`bench/runs/20261223T132600Z-agent-prs-pairs/fixtures/`.
On all five, Yonk conflicts today and at least one rival writes `expected`.

1. **Merge the names of one import statement as a set.** Each side adds names
   to, or drops names from, the same `import { ... } from "m"`. Keep every
   name a side added and drop every name a side removed; keep the conflict
   when a dropped name is still used in the merged file. Fixture
   `fixtures/import-names`; vscode-pull-request-github, merge `5569a802f3d5`
   (`src/github/pullRequestOverview.ts`). Mergiraf gets this shape wrong too:
   it imports one name twice in `activityBarViewProvider.ts` of the same merge
   and in supabase `33b1077624c4` (`OrganizationCard.tsx`), and drops an import
   that is still used there (`OrganizationLayout.tsx`). None of the three
   compiles, so check the names of the whole merged file before accepting it.
2. **Merge a changed `if` condition with a changed body.** One side replaces
   the condition, the other edits a statement inside the block. Fixture
   `fixtures/if-condition-and-body`; temporal, merge `d3c05279e1b4`
   (`physical_task_queue_manager.go`, the same shape in 5 merges).
3. **Merge new entries with different keys in one map or struct literal.**
   Keep the conflict when both sides add the same key with different values.
   Fixture `fixtures/keyed-entries`; typescript-go, merge `2bb4ef156371`
   (`internal/checker/utilities.go`).
4. **Merge a JSON file by key when it has an old duplicate key.** A key that
   already appears twice in base, unchanged by both sides, makes Yonk drop to
   a line merge of the whole file; without it the same merge is clean. Keep
   the conflict when a side adds, removes or edits a duplicated key. Fixture
   `fixtures/json-old-duplicate-key`; cal.com, merge `55ee17465b6c`
   (`locales/en/common.json`, 19 such keys in base, the same in 3 merges).
5. **Let a side that only changed blank lines or indentation lose to a real
   edit.** Fixture `fixtures/layout-only-side`; continue, merge `49754406b3d2`
   (`src/index.ts`). In cal.com one PR also reindented whole files that the
   other edited, such as `RejectedAuditActionService.ts`.
   Built since (bead yonk-ccmsd.10) and measured on the same pairs: it removes
   none of the 317 conflicts. In `src/index.ts` strings such as
   `"--format <format>"` look like JSX, so the rule skips the file; see
   [the rerun](../BENCHMARK.md#2026-12-24-the-layout-only-rule-on-agent-pr-pairs-bead-yonk-tn9j6).

## What stays a conflict

- `nested_insert` and `both_inserted`: both sides added the same block and one
  has more. The three versions cannot tell "added later" from "removed again";
  the counterexample is in [STACKED_PR_RESTACK.md](STACKED_PR_RESTACK.md).
  This run has a real one: in next.js `2d316fa3f30e`,
  `switchyard-go/next.config.ts`, weave keeps the longer side and brings back
  `compress: false`, which theirs had removed; the merge that landed does not
  have it.
- `delete_vs_edit`: one side deletes what the other edits. The rivals' results
  read here were right, but a rule would have to guess that the delete was
  meant to win, or to lose.
- `structured_clash`: both sides set one key (a version, a dependency bound) to
  different values, or both added the file (next.js `decide.json`). Mergiraf writes both bounds into `pyproject.toml`, which
  neither side wrote.
- `crossfile_kept`: Yonk holds the file back because another file of the same
  merge is broken.

## Conflicts Yonk adds

Yonk leaves 7 files conflicted that git merges cleanly (weave 33, Mergiraf
0), and git's result is the better one in at least the first shape:

- vscode-pull-request-github `package.json`, merges `4b82175d8e4d` and
  `b635b2f1f14b`: ours edits six objects of the array
  `contributes.menus.webview/context`, theirs adds four others elsewhere in it.
  In `4b82175d8e4d` git keeps all ten changes. Yonk calls it a
  `structured_clash` and makes the whole file one conflict.
- Four lockfiles: `uv.lock` in mlflow `e8f977d7b09c` and airflow
  `43923eec3a0c` and `da5a025789ac`, `pnpm-lock.yaml` in supabase
  `588874178977`. Also a `structured_clash`: both sides changed the entry of
  one package. A conflict is defensible, since the lockfile can be generated
  again; in mlflow it spans all 20,000 lines, which is not useful.
- claude-code-action `test/trigger-validation.test.ts`, merge `8be48c87cdc1`:
  one side renames the `describe` and `it` blocks the other edits. Yonk keeps
  the conflict on structure alone.
