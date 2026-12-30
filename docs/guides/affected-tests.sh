#!/usr/bin/env bash
# The commands of docs/guides/affected-tests.md, on a small Go repository that
# this script creates: replay past changes, learn mode, then skipping.
#
# Usage:  bash docs/guides/affected-tests.sh [WORKDIR]
#
# WORKDIR (default: a new temp directory) must not exist or be empty. The
# script needs `git`, `go` and `yonk` on PATH (set YONK to use another binary).
# It writes inside WORKDIR, and to Go's own build cache.

set -euo pipefail

YONK="${YONK:-yonk}"
WORK="${1:-$(mktemp -d "${TMPDIR:-/tmp}/yonk-affected-tests.XXXXXX")}"

for tool in git go "$YONK"; do
  command -v "$tool" >/dev/null || { echo "$tool is not on PATH" >&2; exit 1; }
done
mkdir -p "$WORK"
if [ -n "$(ls -A "$WORK")" ]; then
  echo "$WORK is not empty" >&2
  exit 1
fi
WORK="$(cd "$WORK" && pwd)"

g() { git -c user.name="Yonk demo" -c user.email="demo@example.invalid" "$@"; }
step() { printf '\n== %s\n' "$*"; }
commit() { g add -A && g commit -q -m "$1"; }

step "A small repository with some history"
g init -q --bare -b main "$WORK/origin.git"
g init -q -b main "$WORK/app"
cd "$WORK/app"
g remote add origin "$WORK/origin.git"
mkdir tax cart greet
printf 'module shop\n\ngo 1.21\n' > go.mod
cat > tax/tax.go <<'GO'
package tax

func WithTax(cents int) int { return cents * 2 }
GO
cat > cart/cart.go <<'GO'
package cart

import "shop/tax"

func Total(cents int) int { return tax.WithTax(cents) }
GO
cat > cart/cart_test.go <<'GO'
package cart

import "testing"

func TestTotal(t *testing.T) {
	if Total(3) != 6 {
		t.Fatal(Total(3))
	}
}
GO
cat > greet/greet.go <<'GO'
package greet

func Greet(name string) string { return "hi " + name }
GO
cat > greet/greet_test.go <<'GO'
package greet

import "testing"

func TestGreet(t *testing.T) {
	if Greet("a") != "hi a" {
		t.Fatal(Greet("a"))
	}
}
GO
commit "shop: cart, tax and greetings"
printf 'package greet\n\nfunc Greet(name string) string { return "hi " + name + "" }\n' > greet/greet.go
commit "greet: touch the greeting"
printf 'package cart\n\nimport "shop/tax"\n\nfunc Total(cents int) int { return tax.WithTax(cents + 0) }\n' > cart/cart.go
commit "cart: touch the total"
echo "# shop" > README.md
commit "docs: add a readme"
g -c push.negotiate=false push -q origin main
g fetch -q origin

step "1. Replay past changes"
"$YONK" verify --history 3
"$YONK" verify --history 3 --run-skipped

step "A change to try: WithTax"
g switch -q -c change
printf 'package tax\n\nfunc WithTax(cents int) int { return cents + cents }\n' > tax/tax.go

step "2. Learn mode: run every test, and compare"
"$YONK" verify --base origin/main --learn --report ../yonk-learn.json

step "3. Select mode"
"$YONK" verify --base origin/main --list
"$YONK" verify --base origin/main --why cart/cart_test.go
"$YONK" verify --base origin/main --why greet/greet_test.go
"$YONK" verify --base origin/main
