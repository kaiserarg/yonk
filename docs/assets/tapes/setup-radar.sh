# Sourced (hidden) by radar-hook.tape: a repo adopted with `yonk init --agent`
# and two agent worktrees. agent-a is mid-edit on `total()` in src/cart.ts
# (uncommitted); the visible part of the tape plays agent-b, a Claude Code
# session about to edit the same file.
set -e
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
root="${TMPDIR:-/tmp}/yonk-tape-radar"
rm -rf "$root"
mkdir -p "$root"
git init -q -b main "$root/app"
cd "$root/app"
git config user.name "Yonk Demo"
git config user.email demo@example.invalid
mkdir src
cat > src/cart.ts <<'TS'
export function total(items: Item[]): number {
  return items.reduce((sum, i) => sum + i.price * i.qty, 0);
}

export function applyCoupon(total: number, code: string): number {
  return code === "SAVE10" ? total * 0.9 : total;
}
TS
git add -A
git commit -qm "cart"
yonk init --agent --harness claude-code >/dev/null
git add -A
git commit -qm "adopt yonk"
git worktree add -q -b agent-a ../agent-a
git worktree add -q -b agent-b ../agent-b
cat > ../agent-a/src/cart.ts <<'TS'
export function total(items: Item[]): number {
  const subtotal = items.reduce((sum, i) => sum + i.price * i.qty, 0);
  return Math.round(subtotal * 100) / 100;
}

export function applyCoupon(total: number, code: string): number {
  return code === "SAVE10" ? total * 0.9 : total;
}
TS
cd ../agent-b
# The PreToolUse payload Claude Code sends before an Edit of src/cart.ts.
printf '{"session_id":"demo","cwd":"%s","tool_name":"Edit","tool_input":{"file_path":"src/cart.ts","old_string":"return items.reduce","new_string":"return items.reduce"}}\n' \
  "$PWD" > "$root/edit.json"
set +e
