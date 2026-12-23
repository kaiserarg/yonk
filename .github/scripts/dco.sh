#!/usr/bin/env bash
# Check that every commit in BASE..HEAD is signed off by its author
# (Developer Certificate of Origin, https://developercertificate.org).
#
#   bash .github/scripts/dco.sh <base> <head>
#
# A commit passes when it has a `Signed-off-by: Name <email>` trailer whose
# email is the commit author's (letter case ignored). Merge commits are
# skipped: they add no authored change of their own. Exits 1 and names each
# commit that fails, 2 on a usage or git error.
set -euo pipefail

if [ $# -ne 2 ]; then
  echo "usage: dco.sh <base> <head>" >&2
  exit 2
fi
base="$(git rev-parse --verify --quiet --end-of-options "$1^{commit}")" || { echo "dco: no commit $1" >&2; exit 2; }
head="$(git rev-parse --verify --quiet --end-of-options "$2^{commit}")" || { echo "dco: no commit $2" >&2; exit 2; }
commits="$(git rev-list --no-merges --reverse "$base..$head")" || exit 2

lower() { printf '%s' "$1" | tr '[:upper:]' '[:lower:]'; }

checked=0
failed=0
for c in $commits; do
  checked=$((checked + 1))
  author="$(lower "$(git show -s --format=%ae "$c")")"
  signed=no
  while IFS= read -r line; do
    email="${line##*<}"
    if [ "$email" != "$line" ] && [ "$(lower "${email%%>*}")" = "$author" ]; then
      signed=yes
    fi
  done < <(git show -s --format='%(trailers:key=Signed-off-by,valueonly,unfold)' "$c")
  if [ "$signed" = no ]; then
    failed=$((failed + 1))
    echo "not signed off by its author: $(git show -s --format='%h %s' "$c")"
  fi
done

if [ "$failed" -gt 0 ]; then
  cat <<EOF

$failed of $checked commits need a sign-off. It says you have the right to
contribute the change: https://developercertificate.org

Add it to every commit on your branch, then push:

  git rebase --signoff $base
  git push --force-with-lease

For new commits, use: git commit -s
EOF
  exit 1
fi
echo "dco: $checked commits, all signed off"
