#!/usr/bin/env bash
# Four "agents" in four git worktrees, merged back with Yonk and with plain git.
#
# This runs the non-agent steps of docs/guides/parallel-agents.md end to end:
# the agents' edits are scripted, so you can see the result in a few seconds
# without starting any coding agent.
#
# Usage:  bash docs/guides/parallel-agents.sh [WORKDIR]
#
# WORKDIR (default: a new temp directory) must not exist or be empty. The
# script needs `git` and `yonk` on PATH (set YONK to use another binary).
# It writes only inside WORKDIR: `yonk setup` runs without --global, so your
# own git config is never touched.
#
# Exit status: 0 when every merge is clean with Yonk and plain git conflicts,
# 1 otherwise. The last line is the verdict:
#   RESULT yonk=clean plain-git=conflict

set -euo pipefail

YONK="${YONK:-yonk}"
WORK="${1:-$(mktemp -d "${TMPDIR:-/tmp}/yonk-parallel-agents.XXXXXX")}"
AGENTS=(tax discount shipping total)

command -v git >/dev/null || { echo "git is not on PATH" >&2; exit 1; }
command -v "$YONK" >/dev/null || { echo "yonk is not on PATH (install it, or set YONK=/path/to/yonk)" >&2; exit 1; }
mkdir -p "$WORK"
if [ -n "$(ls -A "$WORK")" ]; then
  echo "$WORK is not empty" >&2
  exit 1
fi
WORK="$(cd "$WORK" && pwd)"

# Commits made by the script carry a fixed identity, so it also runs where
# git has no user.name / user.email configured.
g() { git -c user.name="Yonk demo" -c user.email="demo@example.invalid" "$@"; }
step() { printf '\n== %s\n' "$*"; }

step "1. A repository with one shared file"
g init -q -b main "$WORK/app"
cd "$WORK/app"
mkdir -p src
cat > src/cart.ts <<'TS'
export interface Item {
  price: number;
  qty: number;
}

export function subtotal(items: Item[]): number {
  return items.reduce((sum, i) => sum + i.price * i.qty, 0);
}
TS
g add -A
g commit -q -m "cart: subtotal"
echo "created $WORK/app with src/cart.ts"

step "2. Install Yonk as the merge driver"
"$YONK" setup >/dev/null
echo "merge.yonk.driver = $(git config merge.yonk.driver)"
echo ".gitattributes routes $(grep -c 'merge=yonk' .gitattributes) file patterns (*.ts, *.py, *.go, ...) to it"
g add .gitattributes
g commit -q -m "chore: merge with Yonk"

step "3. Four worktrees, one per agent"
for a in "${AGENTS[@]}"; do
  g worktree add -q "$WORK/agent-$a" -b "agent/$a"
  echo "worktree $WORK/agent-$a on branch agent/$a"
done

step "4. Each agent claims the function it is about to write"
for a in "${AGENTS[@]}"; do
  (cd "$WORK/agent-$a" && YONK_AGENT="agent-$a" "$YONK" claim "src/cart.ts::$a")
done
"$YONK" who

step "5. Each agent adds its function at the end of src/cart.ts (scripted)"
body_tax='return Math.round(subtotal(items) * rate * 100) / 100;'
body_discount='return code === "TEN" ? subtotal(items) * 0.1 : 0;'
body_shipping='return subtotal(items) >= 50 ? 0 : 4.99;'
body_total='return subtotal(items) + 4.99;'
for a in "${AGENTS[@]}"; do
  case "$a" in
    tax) sig='tax(items: Item[], rate: number): number'; body="$body_tax" ;;
    discount) sig='discount(items: Item[], code: string): number'; body="$body_discount" ;;
    shipping) sig='shipping(items: Item[]): number'; body="$body_shipping" ;;
    total) sig='total(items: Item[]): number'; body="$body_total" ;;
  esac
  (
    cd "$WORK/agent-$a"
    printf '\nexport function %s {\n  %s\n}\n' "$sig" "$body" >> src/cart.ts
    g commit -q -am "feat(cart): $a"
    YONK_AGENT="agent-$a" "$YONK" claim --release
  )
  echo "agent-$a committed function $a on agent/$a"
done

step "6. Plain git: merge the four branches in a clone without Yonk"
# A clone does not copy .git/config, so the yonk driver is not registered
# there and git falls back to its own line-based merge.
g clone -q "$WORK/app" "$WORK/plain"
plain_conflicts=0
for a in "${AGENTS[@]}"; do
  if (cd "$WORK/plain" && g merge -q --no-edit "origin/agent/$a" >/dev/null 2>&1); then
    echo "plain git: agent/$a merged cleanly"
  else
    echo "plain git: agent/$a CONFLICTS in $(cd "$WORK/plain" && git diff --name-only --diff-filter=U | tr '\n' ' ')"
    plain_conflicts=$((plain_conflicts + 1))
    (cd "$WORK/plain" && git merge --abort)
  fi
done

step "7. Yonk: merge the four branches into main"
yonk_conflicts=0
for a in "${AGENTS[@]}"; do
  if g merge -q --no-edit "agent/$a" >/dev/null 2>&1; then
    echo "yonk: agent/$a merged cleanly"
  else
    echo "yonk: agent/$a CONFLICTS"
    yonk_conflicts=$((yonk_conflicts + 1))
    break
  fi
done

step "8. Result"
echo "src/cart.ts on main now defines:"
grep -o 'export function [a-z]*' src/cart.ts | sed 's/^export function /  /'
echo "plain git: $plain_conflicts of ${#AGENTS[@]} merges conflicted"
echo "yonk:      $yonk_conflicts of ${#AGENTS[@]} merges conflicted"

ok=1
[ "$yonk_conflicts" -eq 0 ] || ok=0
[ "$plain_conflicts" -gt 0 ] || ok=0
for a in "${AGENTS[@]}"; do
  grep -q "export function $a(" src/cart.ts || ok=0
done
[ -z "$(git status --porcelain)" ] || ok=0

yonk_word=clean; [ "$yonk_conflicts" -eq 0 ] || yonk_word=conflict
plain_word=clean; [ "$plain_conflicts" -eq 0 ] || plain_word=conflict
echo "RESULT yonk=$yonk_word plain-git=$plain_word"
[ "$ok" -eq 1 ]
