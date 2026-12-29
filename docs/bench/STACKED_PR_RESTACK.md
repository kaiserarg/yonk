# Stacked-PR nested insertions: restack, not a longest-side rule

Bead yonk-8d1p. This note decides where the `nested_insert` shape from
`docs/bench/STACKED_PRS_AND_MERGIRAF.md` (bead yonk-mkxc) gets handled. It
changes no merge rule and no code.

## The question

All 9 agent-PR code files that weave 0.7.1 merges and Yonk leaves come from
5 PRs stacked on an earlier PR that was squash-merged first (grafana
#138976, #139233; next.js #102103, #102113, #102278). The recorded merge
base is older than both PRs, so both sides "inserted" the earlier PR's
lines at the same place, and one side inserted more. Seen with `diff3`,
every block has an empty base, and one side's lines start or end the
other's. `yonk why` names it `same_entity_both_sides` / `nested_insert`.

There are two places to resolve it:

1. **A longest-side rule in the merge driver.** When every block of a
   file is a nested insertion, keep the longer side. This is what weave
   does.
2. **A restack step before the merge.** Find the stacked parent's real tip
   and use it as the merge base. That is the same thing as rebasing the
   stacked PR onto the squash commit. Then the driver gets a true base and
   nothing in the file is a nested insertion.

## Why the driver cannot do it

The merge driver sees three blobs and a path (`%O %A %B %L %P`). On the
three blobs alone, "the shorter side never added these lines" and "the
shorter side added them and then deleted them" look the same. Both have an
empty base, and the longer side is a superset.

**The counterexample: next.js #102278, `test/production/app-dir/switchyard-go/next.config.ts`**
(fixture `tests/fixtures/stacked_pr_nested_insert_reverted_ts`).

- Base (`805b7535`): the file does not exist.
- Ours, the target branch with #102113 squashed in (`5f3076cc`), has
  `compress: false` and a two-line comment above it.
- Theirs, the PR head (`8c153283`), has neither.
- The human squash result (`2d316fa3`) is theirs. #102278 is the slice
  that makes Switchyard compress responses, so it removed the
  `compress: false` workaround on purpose.

Every line of theirs is in ours, so "keep the longer side" merges cleanly
to ours. That silently brings back a setting the PR removed, so the test
app still runs with compression off. This is a false clean merge, the
worst bug Yonk can have. Weave produces it. It is weave's only result on
the agent corpus that differs from the human's.

In the other 8 files the longer side is right. A rule that is right 8
times out of 9 and silently wrong the ninth time does not belong in the
driver. Yonk's rule is that a false clean merge is worse than any number of
conflicts. The human corpus shows the same thing from the other side: in
flask `daca74d93a0e` `tests/test_basic.py`, keeping both nested insertions
keeps an import the human dropped.

The driver could, in principle, shell out to git and dig through history.
But it is not told which commits are being merged: `MERGE_HEAD` exists for
`git merge`, but not for `git merge-tree`, a rebase or a cherry-pick. It
runs thousands of times a day, so a history walk per file would also cost
too much. The information lives one level up, where the commits are known.

## Why a restack step can

A stacked PR's branch history still contains the parent PR's tip. Merged
with that tip as the base, the parent's lines are in the base, so they are
neither inserted nor deleted. A deletion shows up as a deletion.

All 5 PRs were checked this way. The parent tips and trees were fetched
from the upstream repos with git, and `git merge-tree --write-tree
--merge-base=<parent tip> <target> <PR head>` was run on each. This is
git's own line merge. No Yonk driver was involved, and none was needed:

| PR | Parent PR (squash on target) | Parent tip used as base | Merge with the recorded base | Merge with the parent tip | Tree equals the human squash commit |
|---|---|---|---|---|---|
| grafana #138976 | #138967 (`bc2ea7e4`) | `25c4e73` | conflict | clean | yes (`df668343`) |
| grafana #139233 | #138976 (`df668343`) | `c6af01be` | conflict | clean | yes (`f25f78ec`) |
| next.js #102103 | #102102 (`14f9d974`) | `2f678d6d` | conflict | clean | yes (`8e95d01c`) |
| next.js #102113 | #102103 (`8e95d01c`) | `f22cad8f` | conflict | clean | yes (`5f3076cc`) |
| next.js #102278 | #102113 (`5f3076cc`) | `3a5a1cdd` | conflict | clean | yes (`2d316fa3`) |

The whole tree of each merge, not just the 9 files, is byte-identical to
what the humans merged. That includes `next.config.ts`, where the base now
has `compress: false` and theirs deletes it, a plain one-sided deletion. It
also covers the two `decide.json` add/add files, which need no JSON
merge once they have a base.

### Finding the parent tip with git alone

No forge API is needed. Call a commit `P` on the PR branch **absorbed** by
the target `T` when merging `P` into `T` over the recorded base changes
nothing: `git merge-tree --write-tree --merge-base=<base> T P` gives
exactly `T`'s tree. Every change `P` made is already in `T`, which is what
a squash merge of `P` leaves behind.

Walk the commits in `<base>..<PR head>`, newest first (`git rev-list
--topo-order`), and take the first one that is absorbed. It is the parent
tip. On the 5 PRs, the walk finds exactly the tips in the table: next.js
#102278 at the 2nd commit (`3a5a1cdd`, past the merge commit that pulled it
in), and grafana #138976 at `25c4e73`, the last commit of #138967's linear
history. That was confirmed separately: it is the commit whose
`AdaptiveLogsIncludeDroppedLogs.tsx` and `.test.tsx` blobs equal the squash
commit's. The PR heads themselves are not absorbed (checked for next.js
#102278 and grafana #139233), so the walk does not run past the PR's own
work.

The test is safe in the direction that matters. If the target has changed
any of the parent's lines since the squash (a revert, a follow-up fix),
`P` is no longer absorbed and the walk falls back to an older commit or to
the recorded base. In the worst case, the merge is the same conflict as
today. An absorbed `P` is a true common ancestor in content: the target is
`P` plus other changes, and the PR is `P` plus its own. Merging over it is
what git would do if the squash had been a real merge.

### How it should replay

`yonk restack` today rebases each branch with `git rebase --merge --onto
<new base> <upstream>`. The bottom branch's upstream is `--onto` itself. So
`yonk restack B --onto main`, when B's parent was squashed into `main`,
replays every commit in `main..B`, including all of the parent's own
commits. Their patch-ids do not match the squash commit, so git does not
skip them, and each one can conflict against a later state of the same
lines. `yonk restack A B` works only if A's local branch is still at its
pre-squash tip and every A commit replays cleanly onto the squash.

There are two ways to fix this:

- Rebase B with the parent tip as upstream: `git rebase --onto <squash>
  <parent tip> B`. This replays only B's own commits. But a rebase without
  `--rebase-merges` drops merge commits. Both next.js chains pulled each
  new parent tip in with a "Merge previous slice" commit. Dropping those
  throws away their resolutions, and B's earlier commits then replay
  against parent code that has since changed. This was not measured here.
- Make one 3-way merge of the branch's net change over the parent tip, as
  in the table above, and commit it on top of the squash commit. This is
  what was measured, and it was clean on all 5.

The second one matches what a squash merge on the forge does anyway (the
PR lands as one commit), and it was measured. Prefer it, and keep the
per-commit rebase for stacks whose parent was merged with a real merge
commit, where `restack` already works.

## Decision

1. **The merge driver gets no longest-side rule.** A nested insertion
   inside one entity, with an empty base, stays a conflict. The fixture
   `stacked_pr_nested_insert_reverted_ts` keeps pinning that. This applies
   to JSON add/add too: no base-less structured merge that keeps keys only
   one side has.
   The sibling `stacked_pr_restacked_deletion_ts` pins the clean deletion
   when the same file is restacked over #102113's tip.
2. **Stacked PRs are fixed one level up, where history is known.** Yonk
   finds the absorbed parent tip (above) and merges over it. A restack, a
   sync and a land all go through that. The result still runs `yonk check`,
   and a conflict or a check failure leaves the branch untouched, as
   `restack` and `sync-pr` already do.
3. **The driver keeps its part.** It explains the conflict. `nested_insert`
   in `yonk why` should name the restack command as the fix, not "keep the
   longer side".
4. **Benchmarks report both numbers.** The agent-PR replay should report
   the recorded-base result (what the forge's merge sees today) and the
   restacked result side by side. A restack is a workflow Yonk ships, not a
   different merge rule. On the 5 PRs, the restacked count is 0 conflicted
   files, against weave's 1 wrong merge.
   Measured with the Yonk driver on 2026-12-23: 25 conflicted files over the
   recorded base, 0 restacked, and all 5 trees equal the human squash commit
   ([BENCHMARK.md](../BENCHMARK.md#2026-12-23-agent-prs-restacked-over-the-absorbed-parent-tip-bead-yonk-luig)).

## Follow-ups

- [P2] `yonk restack`: detect a squash-merged parent (the absorbed-tip walk
  over `<merge base>..<branch>`) and restack with one 3-way merge over that
  tip onto `--onto`, instead of replaying the parent's commits. Tests: a
  fixture repo with a squash-merged parent, one where the target changed
  the parent's lines after the squash (must fall back to the recorded base
  and conflict), and the `next.config.ts` deletion merging as a deletion.
- [P2] `yonk sync-pr` and `yonk land` (sync): use the same absorbed-tip
  base when the base branch contains a squash of the PR's parent, so the CI
  job keeps stacked agent PRs mergeable after the parent lands.
- [P3] `yonk why` / `bench --why`: for `nested_insert`, check whether an
  absorbed parent tip exists. If it does, make the next step the restack
  command. If not, say the shorter side may have deleted lines and leave
  it to a person. Drop the advice to keep the longer side.
- [P3] Done (yonk-e2sm, yonk-luig). The agent-PR replay
  (`bench/runs/agent_prs_replay.py --yonk`) has a restacked column (merge
  over the absorbed parent tip, with the Yonk driver), published next to the
  recorded-base numbers in
  [BENCHMARK.md](../BENCHMARK.md#2026-12-23-agent-prs-restacked-over-the-absorbed-parent-tip-bead-yonk-luig).
- [P3] Done in `stacked_pr_restacked_deletion_ts` (yonk-zcu5). With
  #102113's tip as base, `next.config.ts` merges cleanly to theirs
  because only the PR deleted the setting and its comment.
