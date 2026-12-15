#!/usr/bin/env bash
# Two dependency-bot branches that bump the same packages, merged with plain
# git and with Yonk.
#
# This runs the example in docs/guides/dependency-bots.md end to end: a
# Renovate-style branch and a Dependabot-style branch each bump the same
# dependencies in package.json, requirements.txt and .pre-commit-config.yaml
# to different versions. Plain git conflicts in all three files; Yonk merges
# them cleanly and keeps the higher version of each.
#
# Usage:  bash docs/guides/dependency-bots.sh [WORKDIR]
#
# WORKDIR (default: a new temp directory) must not exist or be empty. The
# script needs `git` and `yonk` on PATH (set YONK to use another binary).
# It writes only inside WORKDIR: `yonk setup` runs without --global, so your
# own git config is never touched.
#
# Exit status: 0 when the Yonk merge is clean with the higher versions and
# plain git conflicts, 1 otherwise. The last line is the verdict:
#   RESULT yonk=clean plain-git=conflict

set -euo pipefail

YONK="${YONK:-yonk}"
WORK="${1:-$(mktemp -d "${TMPDIR:-/tmp}/yonk-dependency-bots.XXXXXX")}"
BOTS=(renovate/deps dependabot/deps)
FILES=(package.json requirements.txt .pre-commit-config.yaml)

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

# write_deps EXPRESS TYPESCRIPT REQUESTS FLASK RUFF HOOKS
# Writes the three dependency files with the given versions.
write_deps() {
  cat > package.json <<JSON
{
  "name": "shop",
  "version": "1.0.0",
  "private": true,
  "dependencies": {
    "express": "^$1",
    "zod": "^3.23.8"
  },
  "devDependencies": {
    "typescript": "^$2",
    "vitest": "^2.0.5"
  }
}
JSON
  cat > requirements.txt <<REQ
click==8.1.7
flask==$4
requests==$3
urllib3==2.2.2
REQ
  cat > .pre-commit-config.yaml <<YAML
repos:
  - repo: https://github.com/astral-sh/ruff-pre-commit
    rev: v$5
    hooks:
      - id: ruff
      - id: ruff-format
  - repo: https://github.com/pre-commit/pre-commit-hooks
    rev: v$6
    hooks:
      - id: end-of-file-fixer
      - id: trailing-whitespace
YAML
}

# versions DIR: one line per bumped dependency, as `name version`.
versions() {
  (
    cd "$1"
    printf 'express     %s\n' "$(sed -n 's/^ *"express": "\(.*\)",*$/\1/p' package.json)"
    printf 'typescript  %s\n' "$(sed -n 's/^ *"typescript": "\(.*\)",*$/\1/p' package.json)"
    printf 'flask       %s\n' "$(sed -n 's/^flask//p' requirements.txt)"
    printf 'requests    %s\n' "$(sed -n 's/^requests//p' requirements.txt)"
    printf 'ruff        %s\n' "$(grep -A1 'ruff-pre-commit' .pre-commit-config.yaml | sed -n 's/^ *rev: //p')"
    printf 'pre-commit-hooks %s\n' "$(grep -A1 'pre-commit-hooks' .pre-commit-config.yaml | sed -n 's/^ *rev: //p')"
  )
}

step "1. A repository with three dependency files"
g init -q -b main "$WORK/app"
cd "$WORK/app"
write_deps 4.18.2 5.3.3 2.31.0 3.0.0 0.4.4 4.5.0
g add -A
g commit -q -m "chore: initial dependencies"
echo "created $WORK/app with ${FILES[*]}"

step "2. Install Yonk as the merge driver"
"$YONK" setup >/dev/null
echo "merge.yonk.driver = $(git config merge.yonk.driver)"
for f in "${FILES[@]}"; do
  echo "$f -> $(git check-attr merge -- "$f" | sed 's/.*: merge: //')"
done
g add .gitattributes
g commit -q -m "chore: merge with Yonk"

step "3. Two bots bump the same dependencies on two branches"
# Each bot wins some bumps and loses others, so "keep the higher version"
# is visibly not "keep one side".
g switch -q -c renovate/deps main
write_deps 4.21.1 5.4.5 2.32.3 3.0.3 0.5.0 4.6.0
g commit -q -am "chore(deps): update dependencies (renovate)"
echo "renovate/deps:   express ^4.21.1, typescript ^5.4.5, flask 3.0.3, requests 2.32.3, ruff v0.5.0, hooks v4.6.0"
g switch -q -c dependabot/deps main
write_deps 4.19.2 5.6.2 2.32.0 3.1.0 0.6.9 5.0.0
g commit -q -am "chore(deps): bump dependencies (dependabot)"
echo "dependabot/deps: express ^4.19.2, typescript ^5.6.2, flask 3.1.0, requests 2.32.0, ruff v0.6.9, hooks v5.0.0"
g switch -q main

step "4. Plain git: merge both branches in a clone without Yonk"
# A clone does not copy .git/config, so the yonk driver is not registered
# there and git falls back to its own line-based merge.
g clone -q "$WORK/app" "$WORK/plain"
plain_conflicts=0
for b in "${BOTS[@]}"; do
  if (cd "$WORK/plain" && g merge -q --no-edit "origin/$b" >/dev/null 2>&1); then
    echo "plain git: $b merged cleanly"
  else
    unmerged="$(cd "$WORK/plain" && git diff --name-only --diff-filter=U | tr '\n' ' ')"
    echo "plain git: $b CONFLICTS in $unmerged"
    plain_conflicts=$((plain_conflicts + 1))
    echo "--- package.json in the plain clone:"
    sed -n '/^<<<<<<<\|^=======\|^>>>>>>>\|"express"\|"typescript"/p' "$WORK/plain/package.json"
    (cd "$WORK/plain" && git merge --abort)
  fi
done

step "5. Yonk: merge both branches into main"
yonk_conflicts=0
for b in "${BOTS[@]}"; do
  if g merge -q --no-edit "$b" >/dev/null 2>&1; then
    echo "yonk: $b merged cleanly"
  else
    echo "yonk: $b CONFLICTS in $(git diff --name-only --diff-filter=U | tr '\n' ' ')"
    yonk_conflicts=$((yonk_conflicts + 1))
    break
  fi
done

step "6. Result"
echo "versions on main after the Yonk merge (the higher of the two bumps):"
versions "$WORK/app" | sed 's/^/  /'
echo "plain git: $plain_conflicts of ${#BOTS[@]} merges conflicted"
echo "yonk:      $yonk_conflicts of ${#BOTS[@]} merges conflicted"

ok=1
[ "$yonk_conflicts" -eq 0 ] || ok=0
[ "$plain_conflicts" -gt 0 ] || ok=0
[ -z "$(git status --porcelain)" ] || ok=0
want="express     ^4.21.1
typescript  ^5.6.2
flask       ==3.1.0
requests    ==2.32.3
ruff        v0.6.9
pre-commit-hooks v5.0.0"
[ "$(versions "$WORK/app")" = "$want" ] || ok=0

yonk_word=clean; [ "$yonk_conflicts" -eq 0 ] || yonk_word=conflict
plain_word=clean; [ "$plain_conflicts" -eq 0 ] || plain_word=conflict
echo "RESULT yonk=$yonk_word plain-git=$plain_word"
[ "$ok" -eq 1 ]
