# Quickstart: Yonk in 60 seconds

Install, watch the demo, then merge two agents' work on one file yourself.
Every command on this page runs in CI
(`crates/yonk/tests/readme_commands.rs`), and the transcript below is checked
against a real run.

## 1. Install (one line)

```bash
curl -fsSL https://raw.githubusercontent.com/kaiserarg/yonk/main/install.sh | sh
```

Homebrew, npm, uv, pipx, cargo-binstall and Windows are in the
[install table](../README.md#install). Until the first release, build from
source instead (a few minutes with a Rust toolchain):

```bash
cargo install --git https://github.com/kaiserarg/yonk yonk
```

## 2. Watch the demo

```bash
yonk demo
```

Eight scripted agent branches merge into `main` twice, offline: with plain
git, three of them stop on a conflict and one breaks the build silently; with
Yonk, none stops and the break is flagged.

## 3. Two agents, one file

Two agents, each in its own worktree, add a function to the end of the same
file. Git sees two edits to the same lines and stops; Yonk sees two new
functions and merges them. Paste this into a terminal, in an empty directory
(`yonk init` also prints a receipt of everything it set up, left out here):

```console
$ git init -q -b main shop && cd shop
$ yonk init
$ cat > cart.ts <<'EOF'
> export function total(items: Item[]): number {
>   return items.reduce((sum, i) => sum + i.price, 0);
> }
> EOF
$ git add . && git commit -qm "cart: total"
$ git worktree add -q -b agent-a ../agent-a
$ git worktree add -q -b agent-b ../agent-b
$ cat >> ../agent-a/cart.ts <<'EOF'
>
> export function addItem(cart: Cart, item: Item): void {
>   cart.items.push(item);
> }
> EOF
$ git -C ../agent-a commit -qam "agent A: addItem"
$ cat >> ../agent-b/cart.ts <<'EOF'
>
> export function discount(cart: Cart, pct: number): number {
>   return total(cart.items) * (1 - pct / 100);
> }
> EOF
$ git -C ../agent-b commit -qam "agent B: discount"
$ git merge -q agent-a
$ git merge agent-b -m "merge agent B"
Auto-merging cart.ts
Merge made by the 'ort' strategy.
 cart.ts | 4 ++++
 1 file changed, 4 insertions(+)
$ grep -c '^export function' cart.ts
3
$ yonk check
yonk check: clear, no semantic break found in 1 changed file
$ yonk stats
merges:             1
clean:              1
with conflicts:     0
merges saved:       1 (a line merge would have conflicted)
conflicts avoided:  1
```

Without `yonk init`, the second merge stops with a conflict in `cart.ts`
(the [README](../README.md#git-vs-yonk-in-one-file) shows the markers).

## 4. Use it in your repository

Inside any git repository:

```bash
yonk init --agent   # merge driver, merge-check hooks, and hooks, skill and MCP server for your agents
yonk bench          # replay your repo's past merges: how many conflicts Yonk would have removed
```

`yonk init --dry-run` shows the plan first, and `yonk init --undo` removes
everything again. Next: [how it works](HOW_IT_WORKS.md), the
[benchmark](BENCHMARK.md), and every command in [`CLI.md`](CLI.md).
