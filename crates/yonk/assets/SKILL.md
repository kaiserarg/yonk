---
name: yonk
description: Use when merging, rebasing, resolving conflicts, landing a branch, or taking over another agent's work in a repository that uses Yonk (merge=yonk in .gitattributes).
---

# Merge and coordinate with Yonk

**At the start of a session**, run `yonk orient` unless the session-start hook
already supplied the brief. Check the branch, changed functions, live claims
and open conflicts.

## Before taking over another agent's work

- Run `yonk who` to see who owns the affected files and symbols. Set
  `YONK_AGENT` to a stable task ID across shells.
- Claim the smallest target with `yonk claim src/api.ts::handleLogin --ttl 2h`.
  If it exits with code 4, nothing was claimed. Read the overlap, then narrow
  the target, work elsewhere or wait for release.
- Once your work lands or you abandon it, run `yonk claim --release` to drop
  all your claims. The claim tools are also available through `yonk mcp`.

## Resolve conflicts and check the result

1. Before merging or rebasing, verify the driver with
   `git config --get merge.yonk.driver`. If unset, run `yonk setup`.
2. For each conflict, compare both edits with the base. Preserve the intent
   of each change, remove the markers, test the affected behavior and stage
   the resolved files. Continue the merge or rebase.
3. Run `yonk check` after merging. Before landing a branch, preview the
   committed changes with `yonk check --base origin/main --head HEAD`,
   substituting the actual target branch. Exit code 2 means findings.
   Fix broken references and duplicate definitions before pushing.
   The GitHub Action `kaiserarg/yonk/action` reports findings on pull requests.

Every command and flag, worked examples and overlap handling: [reference.md](reference.md).
