# Yonk command and coordination reference

[Yonk](https://github.com/kaiserarg/yonk) is a semantic merge driver: it merges
function by function, so two agents editing different functions in one file do
not conflict. Claims are a local board that tells other agents what you are
about to edit, so you can avoid editing the same function at the same time.

## Steps

1. **Check the merge driver once per checkout.** If
   `git config --get merge.yonk.driver` prints nothing, run `yonk setup`.
2. **Set a stable agent id.** Export `YONK_AGENT` (for example your task or
   branch name) so your claims survive across shells, or run
   `yonk claim --agent <id> ...` each time. Without either, the worktree path
   is used.
3. **Look before you edit.** Run `yonk who` to list live claims, or
   `yonk who src/api.ts` (or `yonk who src/api.ts::handleLogin`) for one file
   or symbol. Use `yonk who --json` when you want to parse the result.
4. **Claim what you will change**, as narrowly as you can:
   ```bash
   yonk claim src/api.ts::handleLogin        # one function, class or method
   yonk claim src/api.ts src/db.ts::connect  # several targets at once
   yonk claim src/big_refactor.ts --ttl 4h   # whole file, longer lease
   ```
   A claim lives for 2 hours by default; change it with `yonk claim --ttl 30m`
   (or `1d`). Claim again to renew it if your work runs longer.
5. **Release when done**, once your change is merged or abandoned:
   `yonk claim --release` drops all of your claims, and
   `yonk claim --release src/api.ts::handleLogin` drops just that one.

## When another agent holds a claim

`yonk claim` exits with code 4 and prints `overlap:` lines naming the other
agent, its branch and when its claim expires. Nothing is claimed. Then:

- Prefer other work: a different function, file or task.
- If you must touch the same code, narrow your claim to a symbol that does not
  overlap, or wait for the claim to expire or be released (check with `yonk who`).
- Do not run `yonk claim --force` unless a person tells you to; it claims
  anyway and you will likely produce a real conflict.

**At the start of a session**, run `yonk orient` instead of `git status`,
`git log` and `git diff --stat`: branch, ahead/behind, changed functions,
other agents' claims on them, open conflict packets and the last 5 commits,
in about 150 tokens. If a session-start hook already put that brief in your
context, you do not need to run it again.

Conflicts that Yonk still leaves in a file are real: two edits to the same
function. Resolve them by reading both sides, never by keeping both blindly.

**After a merge, and before you open a pull request**, run `yonk check`. It
looks at the merge in progress (else `HEAD`) and flags what a clean merge can
still break: a reference to a symbol the other side renamed or deleted, or a
definition both sides added. To check a branch against its target without
merging, run `yonk check --base origin/main --head HEAD` (it merges the
committed head onto the base in memory). Exit code 2 means a finding: fix it
before you push. The GitHub Action `kaiserarg/yonk/action` runs the same check
on every pull request and posts the findings as annotations.

**After you queue a pull request** with `yonk queue enqueue --pr N`, run
`yonk queue wait --pr N` (add `--remote origin` to both if the queue lives on
the remote). It ends when the PR has landed (exit 0) or left the queue without
landing (exit 1, with the reason). On exit 1, fix what it says, push, then
enqueue and wait again. `--timeout <secs>` exits 3 if the PR is still queued.

The same claim and who tools are exposed over MCP: run `yonk mcp` (stdio).

## Command reference

<!-- yonk:commands:begin -->
<!-- yonk:commands:end -->
