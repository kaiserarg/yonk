#!/usr/bin/env bash
# Test a merge queue candidate with the repository's own GitHub Actions
# workflow: a test command for `yonk queue run`.
#
# Pushes the candidate to the branch `yonk-queue/<commit>`, starts the workflow
# there, waits for that run and deletes the branch. Exits 0 only if the run
# succeeded; otherwise it prints the failed jobs and the end of their logs.
#
# Everything comes in through the environment:
#
#   YONK_QUEUE_CANDIDATE  the commit to test (set by the queue)
#   YONK_QUEUE_WORKFLOW   the workflow's file name, such as `ci.yml`; it needs a
#                         `workflow_dispatch` trigger, on the default branch too
#   YONK_QUEUE_REMOTE     the remote to push the branch to (default `origin`)
#   YONK_QUEUE_POLL       seconds between two looks at the run (default 15)
#   GH_TOKEN              token with `actions: write` (or GITHUB_TOKEN)
#   GITHUB_REPOSITORY     owner/name    (set by GitHub Actions)
#   GITHUB_API_URL        the REST API  (set by GitHub Actions)
#
# A dispatch, because a push made with a workflow's own token starts no
# workflows. Its answer names the run it started, so no other run of the same
# commit is ever taken for it.
#
# Needs bash 4 or later, git and `gh`.
#
# The work is done by a child in a process group of its own. It holds the
# reading end of a pipe whose writing end only this process has: when this
# process is stopped, even by the KILL that `--test-timeout` sends to its whole
# group, the child sees the pipe close, cancels the run and deletes the branch.
set +x # a caller's `bash -x` would print the token
set -uo pipefail
export LC_ALL=C

token="${GH_TOKEN:-${GITHUB_TOKEN:-}}"
repo="${GITHUB_REPOSITORY:-}"
api="${GITHUB_API_URL:-https://api.github.com}/repos/$repo/actions"
remote="${YONK_QUEUE_REMOTE:-origin}"
poll="${YONK_QUEUE_POLL:-15}"
commit="${YONK_QUEUE_CANDIDATE:-}"
workflow="${YONK_QUEUE_WORKFLOW:-}"
workflow="${workflow#.github/workflows/}"
branch="yonk-queue/$commit"

# Filter text from outside: no token, no control characters, and nothing that
# the runner would take for a workflow command (`::name::` or `##[name]`).
clean() {
  local line
  sed -E \
    -e $'s/\x1b\\[[0-9;:]*[mK]//g' \
    -e $'s/[\x01-\x08\x0b-\x1f\x7f]//g' \
    -e 's,(://)[^/@ ]*@,\1***@,g' \
    -e 's/##\[/# [/g' \
    -e 's/^([^[:alnum:][:punct:]]*):+:/\1:/' |
    while IFS= read -r line || [ -n "$line" ]; do
      if [ -n "$token" ]; then line="${line//"$token"/***}"; fi
      printf '%s\n' "$line"
    done
}

say() { printf 'own-ci: %s\n' "$(printf '%s' "$*" | tr '\n' ' ' | clean)"; }

# The token goes to gh in both variables: which one it reads depends on the
# host (github.com or an Enterprise server). The error is left in $tmp/err.
github() {
  GH_TOKEN="$token" GH_ENTERPRISE_TOKEN="$token" GH_DEBUG='' DEBUG='' \
    GH_PROMPT_DISABLED=1 GH_NO_UPDATE_NOTIFIER=1 \
    gh api -H 'X-GitHub-Api-Version: 2022-11-28' "$@" 2>"$tmp/err"
}

why() {
  local text
  text="$(head -c 1500 "$tmp/err")"
  printf '%s' "${text:-no reason given}"
}

# No hooks: the candidate's code must not run here, next to the token.
push() {
  git -c core.hooksPath=/dev/null push --quiet --force --no-follow-tags \
    --recurse-submodules=no -- "$remote" "$1" </dev/null >"$tmp/err" 2>&1
}

# Wait $1 seconds. Fails as soon as the process that started us is gone.
pause() {
  local nothing
  # shellcheck disable=SC2034 # nothing is ever written to it
  read -r -t "$1" -u 3 nothing
  [ $? -gt 128 ]
}

# Set by `work`, read by `cleanup`.
pushed='' run='' finished=''

# shellcheck disable=SC2317,SC2329 # run by the trap in `work`
cleanup() {
  if [ -n "$pushed" ] && ! push ":refs/heads/$branch"; then
    local reason left
    reason="$(why)"
    # Already gone is fine.
    if ! left="$(git ls-remote -- "$remote" "refs/heads/$branch" 2>/dev/null)" ||
      [ -n "$left" ]; then
      say "could not delete the branch $branch: $reason"
    fi
  fi
  if [ -n "$run" ] && [ -z "$finished" ]; then
    if github --method POST "$api/runs/$run/cancel" >/dev/null; then
      say "cancelled run $run"
    else
      say "could not cancel run $run: $(why)"
    fi
  fi
  rm -rf "$tmp"
}

stopped() {
  say 'stopped before the tests ended'
  return 1
}

# Start the workflow on the branch and set $run.
dispatch() {
  local try answer reason
  for try in 1 2 3 4; do
    pushed=1
    if ! push "$commit:refs/heads/$branch"; then
      say "could not push $branch: $(why)"
      return 1
    fi
    pause 0.01 || { stopped; return 1; }
    if answer="$(github --method POST "$api/workflows/$workflow/dispatches" --input - \
      --jq '.workflow_run_id // empty' \
      <<<"{\"ref\":\"$branch\",\"return_run_details\":true}")"; then
      if [[ "$answer" =~ ^[1-9][0-9]*$ ]]; then
        run="$answer"
        return 0
      fi
      say "no run found: GitHub did not say which run of $workflow it started"
      return 1
    fi
    reason="$(why)"
    case "$reason" in
      # The new branch isn't visible yet, or an earlier call that was stopped
      # has just deleted it.
      *'No ref found'*) [ "$try" = 4 ] || pause "$try" || { stopped; return 1; } ;;
      *) break ;;
    esac
  done
  case "$reason" in
    *"does not have 'workflow_dispatch'"*)
      say "$workflow has no \`workflow_dispatch\` trigger: add it under \`on:\` ($reason)" ;;
    *'Resource not accessible'* | *'must have admin rights'*)
      say "the token may not start workflows: it needs the permission \`actions: write\` ($reason)" ;;
    *'HTTP 404'*)
      say "GitHub finds no workflow $workflow on the default branch of $repo, or the token may not see it ($reason)" ;;
    *) say "could not start $workflow: $reason" ;;
  esac
  return 1
}

# Wait for $run and set $conclusion. A few failed requests in a row are
# forgiven: tests that take an hour must not fail for one bad answer.
watch() {
  local errors=0 answer sha event path status
  while :; do
    pause "$poll" || { stopped; return 1; }
    if ! answer="$(github "$api/runs/$run" --jq '[.head_sha, .event,
        (.path // "none" | split("@")[0]), .status, (.conclusion // "none")] | @tsv')"; then
      errors=$((errors + 1))
      if [ "$errors" -ge 5 ]; then
        say "could not read run $run: $(why)"
        return 1
      fi
      continue
    fi
    errors=0
    IFS=$'\t' read -r sha event path status conclusion <<<"$answer"
    if [ "$sha" != "$commit" ]; then
      say "run $run tests another commit: $sha, not $commit"
      return 1
    fi
    if [ "$event" != workflow_dispatch ] || [ "$path" != ".github/workflows/$workflow" ]; then
      say "run $run is not the one started here: $event of $path"
      return 1
    fi
    if [ "$status" = completed ]; then
      finished=1
      return 0
    fi
  done
}

# The jobs that didn't succeed, with the end of their logs.
explain() {
  local id result name shown=0 names=''
  if ! github --paginate "$api/runs/$run/jobs?per_page=100" --jq '.jobs[]
      | select(.conclusion != "success" and .conclusion != "skipped")
      | [.id, (.conclusion // "none"), .name] | @tsv' >"$tmp/jobs"; then
    say "could not list the jobs of run $run: $(why)"
    return
  fi
  while IFS=$'\t' read -r id result name; do
    names+="${names:+, }$name ($result)"
    shown=$((shown + 1))
    # Each log is a download: the first ones are enough.
    if [ "$shown" -gt 10 ] || ! [[ "$id" =~ ^[0-9]+$ ]]; then continue; fi
    say "job $name ($result), the end of its log:"
    if github "$api/jobs/$id/logs" </dev/null >"$tmp/log"; then
      # Without GitHub's time stamps, so that the queue recognizes failed tests.
      tail -n 100 "$tmp/log" | sed -E 's/^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]+Z //' | clean
    else
      say "no log: $(why)"
    fi
  done <"$tmp/jobs"
  [ -z "$names" ] || say "failed jobs: $names"
}

work() {
  local conclusion=''
  trap cleanup EXIT
  # Not the candidate's worktree, which the queue removes when it stops us.
  local top
  top="$(git worktree list --porcelain 2>"$tmp/err" | sed -n '1s/^worktree //p')"
  if [ -z "$top" ] || ! cd "$top"; then
    say "can't find the repository: $(why)"
    return 1
  fi
  dispatch || return 1
  say "testing $commit with $workflow: ${GITHUB_SERVER_URL:-https://github.com}/$repo/actions/runs/$run"
  watch || return 1
  if [ "$conclusion" = success ]; then
    say "run $run succeeded"
    return 0
  fi
  explain
  say "run $run of $workflow did not succeed: $conclusion"
  return 1
}

die() {
  say "$1"
  exit 1
}

# All of these end up in URLs or refs, so only plain names get through.
[ "${BASH_VERSINFO[0]}" -ge 4 ] || die 'needs bash 4 or later'
[[ "$commit" =~ ^([0-9a-f]{40}|[0-9a-f]{64})$ ]] ||
  die "YONK_QUEUE_CANDIDATE is not a full commit id: '$commit'"
[[ "$workflow" =~ ^[A-Za-z0-9_.-]+\.ya?ml$ ]] ||
  die "YONK_QUEUE_WORKFLOW is not the file name of a workflow, such as ci.yml: '$workflow'"
[[ "$repo" =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]] ||
  die "GITHUB_REPOSITORY is not owner/name: '$repo'"
[[ "$poll" =~ ^[0-9]+(\.[0-9]+)?$ && "$poll" =~ [1-9] ]] ||
  die "YONK_QUEUE_POLL is not a number of seconds: '$poll'"
[ -n "$token" ] || die 'no token: set GH_TOKEN'
command -v gh >/dev/null || die 'gh is not installed'

tmp="$(mktemp -d)" || die 'no temporary directory'
# shellcheck disable=SC2094 # one pipe, both ends
if ! mkfifo "$tmp/alive" || ! exec 9<>"$tmp/alive" 3<"$tmp/alive" 4>"$tmp/alive" 9>&-; then
  rm -rf "$tmp"
  die 'could not make a pipe'
fi

stop=''
trap 'stop=1; exec 4>&-' TERM INT HUP
set -m # gives the child its own process group
(
  trap - TERM INT HUP
  set +m
  exec 4>&-
  work
) &
child=$!
set +m
exec 3<&-
wait "$child"
code=$?
if [ -n "$stop" ]; then
  wait "$child" # until it has cleaned up
  exit 143
fi
exit "$code"
