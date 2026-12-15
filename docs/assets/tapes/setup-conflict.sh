# Sourced (hidden) by conflict-fix.tape: two agent branches that both rewrote
# applyCoupon() in src/cart.ts and each added a different new function.
set -e
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
root="${TMPDIR:-/tmp}/yonk-tape-conflict"
rm -rf "$root"
mkdir -p "$root"
git init -q -b main "$root/app"
cd "$root/app"
git config user.name "Yonk Demo"
git config user.email demo@example.invalid
git config advice.mergeConflict false 2>/dev/null || true
mkdir src
cat > src/cart.ts <<'TS'
export function total(items: Item[]): number {
  return items.reduce((sum, i) => sum + i.price * i.qty, 0);
}

export function applyCoupon(total: number, code: string): number {
  return code === "SAVE10" ? total * 0.9 : total;
}
TS
yonk setup >/dev/null
git add -A
git commit -qm "cart"
git checkout -qb agent-b
sed -i.bak 's/total \* 0\.9/Math.max(0, total - 10)/' src/cart.ts && rm src/cart.ts.bak
cat >> src/cart.ts <<'TS'

export function clearCart(): Item[] {
  return [];
}
TS
git commit -qam "agent-b: flat \$10 coupon, clearCart()"
git checkout -q main
git checkout -qb agent-a
sed -i.bak 's/total \* 0\.9/total * 0.85/' src/cart.ts && rm src/cart.ts.bak
cat >> src/cart.ts <<'TS'

export function removeItem(items: Item[], id: string): Item[] {
  return items.filter((i) => i.id !== id);
}
TS
git commit -qam "agent-a: 15% coupon, removeItem()"
set +e
