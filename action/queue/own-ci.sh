#!/usr/bin/env bash
# Test a merge queue candidate with the repository's own GitHub Actions
# workflow: a test command for `yonk queue run`.
#
# Pushes the candidate to the branch `yonk-queue/<commit>`, starts the workflow
# there, waits for that run and deletes the branch. The exit codes, and what
# the queue does then:
#
#   0   the run succeeded
#   1   the run failed: the failed jobs and the end of their logs are printed
#   75  nothing could be tested, because GitHub could not be reached or somebody
#       cancelled the run: nobody is sent back, and the queue tries again
#   78  the setup is wrong, such as a missing workflow, trigger or permission:
#       the queue stops, and nobody is sent back
#
# A pull request that changes `.github/workflows` can be the reason that a run
# doesn't start. Then it is a failure (1), or that pull request would hold up
# the queue for good; the queue tests main before it blames anyone.
#
# Everything comes in through the environment:
#
#   YONK_QUEUE_CANDIDATE  the commit to test (set by the queue)
#   YONK_QUEUE_BASE       the main it was built on (set by the queue)
#   YONK_QUEUE_PRS        the pull requests in it; empty for main itself (set by
#                         the queue)
#   YONK_QUEUE_WORKFLOW   the workflow's file name, such as `ci.yml`; it needs a
#                         `workflow_dispatch` trigger, on the default branch too
#   YONK_QUEUE_REMOTE     the remote to push the branch to (default `origin`)
#   YONK_QUEUE_POLL       seconds between two looks at the run (default 15)
#   YONK_QUEUE_INPUTS     a file with the workflow's inputs, as one JSON object
#                         (default: none)
#   YONK_QUEUE_WHOLE_LOGS `1` prints the failed jobs' logs from their start. What
#                         is missing is named in lines `own-ci: incomplete: ...` after
#                         them
#   GH_TOKEN              token with `actions: write` (or GITHUB_TOKEN), and in a private
#                         repository `checks: read`: see `over_time`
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
whole="${YONK_QUEUE_WHOLE_LOGS:-}"
inputs=''
branch="yonk-queue/$commit"
readonly failed=1 no_ci=75 bad_setup=78

# Filter text from outside: no token, no control characters, and nothing that
# the runner would take for a workflow command (`::name::` or `##[name]`).
clean() {
  local line
  # NUL first: `read` drops it, which would join what it kept apart (`:\0:error::`).
  tr -d '\000' | sed -E \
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

# Whether the pull requests in the candidate change a workflow.
changes_workflows() {
  if [ -z "${YONK_QUEUE_PRS:-}" ] || ! [[ "${YONK_QUEUE_BASE:-}" =~ ^[0-9a-f]{40,64}$ ]]; then
    return 1
  fi
  git diff --quiet --no-ext-diff "$YONK_QUEUE_BASE" "$commit" -- .github/workflows 2>/dev/null
  [ $? -eq 1 ]
}

# Set by `work`, read by `cleanup`.
pushed='' run='' finished='' last=''

# Say $2, as the last line of all, and return $1. The queue shows that line.
quit() {
  last="$2"
  return "$1"
}

# The same for a run that didn't start: a failure if the pull requests can be
# the reason.
quit_unstarted() {
  if changes_workflows; then
    quit "$failed" "$2; the pull request changes .github/workflows, which can be the reason"
  else
    quit "$1" "$2"
  fi
}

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
  [ -z "$last" ] || say "$last"
}

stopped() {
  say 'stopped before the tests ended'
  return 1
}

# Say why the branch could not be pushed.
unpushed() {
  local reason
  reason="$(why)"
  case "$reason" in
    # GitHub lets no token of a workflow push a changed workflow.
    *'refusing to allow'*workflow*)
      quit_unstarted "$bad_setup" "could not push $branch: $reason" ;;
    *'ermission to '*denied* | *'ermission denied'* | *'uthentication failed'* | *'error: 403'* | *'error: 401'*)
      quit "$bad_setup" "could not push $branch: the token needs the permission \`contents: write\` ($reason)" ;;
    *) quit "$no_ci" "could not push $branch: $reason" ;;
  esac
}

# Start the workflow on the branch and set $run.
dispatch() {
  local try answer reason
  for try in 1 2 3 4; do
    pushed=1
    if ! push "$commit:refs/heads/$branch"; then
      unpushed
      return
    fi
    pause 0.01 || { stopped; return 1; }
    if answer="$(github --method POST "$api/workflows/$workflow/dispatches" --input - \
      --jq '.workflow_run_id // empty' \
      <<<"{${inputs:+\"inputs\":$inputs,}\"ref\":\"$branch\",\"return_run_details\":true}")"; then
      if [[ "$answer" =~ ^[1-9][0-9]*$ ]]; then
        run="$answer"
        return 0
      fi
      quit "$bad_setup" "no run found: GitHub did not say which run of $workflow it started"
      return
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
      quit_unstarted "$bad_setup" "$workflow has no \`workflow_dispatch\` trigger: add it under \`on:\` ($reason)" ;;
    # Before the permissions: a rate limit is also a 403.
    *'rate limit'* | *'HTTP 429'* | *'HTTP 5'[0-9][0-9]* | *'No ref found'*)
      quit "$no_ci" "could not start $workflow: $reason" ;;
    *'Resource not accessible'* | *'must have admin rights'*)
      quit "$bad_setup" "the token may not start workflows: it needs the permission \`actions: write\` ($reason)" ;;
    *'HTTP 404'*)
      quit_unstarted "$bad_setup" "GitHub finds no workflow $workflow on the default branch of $repo, or the token may not see it ($reason)" ;;
    # Another answer from GitHub, such as a bad token or a disabled workflow.
    *'HTTP 4'[0-9][0-9]*) quit_unstarted "$bad_setup" "could not start $workflow: $reason" ;;
    # No answer at all.
    *) quit "$no_ci" "could not start $workflow: $reason" ;;
  esac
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
        quit "$no_ci" "could not read run $run: $(why)"
        return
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

# The jobs that didn't succeed, with the end of their logs, or all of them. What
# is missing then comes last: the queue reads only the last 64 MiB of a long log,
# so `room` keeps whole logs below that.
explain() {
  local id result name size shown=0 names='' most=10 room=0 missing=() line
  if [ "$whole" = 1 ]; then most=50 room=30000000; fi
  if github --paginate "$api/runs/$run/jobs?per_page=100" --jq '.jobs[]
      | select(.conclusion != "success" and .conclusion != "skipped")
      | [.id, (.conclusion // "none"), .name] | @tsv' >"$tmp/jobs"; then
    while IFS=$'\t' read -r id result name; do
      names+="${names:+, }$name ($result)"
      shown=$((shown + 1))
      # Cancelled, or out of time: it stopped before the last test.
      [ "$result" = failure ] || missing+=("$name did not run to its end ($result)")
      # Each log is a download: the first ones are enough.
      if [ "$shown" -gt "$most" ] || ! [[ "$id" =~ ^[0-9]+$ ]]; then
        missing+=("the log of $name was not read")
        continue
      fi
      show_log
    done <"$tmp/jobs"
    [ -n "$names" ] || missing+=('no failed job was found')
  else
    say "could not list the jobs of run $run: $(why)"
    missing+=('the jobs are not known')
  fi
  [ -z "$names" ] || say "failed jobs: $names"
  [ "$whole" = 1 ] || return 0
  for line in ${missing[@]+"${missing[@]}"}; do say "incomplete: $line"; done
}

# The log of one job, for `explain`, whose variables it uses.
show_log() {
  local part='the end of its log' lines=(tail -n 100)
  if ! github "$api/jobs/$id/logs" </dev/null >"$tmp/log"; then
    say "job $name ($result), no log: $(why)"
    missing+=("the log of $name could not be read")
    return
  fi
  size="$(wc -c <"$tmp/log")"
  if [ "$size" -eq 0 ]; then
    missing+=("the log of $name is empty")
  elif [ "$size" -le "$room" ]; then
    room=$((room - size)) part='its log' lines=(cat)
  else
    missing+=("the log of $name is too long, and only its end is shown")
  fi
  say "job $name ($result), $part:"
  # Without GitHub's time stamps, so that the queue recognizes failed tests.
  "${lines[@]}" "$tmp/log" | sed -E 's/^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]+Z //' | clean ||
    missing+=("the log of $name could not be shown")
}

# Whether GitHub cancelled the run because a job passed its `timeout-minutes`:
# it calls that `cancelled` too, but says so in an annotation. A token that may
# not read those (`checks: read`, in a private repository) finds nothing.
# The "of" matters: "... exceeded the maximum execution time while awaiting a
# runner for 24h0m0s" is about a job that no runner took, which is an outage.
over_time() {
  local ids id
  ids="$(github --paginate "$api/runs/$run/jobs?per_page=100" \
    --jq '.jobs[] | select(.conclusion == "cancelled") | .id')" || return 1
  while IFS= read -r id; do
    [[ "$id" =~ ^[0-9]+$ ]] || continue
    if [ -n "$(github "${api%/actions}/check-runs/$id/annotations" </dev/null \
      --jq '.[].message | select(contains("exceeded the maximum execution time of"))')" ]; then
      return 0
    fi
  done < <(head -n 20 <<<"$ids")
  return 1
}

work() {
  local conclusion=''
  trap cleanup EXIT
  # Not the candidate's worktree, which the queue removes when it stops us.
  local top
  top="$(git worktree list --porcelain 2>"$tmp/err" | sed -n '1s/^worktree //p')"
  if [ -z "$top" ] || ! cd "$top"; then
    quit "$bad_setup" "can't find the repository: $(why)"
    return
  fi
  dispatch || return
  say "testing $commit with $workflow: ${GITHUB_SERVER_URL:-https://github.com}/$repo/actions/runs/$run"
  watch || return
  if [ "$conclusion" = success ]; then
    say "run $run succeeded"
    return 0
  fi
  local result="run $run of $workflow did not succeed: $conclusion"
  case "$conclusion" in
    startup_failure)
      quit_unstarted "$no_ci" "$result"
      return ;;
    cancelled)
      if ! over_time; then
        quit "$no_ci" "$result"
        return
      fi
      result+=' (a job ran past its time limit)' ;;
  esac
  explain
  say "$result"
  return "$failed"
}

die() {
  say "$1"
  exit "${2:-$bad_setup}"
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
if [ -n "${YONK_QUEUE_INPUTS:-}" ]; then
  inputs="$(cat <"$YONK_QUEUE_INPUTS")" || die "can't read YONK_QUEUE_INPUTS"
  # An empty file must not start the workflow as if there were no inputs.
  [[ "$inputs" =~ ^\{.*\}$ ]] || die 'YONK_QUEUE_INPUTS is not a file with one JSON object'
fi
command -v gh >/dev/null || die 'gh is not installed'

tmp="$(mktemp -d)" || die 'no temporary directory' "$no_ci"
# shellcheck disable=SC2094 # one pipe, both ends
if ! mkfifo "$tmp/alive" || ! exec 9<>"$tmp/alive" 3<"$tmp/alive" 4>"$tmp/alive" 9>&-; then
  rm -rf "$tmp"
  die 'could not make a pipe' "$no_ci"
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
