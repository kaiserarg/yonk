# Where weave and Mergiraf merge code that Yonk leaves conflicted

The 2026-12-14 head-to-head run (`docs/BENCHMARK.md`, bead yonk-slg.7.3)
left two gaps untriaged:

- **Agent PRs:** weave 0.7.1 removes 9 conflicts that Yonk leaves (11
  against Yonk's 2; the 2 Yonk removes, weave removes too). All 9 are in
  the stacked-PR squash merges of grafana and next.js.
- **Human merges:** Mergiraf 0.20.0 removes 70 code conflicts to Yonk's 40,
  so 30 more on net. By file, Mergiraf merges 45 code files that Yonk
  leaves conflicted, and Yonk merges 17 that Mergiraf leaves.

This page sorts each of those files into one bucket and asks whether Yonk
could take that bucket without risking a false clean merge (bead yonk-mkxc).
It changes no merge rule. The one code change is to `--why`, which called
the stacked-PR shape `delete_vs_edit` even though nothing in it was deleted.

## Method

The network was open, so nothing here comes from committed data alone:

- Agent PRs: the 5 conflicted entries (grafana #138976, #139233; next.js
  #102103, #102113, #102278) were replayed with
  `bench/runs/agent_prs_replay.py --corpus` on a corpus file that held only
  those 5. The synthetic shas therefore differ from the published run's,
  so the merges are named by PR here.
- Human merges: the 20 repos of `bench/repos.toml` were cloned at their
  pinned commits, and the newest 100 merges of each were taken, as
  `yonk bench --limit 100` takes them.
- For every code file git conflicts on (`git merge-tree`, stages 1 to 3, or
  2 and 3 when both sides added the file), each tool ran as git runs a merge
  driver, on the same three blobs: `yonk merge` (release build of main
  `33d2563c`), `weave-driver` 0.7.1 and `mergiraf merge --git` 0.20.0. Then
  `yonk why` (with this change) classified the file, and `yonk merge
  --conflict-style diff3` showed its blocks with the base.
- "Matches human" means the tool's result equals the merge commit's file,
  ignoring whitespace and blank lines.

This path reproduces the published numbers to within one file: code files
removed were Yonk 41 (published 40), weave 39 (39) and Mergiraf 69 (70). It
runs the driver without `yonk bench`'s cross-file step, which explains the
gap of one.

## Agent PRs: the 9 files weave merges and Yonk leaves

All 9 have the same shape. The PR is stacked on an earlier PR that has
since been squash-merged into the target branch. The recorded merge base is
older than both, so both sides "inserted" the earlier PR's lines at the
same place, and one side inserted more. Git's line merge (and Yonk's, inside
the entity) conflicts. With the conflict style git and Yonk use by default,
the lines both sides share are trimmed, so the shorter side shows up empty
and the block reads like a deletion. With `diff3`, every block has an empty
base, and one side's lines are a prefix or suffix of the other side's.
Weave takes the longer side.

| PR | File | Base | Yonk's block (diff3: ours / base / theirs lines) | weave vs human |
|---|---|---|---|---|
| grafana #138976 | `public/app/features/explore/Logs/AdaptiveLogsIncludeDroppedLogs.test.tsx` | none (add/add) | 0 / 0 / 8, theirs adds a table row | match |
| grafana #139233 | `public/app/features/explore/Logs/Logs.test.tsx` | yes | 37 / 0 / 51, theirs adds an `it.each` after ours' tests | match |
| next.js #102103 | `test/production/app-dir/switchyard-go/switchyard-go.test.ts` | none | 2 blocks, theirs adds 8 and 4 lines | match |
| next.js #102113 | `packages/next/src/server/lib/switchyard-route-table.ts` | yes | 2 blocks, theirs adds `dynamic` before ours' lines | match |
| next.js #102113 | `packages/next/src/server/switchyard/routing/decide_test.go` | yes | 1 / 0 / 4, theirs adds 3 table rows | match |
| next.js #102113 | `packages/next/src/server/switchyard/routing/testdata/decide.json` | none | whole file, theirs is ours plus entries | match |
| next.js #102278 | `packages/next/src/server/lib/switchyard-route-table.ts` | yes | 2 blocks, theirs adds `compress` after `maxHeaderBytes` | match |
| next.js #102278 | `packages/next/src/server/switchyard/routing/testdata/decide.json` | none | whole file, theirs is ours plus one entry | match |
| next.js #102278 | `test/production/app-dir/switchyard-go/next.config.ts` | none | 3 / 0 / 0, **ours** is the longer side | **differs** |

`yonk why` before this change: the 7 code files were `delete_vs_edit`
("one side deleted lines ... keep or drop them by hand"), which is wrong,
because nobody deleted anything relative to the base. The 2
`decide.json` files are `structured_clash json_config:line_merge`: a JSON
file both sides added has no base for the JSON merge.

**Why Yonk does not take the longer side.** In 8 of the 9, the longer side
is the PR, which carries the earlier PR plus its own work, and the longer
side is the right answer. In `next.config.ts`, the target branch (with
#102113 squashed in) has `compress: false` and a comment; #102278 removed
them again. With no base, removing lines and never adding them look the
same, so "keep the longer side" brings back a setting the PR deleted. Weave
does exactly that, which is its one differing result on the agent corpus.
The same rule on the human corpus (flask `daca74d93a0e`
`tests/test_basic.py`, below) also gives a result that differs from the
human's. A stale merge base can hide a deletion on either side, so the
rule cannot be proven safe from the three versions alone. It stays a
conflict. The fixture `tests/fixtures/stacked_pr_nested_insert_reverted_ts`
pins the `next.config.ts` case as one.

Yonk already takes the longer side one level up: when both sides add the
same member (an interface field, a function) and one side adds another,
the entity match settles the shared member and the extra one merges as an
addition. It does not do this for lines inside one entity's body (an object
literal, a test table, a `describe` body).

### Fixed here: `--why` names the shape

`yonk why` and `yonk bench --why` re-merge, read-only, a file whose blocks
all look like `delete_vs_edit`, this time with the base shown (diff3, the
diff and merge level `yonk merge` uses as git's driver). When every block
then has an empty base, the file is `same_entity_both_sides`:

- detail `nested_insert` when, in every block, one side's lines start or
  end the other side's. The next step says: both sides inserted the same
  lines and one side inserted more (often a PR stacked on one already
  merged), so keep the longer side unless the shorter one dropped lines on
  purpose.
- detail `both_inserted` otherwise (grafana `Logs.tsx` in both PRs).

On the 5 PRs, all 7 code files above now come out `nested_insert`. The two
real deletions in those merges (grafana #139233 `InfiniteScroll.test.tsx`,
next.js #102113 `table.go`, both of which Yonk merges cleanly in its own run)
stay `delete_vs_edit`. Tests: `nested_insertions_are_not_delete_vs_edit`
and `insert_only_tells_insertions_from_deletions` in
`crates/yonk/src/bench/why.rs`, and `next_steps_name_a_command_or_say_by_hand`
in `crates/yonk/src/why_cmd.rs`.

Expect `delete_vs_edit` counts in the next `--why` run to drop by however
many of the 51 files on the human corpus were in fact nested insertions.

## Human merges: the 45 code files Mergiraf merges and Yonk leaves

| Bucket | Files | Mergiraf matches human | Differs | Of which confirmed false clean | Fix in Yonk? |
|---|--:|--:|--:|--:|---|
| A. Both sides insert at the same place | 8 | 4 | 4 | 2 | no |
| B. Delete vs whitespace-only edit | 3 | 3 | 0 | 0 | **yes, 2 of 3** |
| C1. Edits inside one entity, different statements or tokens | 21 | 14 | 7 | 2 | partly (existing beads) |
| C2. Edits in top-level code (imports, statements) | 11 | 5 | 6 | 1 | partly |
| D. Whitespace-only change next to a deleted blank line | 1 | 0 | 1 | 0 | yes (small, cause open) |
| E. A version does not parse | 1 | 1 | 0 | 0 | no |
| **Total** | **45** | **27** | **18** | **5** | |

All 5 of Mergiraf's confirmed false clean merges (from the published run)
are in this list. 18 of the 45 differ from the human file, so Mergiraf's
lead on code is 27 files that match the human merge, not 45. By repo:
express 23, nest 10, Chart.js 2, ipython 2, flask 2, prometheus 2,
socket.io 2, pytest 1, typeorm 1.

**A. Both sides insert at the same place (8).** Mergiraf puts both
insertions in, one after the other. That is right for 4 express files: the
`examples/*/index.js` that get both an error handler and an
`if (!module.parent)` guard, and `test/res.format.js`. It is wrong for the
other 4. In ipython `823034c41433` `tests/test_completer.py` and prometheus
`f6beddd492fd` `promql/engine_test.go`, both sides add a test of the same
name, so the result defines it twice (the confirmed false cleans). In
express `6ac6305b533d` `test/app.options.js`, both add a variant of the same
test. In flask `daca74d93a0e` `tests/test_basic.py`, a nested insertion
(`from flask.globals import request_ctx`) is kept where the human moved to
`app_ctx`. This is the agent-PR shape seen from the other side, and it
needs a person.

**B. Delete vs whitespace-only edit (3, all match).** express
`db4448dda88f` `examples/big-view/index.js` and
`examples/expose-data-to-client/index.js`: theirs deletes the file's last
statement (`console.log(...)`). Ours changed only that line's missing final
newline. Yonk sees a delete-vs-edit on the statement and conflicts. An edit
that only adds or drops the final newline means nothing, so the deletion
can win. This is small and fixable (see Follow-ups). express
`f34944c539f3` `lib/request.js` is a real delete (ours drops the
`protocol` getter, and theirs edits it); Mergiraf happens to match the human.

**C1. Edits inside one entity (21).** This is the `same_entity_both_sides`
bucket that `docs/bench/SAME_ENTITY.md` already sampled: statements or
tokens of one function body that a line merge cannot separate. 7 of the 21
differ from the human, 2 of them false cleans (express `c319fe260ade`
`lib/application.js`, nest `5d1b19bca65c` `client-redis.spec.ts`). The
mergeable ones are the `disjoint_statements` and `compatible_same_statement`
classes there, whose fixtures and follow-ups already exist. No new bucket.

**C2. Top-level code (11).** Imports and top-level statements, mostly
nest `5d1b19bca65c` (a vitest/ESM migration merged with feature work) and
express `lib/request.js`. 6 of the 11 differ from the human, and nest
`server-redis.spec.ts` is a false clean. Like C1, this is mostly real
conflict. The part a finer merge could take is the same disjoint-statements
shape at top level.

**D. Whitespace only (1).** Chart.js `924a5d0abcc6` `src/core/core.legend.js`
(row 1 of `SAME_ENTITY.md`). At the block, base has a line of tabs and then
an empty line. Ours deletes the empty line. Theirs turns the tab line into
an empty line, which changes whitespace only. `merge/whitespace.rs` should
undo theirs' change and merge cleanly, and it does on a small copy of this
shape, but not in this file. Cause (bead yonk-o9vv): in the file, the diff
of theirs matches its empty line to base's empty line, so theirs *deletes
the tab line* instead of re-spacing it, and that deletion sits next to
ours' deletion of the empty line. A deletion is not a whitespace-only hunk,
so nothing was undone. `merge/whitespace.rs` now slides such a deletion
over base lines with the same keys (here onto ours' deletion) and merges
again; the file merges, and the result differs from the human's only in
lines the human edited outside the conflict, as Mergiraf's does.

**E. Parse error (1).** express `db4448dda88f`
`examples/cookie-sessions/index.js`: a version does not parse, so Yonk
falls back to a line merge.

Yonk's 17 code files the other way (merged by Yonk, left by Mergiraf) are
not triaged here.

## Follow-ups

- Delete vs final-newline-only edit: let the deletion win when the other
  side's only change to the deleted unit is its final newline (bucket B,
  express `db4448dda88f` `examples/big-view/index.js` and
  `examples/expose-data-to-client/index.js`).
- Done (yonk-o9vv): Chart.js `924a5d0abcc6` `src/core/core.legend.js`
  (bucket D) merges; see bucket D for the cause.
- Decide whether `nested_insert` inside an entity may merge when the base
  is a real ancestor of a deletion-free history. The evidence so far is
  8 of 9 right and 1 that brings back a deletion (`next.config.ts`), plus
  flask `daca74d93a0e`. A design note, not code: the merge driver cannot
  see history, so this probably belongs in a restack step (`yonk restack`
  or rebasing the stacked PR onto the squash commit before it merges), not
  in the driver. Decided in `STACKED_PR_RESTACK.md` (bead yonk-8d1p):
  restack over the squashed parent's tip; no longest-side rule.
- JSON add/add (`decide.json`): a structured JSON merge with no base could
  treat the file as inserted on both sides and merge keys that only one side
  has. That is the same stale-base question as the previous item, so it
  waits for that decision.
