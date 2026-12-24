#!/usr/bin/env bash
# A merge queue on a local "remote": pull requests land, one is sent back, one
# is flaky, main breaks and is repaired, and one leaves the queue.
#
# This runs the `yonk queue` commands of docs/guides/merge-queue.md end to end
# without GitHub: a bare repository stands in for it, and the pull requests are
# branches pushed to refs/pull/<number>/head, where GitHub keeps them.
#
# Usage:  bash docs/guides/merge-queue.sh [WORKDIR]
#
# WORKDIR (default: a new temp directory) must not exist or be empty. The
# script needs `git` 2.38 or later and `yonk` on PATH (set YONK to use another
# binary). It writes only inside WORKDIR and uses no network.
#
# Exit status: 0 when every step ends as the guide says, 1 otherwise. The last
# line is then:
#   RESULT landed=1,2,3,4,5,6 left=7

set -euo pipefail

YONK="${YONK:-yonk}"
WORK="${1:-$(mktemp -d "${TMPDIR:-/tmp}/yonk-merge-queue.XXXXXX")}"

command -v git >/dev/null || { echo "git is not on PATH" >&2; exit 1; }
command -v "$YONK" >/dev/null || { echo "yonk is not on PATH (install it, or set YONK=/path/to/yonk)" >&2; exit 1; }
mkdir -p "$WORK"
if [ -n "$(ls -A "$WORK")" ]; then
  echo "$WORK is not empty" >&2
  exit 1
fi
WORK="$(cd "$WORK" && pwd)"

g() { git -c user.name="Yonk demo" -c user.email="demo@example.invalid" "$@"; }
step() { printf '\n== %s\n' "$*"; }
# On stdout: some commands below run with stderr off, to hide the tests' output.
die() { echo "unexpected: $*"; exit 1; }

# expect CODE COMMAND...: run it, and stop unless it exits with CODE.
expect() {
  local want="$1" code=0
  shift
  "$@" || code=$?
  [ "$code" -eq "$want" ] || die "exit $code, not $want: $*"
}

# pr NUMBER MESSAGE: commit what is in the work tree as that pull request.
pr() {
  g add -A
  g commit -q -m "$2"
  g push -q --force origin "HEAD:refs/pull/$1/head"
}

# from_main: start the next pull request on the remote's main.
from_main() {
  g fetch -q origin main
  g checkout -q --detach origin/main
}

add_function() { printf '\nexport function %s() {\n  return %s;\n}\n' "$1" "$2" >> src/cart.ts; }

# The project's tests: no function may return NaN.
TESTS='! grep -n "return NaN" src/cart.ts'

step "1. A remote with main, and a clone of it"
g init -q --bare -b main "$WORK/origin.git"
g init -q -b main "$WORK/app"
cd "$WORK/app"
g remote add origin "$WORK/origin.git"
mkdir src
printf 'export function subtotal() {\n  return 10;\n}\n' > src/cart.ts
g add -A
g commit -q -m "cart: subtotal"
g push -q origin main
echo "created $WORK/origin.git and $WORK/app"

step "2. Three pull requests join the queue; #3 fails the tests"
from_main; add_function tax 2; pr 1 "feat: tax"
"$YONK" queue enqueue --remote origin --pr 1 --head HEAD
from_main; add_function shipping 5; pr 2 "feat: shipping"
"$YONK" queue enqueue --remote origin --pr 2 --head HEAD
from_main; add_function discount NaN; pr 3 "feat: discount"
"$YONK" queue enqueue --remote origin --pr 3 --head HEAD
"$YONK" queue status --remote origin

step "3. Run the queue: #1 and #2 land, #3 is sent back"
"$YONK" queue run --remote origin --test-cmd "$TESTS" 2>/dev/null

step "4. An agent waits for its pull request"
expect 0 "$YONK" queue wait --remote origin --pr 1 --timeout 60
expect 1 "$YONK" queue wait --remote origin --pr 3 --timeout 60
"$YONK" queue status --remote origin --pr 3

step "5. The agent fixes #3 and queues it again"
from_main; add_function discount 1; pr 3 "feat: discount"
"$YONK" queue enqueue --remote origin --pr 3 --head HEAD
"$YONK" queue run --remote origin --test-cmd "$TESTS" 2>/dev/null
expect 0 "$YONK" queue wait --remote origin --pr 3 --timeout 60

step "6. A flaky test: #4 passes on its retry and lands"
from_main; add_function gift 3; pr 4 "feat: gift"
"$YONK" queue enqueue --remote origin --pr 4 --head HEAD
export FLAKED="$WORK/flaked"
"$YONK" queue run --remote origin --retries 1 --test-timeout 60 \
  --test-cmd 'test -e "$FLAKED" || { touch "$FLAKED"; exit 1; }' 2>/dev/null

step "7. Main breaks: #5 is held, not sent back"
from_main; add_function broken NaN
g commit -q -am "a direct push that breaks main"
g push -q origin HEAD:main
from_main; echo "# Cart" > README.md; pr 5 "docs: readme"
"$YONK" queue enqueue --remote origin --pr 5 --head HEAD
expect 3 "$YONK" queue run --remote origin --test-cmd "$TESTS" 2>/dev/null
"$YONK" queue status --remote origin --pr 5

step "8. #6 repairs main and lands; #5 follows"
from_main; sed 's/return NaN/return 0/' src/cart.ts > cart.tmp && mv cart.tmp src/cart.ts
pr 6 "fix: broken"
"$YONK" queue enqueue --remote origin --pr 6 --head HEAD
"$YONK" queue run --remote origin --test-cmd "$TESTS" 2>/dev/null
expect 0 "$YONK" queue wait --remote origin --pr 5 --timeout 60

step "9. #7 leaves the queue"
from_main; add_function points 4; pr 7 "feat: points"
"$YONK" queue enqueue --remote origin --pr 7 --head HEAD
"$YONK" queue dequeue --remote origin --pr 7
# Nothing ever happened to #7 but this, so a `wait` that starts now is an error.
expect 2 "$YONK" queue wait --remote origin --pr 7 --timeout 60 2>/dev/null

step "10. Result"
g fetch -q origin main
# A landed pull request's head is in the history of main.
landed="" left=""
for n in 1 2 3 4 5 6 7; do
  g fetch -q origin "refs/pull/$n/head"
  if g merge-base --is-ancestor FETCH_HEAD origin/main; then
    landed="$landed,$n"
  else
    left="$left,$n"
  fi
done
g log --first-parent --format='%s' origin/main
[ "$landed" = ",1,2,3,4,5,6" ] || die "landed: ${landed#,}"
echo "RESULT landed=${landed#,} left=${left#,}"
