# Agent-PR pairs: where weave or Mergiraf merges and Yonk does not

Bead yonk-9pd6z. The run, its totals and how to repeat it are in
[BENCHMARK.md](../BENCHMARK.md) under "2026-12-23: git, Yonk, weave and
Mergiraf on agent-PR pairs". The data is in
`bench/runs/20261223T132600Z-agent-prs-pairs/`. This note explains Yonk's losses:
the 80 files that git leaves conflicted, that weave 0.7.1 or Mergiraf 0.20.0
merges, and that Yonk leaves conflicted.

The run covers 14 of the corpus's 19 repos. The rerun of 2026-12-24 covers 14
too, with sentry in place of supabase; its loss table is in
[its own section](#2026-12-24-the-rerun-after-the-fixes-bead-yonk-ccmsd13).
The run of 2026-12-25 adds repos the rerun left out; its loss table is in
[its own section](#2026-12-25-the-repos-added-bead-yonk-rk03r). grafana and litellm were
added later: see [grafana's](#2026-12-25-grafana-added-bead-yonk-5yb3j) and
[litellm's](#2026-12-25-litellm-added-bead-yonk-l9lm5).

**The newest totals** are from the run of 2026-12-30
([BENCHMARK.md](../BENCHMARK.md#2026-12-30-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-conflicted-files-again-on-main-21c0a1b3)):
of the 493 conflicted files, Yonk removes 237 (48%), Mergiraf 178 (36.1%) and
weave 133 (26.9%). Claude, working for Yonk, read the results: all 237 of Yonk's,
155 of Mergiraf's and 122 of weave's. Among those, 20 of Mergiraf's and 4 of
weave's are false clean merges. None of Yonk's was found to be one in this run,
and 2 are unsure. Some of Yonk's newer rules were tested on files of this corpus,
so it is not a fresh test of them. Random tests found other wrong merges in Yonk
after this run, and not all are fixed yet. Mergiraf removes 34 files that Yonk
leaves and weave 20.

The loss tables below are from older runs on older Yonk builds; the newest of
them is in [the last section](#2026-12-25-all-19-repos-on-one-build-bead-yonk-2f8rn),
where Yonk removes 166 of 493.

In the run of 2026-12-23, no result of Yonk's was found to be a false clean
merge: of 68 removed conflicts, 66 read as right and 2 as unsure (the table in
BENCHMARK.md says why). Some losses below are conflicts Yonk is right to keep:
3 of weave's results and 13 of Mergiraf's are false clean merges.

## A Mergiraf result that depends on the machine's load

`docs/api-reference/v2/openapi.json` in cal.com `93da4354864f` (three versions of
760 to 800 KB) was conflicted for Mergiraf in the run of 2026-12-23 and merged
in the later ones (bead yonk-socjm). The cause is Mergiraf's own time limit:
`mergiraf merge` gives a structured merge 10 seconds by default, then returns
git's line merge. It exits 1 with the warning "took too long, falling back to
Git", so the bench counts a plain conflict, not a driver error. Its own 30-second
`--driver-timeout` is never reached.

Mergiraf 0.20.0 on this file, on a 4-core Linux machine:

| Machine | `--timeout` | Time | Result |
|---|---|--:|---|
| idle (5 runs) | default | 4.5 to 4.7 s | merged, the same bytes each time |
| 16 busy loops (5 runs) | default | 11.6 to 12.0 s | conflict, git's fallback |
| 16 busy loops (2 runs) | `0` (no limit) | 22 to 26 s | merged, the same bytes as idle |
| idle (1 run) | `100` | 0.5 s | conflict, git's fallback |

The log of the 2026-12-23 run was not kept, so its load is not known. Its record
fits the fallback: one hunk and 124 conflict lines, the same as git. So
Mergiraf's count on large files can move with what else the machine runs. The
bench's driver line (`bench/tools.sh`) passed no `--timeout` in these runs, which
is also what Mergiraf's setup for git gives a user.

Since 2026-12-30 the bench gives Mergiraf 60 seconds (`--timeout 60000`, under a
90-second `--driver-timeout`) and reports a conflict left by that limit as a
`timeout` driver error: on a 4-core Linux machine, this file, `package-lock.json`
in cline `fc576a26b2e5` and `_lazy_openapi_snapshot.json` in litellm
`7e1f17b50318` then merged to the same bytes without and with 4 busy loops (in up
to 23 seconds under load, where the default 10 failed two of the three). The
published totals in [BENCHMARK.md](../BENCHMARK.md) are unchanged, but Mergiraf's
"Removed" there is low by 2 in the full-bench table (176), by 1 in litellm's own
table (8) and by 1 in the 2026-12-23 total (108).

To repeat it, take the file from the merge's base (`0cdd7c960531`) and parents
(`889dd32df65c`, `885a880d39fc`) and run
`mergiraf merge --git base ours theirs -p openapi.json`, idle and under load.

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

## 2026-12-24: the three cal.com locale merges, run again (bead yonk-e6txn)

**The conflicts are not gone.** Yonk now merges a JSON file by key around old,
untouched duplicate keys, and that was expected to clear
`apps/web/public/static/locales/en/common.json` in these three merges. It
clears none of them: the results are the same as on 2026-12-23.

| Merge | git | Yonk, 2026-12-23 | Yonk, 2026-12-24 | Conflict lines, before and after |
|---|---|---|---|--:|
| `55ee17465b6c` | conflict | conflict | conflict | 32, 32 |
| `e08aa861ba54` | conflict | conflict | conflict | 25, 25 |
| `3ac4342a75d6` | conflict | conflict | conflict | 25, 25 |

The verdicts are for the locale file alone; the conflict lines are for the
whole merge. The last two merges also conflict in three `packages/emails/`
TypeScript files, as before.

The old duplicate keys are not what stops Yonk here. It merges a JSON file by
key only if it can print the parsed file back byte for byte, and otherwise
merges it by line. A few lines, the same in base, ours and theirs, break that:

- `55ee17465b6c`: 4 lines have no space after the colon. Ours also adds a second
  `per_month` and a second `payment_successful`, each with another value than
  the copy in base. Yonk refuses a new duplicate key on purpose.
- `e08aa861ba54` and `3ac4342a75d6`: 5 lines are indented by 4 spaces instead of
  2, and 2 have no space after the colon.

To check this, `yonk merge` ran on edited copies of the three versions.
"Layout tidied" rewrites only those lines, the same way in all three;
"new duplicates dropped" removes the two copies ours adds.

| Merge | Copies | Yonk |
|---|---|---|
| `55ee17465b6c` | unchanged | conflict |
| `55ee17465b6c` | layout tidied | conflict |
| `55ee17465b6c` | new duplicates dropped | conflict |
| `55ee17465b6c` | layout tidied and new duplicates dropped | clean |
| `e08aa861ba54` | unchanged | conflict |
| `e08aa861ba54` | layout tidied | clean |
| `3ac4342a75d6` | unchanged | conflict |
| `3ac4342a75d6` | layout tidied | clean |

In each clean result every top-level key has the value a three-way merge by key
gives it: all keys either side added and all one-sided edits are there, and the
old duplicates are all kept. So keeping the original bytes of untouched lines
should clear the last two merges. `55ee17465b6c` should stay a conflict.

The record is `bench/runs/20261224-calcom-json-rerun.json`. To repeat the run,
put the three `[[merge]]` entries of
`bench/runs/20261223T132600Z-agent-prs-pairs/corpus.toml` in `$W/corpus.toml`:

```bash
REPO=calcom/cal.com+pairs
python3 -I bench/runs/agent_pairs_replay.py prepare --config $W/corpus.toml --work $W --only $REPO
bash bench/run.sh --config $W/corpus.toml --only $REPO --filter blob:none --jobs 2 --why \
  --tools git,yonk --yonk target/release/yonk --work $W --out $W/out.json --markdown $W/out.md
python3 -I bench/runs/agent_pairs_replay.py strip $W
python3 -I bench/runs/agent_pairs_replay.py extract --config $W/corpus.toml --work $W --only $REPO \
  --yonk target/release/yonk
```

## 2026-12-24: the rerun after the fixes (bead yonk-ccmsd.13)

The run, its totals and the repos it leaves out are in
[BENCHMARK.md](../BENCHMARK.md#2026-12-24-git-yonk-weave-and-mergiraf-on-agent-prs-run-again-bead-yonk-ccmsd13).
The data is in `bench/runs/20261224T133608Z-agent-prs-all/`. On its 14 repos Yonk removes
74 of 347 conflicts, Mergiraf 126 and weave 90. This section explains the
85 files that a rival merges and Yonk leaves conflicted. The columns are those
of "The losses by reason" above. Of the results counted here, 36 of weave's 39
and 57 of Mergiraf's 70 were read by hand.

| Why Yonk leaves it | Files | weave merges | Mergiraf merges | Checked right | False clean | Unsure |
|---|--:|--:|--:|--:|--:|--:|
| same_entity_both_sides | 44 | 10 | 42 | 38 | 4 | 2 |
| toplevel_region | 14 | 10 | 12 | 9 | 6 | 0 |
| same_entity_both_sides / nested_insert | 7 | 7 | 3 | 7 | 3 | 0 |
| delete_vs_edit | 6 | 3 | 6 | 7 | 1 | 1 |
| structured_clash / json_config | 5 | 5 | 2 | 7 | 0 | 0 |
| parse_error | 2 | 1 | 1 | 1 | 1 | 0 |
| same_entity_both_sides / both_inserted | 2 | 2 | 0 | 2 | 0 | 0 |
| structured_clash / gha_pins | 2 | 0 | 2 | 1 | 0 | 0 |
| crossfile_kept | 1 | 1 | 0 | 1 | 0 | 0 |
| structured_clash / package_lock_json | 1 | 0 | 1 | 1 | 0 | 0 |
| structured_clash / toml_config | 1 | 0 | 1 | 0 | 0 | 1 |

Half of these files (42) are in three repos: 27 in cal.com, 10 in temporal and
5 in mlflow. All of them were losses on 2026-12-23 too. Five of temporal's are
one shape in one file, the `if` condition in `physical_task_queue_manager.go`,
and 3 of the 5 `json_config` files are the cal.com locale file of the section
above.

### The five shapes of 2026-12-23: the fixtures merge, the real files don't

Yonk now writes `expected` for all five fixtures of the earlier run. The files
they were cut from still conflicted in this run, which is why the total barely
moves: 63 to 66 on the 13 repos both runs share. Each real file has one more
detail than its fixture:

| Shape | Its fixture | The real file | What blocked it |
|---|---|---|---|
| Names of one import | merges | `5569a802f3d5` conflicts | theirs also turned the file from LF to CRLF |
| `if` condition and body | merges | `d3c05279e1b4` conflicts | the new condition has two lines and a comment above it |
| Keyed entries | merges | `2bb4ef156371` conflicts | the map is returned from a function passed to a call |
| Old duplicate JSON key | merges | `55ee17465b6c` conflicts | ours adds new duplicate keys; it should stay a conflict |
| Layout-only side | merges | `49754406b3d2` conflicts | ours drops a blank line inside a block theirs rewrites |

The blockers were found by dropping edits from both sides of the real file, one
at a time, for as long as Yonk still conflicted.

### What to merge next

Ordered by how safe the rule is. Each has a fixture in
`bench/runs/20261224T133608Z-agent-prs-all/fixtures/` that Yonk still leaves
conflicted on main at `f00624a`, and all of them are settled by the three
versions alone. Cut the next fixtures from the real file, not from a sketch of
the shape.

1. **Compare lines without their line endings when one side converts a file.**
   One side changes every line from LF to CRLF, or back, and the other edits
   some lines. Merge the text, then write the converted side's ending. Keep the
   conflict when both sides convert. Fixture `fixtures/line-endings-one-side`;
   vscode-pull-request-github, merge `5569a802f3d5` (`pullRequestOverview.ts` and
   `activityBarViewProvider.ts`; `c00fd6ed48b8` has the same two). With the
   endings made equal, Yonk merges all four files. Mergiraf imports a
   name twice in one file of each merge.
2. **Merge code added just before a comment that the other side only rewords.**
   Fixture `fixtures/insert-before-reworded-comment`; claude-code-action, merge
   `f71e811ce5e6` (`src/modes/tag/index.ts`).
3. **Merge new keyed entries in a map inside a function literal.** The rule for
   maps exists; it does not reach a map returned from a function that is an
   argument. Keep the conflict when both sides add one key. Fixture
   `fixtures/keyed-entries-in-closure`; typescript-go, merge `2bb4ef156371`
   (`internal/checker/utilities.go`).

### Merged since this run

Two more shapes were on the list above. Main at `f00624a` writes `expected` for both
fixtures, but the run above was made before that and the real files were not
merged again:

- **A class that one side only re-indented** (#560). Fixture
  `fixtures/reindented-class`; cal.com, merge `9d991139ed93` (three
  `*AuditActionService.ts` files).
- **A changed `if` header of several lines, comment included, with a changed
  body** (#566), in Go only. Fixture `fixtures/if-condition-with-comment`;
  temporal, merge `d3c05279e1b4` (`physical_task_queue_manager.go`).

### What should stay a conflict

- claude-code-action `e8531714a896` (`src/entrypoints/run.ts`): one side adds a
  statement beside a line the other edits, which Yonk merges on its own. Here ours
  also removes an early `return` in the same function. That guard is a
  safety rule and stays.
- The groups under "What stays a conflict" above: `nested_insert`,
  `both_inserted`, `delete_vs_edit`, and two values for one key.

## 2026-12-25: the repos added (bead yonk-rk03r)

The run, its totals and the two repos run later are in
[BENCHMARK.md](../BENCHMARK.md#2026-12-25-git-yonk-weave-and-mergiraf-on-the-agent-pr-repos-left-out-bead-yonk-rk03r).
The data is in `bench/runs/20261225T134119Z-agent-prs-pairs-5-repos/`. It adds
home-assistant/core, microsoft/vscode and supabase/supabase to the 14 repos of the
section above. This section explains the 16 files that a rival
merges and Yonk leaves conflicted. The columns are those of the first table on
this page; every rival result counted here was read by hand.

| Why Yonk leaves it | Files | weave merges | Mergiraf merges | Checked right | False clean | Unsure |
|---|--:|--:|--:|--:|--:|--:|
| same_entity_both_sides | 8 | 2 | 8 | 8 | 2 | 0 |
| toplevel_region | 6 | 2 | 6 | 6 | 2 | 0 |
| delete_vs_edit | 1 | 0 | 1 | 1 | 0 | 0 |
| structured_clash / requirements | 1 | 1 | 0 | 1 | 0 | 0 |

- **Imports are most of `toplevel_region`.** In supabase `33b1077624c4` ours
  rewrites the import paths of three files and theirs adds or drops imports in
  the same block. Mergiraf merges all three, and two of its results don't
  compile. In home-assistant's `lyric/conftest.py` and `nightscout/test_sensor.py`
  both rivals join the two blocks right.
- **`same_entity_both_sides` has the safest wins.** In home-assistant ours changes
  one argument line and theirs a comment on the line above it (`cf2d96beb88d`),
  or ours renames an attribute and theirs adds statements around it
  (`c865cfd51ff9`). Each side's tokens are apart, and Mergiraf merges below the line.
- **What should stay a conflict here:** both sides adding the same member with
  something extra on one side, as in supabase `589b4ac16410`, where Mergiraf
  declares `extraDropdownItems` twice. In vscode `8417feef2977` it writes one index
  signature twice, for the same reason.

## 2026-12-25: grafana added (bead yonk-5yb3j)

The run and its totals are in
[BENCHMARK.md](../BENCHMARK.md#2026-12-25-grafanagrafana-added-to-the-agent-pr-run-bead-yonk-5yb3j).
The data is in `bench/runs/20261225T134119Z-agent-prs-pairs-5-repos/grafana/`.
This section explains the 12 files of grafana/grafana that a rival merges and Yonk
leaves conflicted. They are not in the table of the section above. The columns are those
of the first table on this page; every rival result counted here was read by hand.

| Why Yonk leaves it | Files | weave merges | Mergiraf merges | Checked right | False clean | Unsure |
|---|--:|--:|--:|--:|--:|--:|
| same_entity_both_sides | 7 | 5 | 6 | 11 | 0 | 0 |
| same_entity_both_sides / nested_insert | 2 | 2 | 1 | 2 | 1 | 0 |
| structured_clash / json_config | 2 | 0 | 2 | 1 | 1 | 0 |
| same_entity_both_sides / both_inserted | 1 | 1 | 0 | 1 | 0 | 0 |

- **The losses are mostly feature flags.** 9 of the 12 files are the flag
  registry `registry.go` or files generated from it: each side adds its own flag at
  one place in a list. A list of keyed objects, with the conflict kept
  when both sides add one key, would clear most of them. The key check matters: in
  `514156d16678` both sides add `flameGraph.tableNg`, and Mergiraf lists it twice.

## 2026-12-25: litellm added (bead yonk-l9lm5)

The run and its totals are in
[BENCHMARK.md](../BENCHMARK.md#2026-12-25-berriailitellm-added-to-the-agent-pr-run-bead-yonk-l9lm5).
The data is in `bench/runs/20261225T134119Z-agent-prs-pairs-5-repos/litellm/`.
This section explains the 3 files of BerriAI/litellm that a rival merges and Yonk
leaves conflicted. They are not in the tables of the sections above. The columns are those
of the first table on this page; every rival result counted here was read by hand.

| Why Yonk leaves it | Files | weave merges | Mergiraf merges | Checked right | False clean | Unsure |
|---|--:|--:|--:|--:|--:|--:|
| same_entity_both_sides | 2 | 0 | 2 | 1 | 1 | 0 |
| parse_error | 1 | 1 | 0 | 1 | 0 | 0 |

- **Two of the three are wins Yonk could have.** In `types.ts` (`607fc4d1bf88`) ours makes
  a field optional and theirs makes its type `readonly`; Mergiraf writes both. In
  `ModelHubTable.tsx` (`aef4f43ae724`) ours adds a name to an import and theirs adds an
  import below it. weave merges it; Yonk reports a parse error and falls back to lines.
- **One should stay a conflict.** In `EntityUsage.test.tsx` (`607fc4d1bf88`) theirs made a prop
  required and wrapped the component in its tests, and ours added tests that render it bare.
  Mergiraf keeps both, and those tests no longer type-check.
- The newer build of the 19-repo run leaves the same three files conflicted.

## 2026-12-25: all 19 repos on one build (bead yonk-2f8rn)

**An older run**: the [top of this page](#agent-pr-pairs-where-weave-or-mergiraf-merges-and-yonk-does-not)
has the newest totals. The sections above are older still. The run and its totals are in
[BENCHMARK.md](../BENCHMARK.md#2026-12-25-git-yonk-weave-and-mergiraf-on-all-19-agent-pr-repos-on-one-newer-commit-bead-yonk-2f8rn),
and the data is in `bench/runs/20261225T164533Z-agent-prs-19-repos/`.

Merging only the files git leaves conflicted, on all 19 repos, Yonk removes 166 of
493 (33.6%), weave 131 (26.5%) and Mergiraf 178 (36.1%). Of Yonk's 166, all read
by hand, 2 are false clean merges and 2 are unsure. The false clean merges are
vscode `613fe2ad5a63` (`agentService.ts` keeps a call to a method the other side
deleted) and litellm `ad95a9a7cd0a` (`vertex_ai.py` gives one class a field twice,
with different types). Yonk should have kept the conflict in both.

### The losses, on all 19 repos of the full bench

The full bench finished on all 19 repos (1,354 merges and pairs, none skipped;
[its totals](../BENCHMARK.md#the-full-bench-on-the-repos-that-finished)). There
Yonk adds 11 conflicts over git, weave 52 and Mergiraf 3, and Yonk catches 4
breaks that git merges clean. It also has one false clean merge that no column
of that run counts, because git merges the file clean too: litellm
`906ed3cad5cf`, `tests/e2e/proxy_client.py`, where both sides add the same
helpers and the merged file defines them twice. weave and Mergiraf are right to
conflict there. Yonk conflicts on it since
([the replay](../BENCHMARK.md#2026-12-30-the-open-wrong-clean-merges-replayed-on-main-cd3e0519)).

This table is why Yonk leaves files that a rival merges there; the columns are
those of the first table on this page. Only the results with a hand verdict are
counted in the last three, which is a part of weave's and Mergiraf's.

| Why Yonk leaves it | Files | weave merges | Mergiraf merges | Checked right | False clean | Unsure |
|---|--:|--:|--:|--:|--:|--:|
| same_entity_both_sides | 37 | 8 | 35 | 18 | 6 | 2 |
| toplevel_region | 14 | 8 | 13 | 10 | 6 | 0 |
| same_entity_both_sides / nested_insert | 7 | 7 | 2 | 7 | 2 | 0 |
| crossfile_kept | 5 | 1 | 4 | 3 | 2 | 0 |
| structured_clash / json_config | 5 | 3 | 2 | 3 | 1 | 0 |
| delete_vs_edit | 4 | 0 | 4 | 2 | 1 | 1 |
| parse_error | 3 | 2 | 1 | 1 | 1 | 0 |
| same_entity_both_sides / both_inserted | 3 | 3 | 0 | 2 | 0 | 0 |
| structured_clash / gha_pins | 2 | 0 | 2 | 1 | 0 | 0 |
| structured_clash / requirements | 1 | 1 | 0 | 1 | 0 | 0 |
| structured_clash / toml_config | 1 | 0 | 1 | 0 | 0 | 1 |
