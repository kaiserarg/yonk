#!/usr/bin/env bash
# Find the setup mistakes that make a labeled pull request do nothing: the
# queue Action's `command: doctor`. Prints one line per check, `ok`, `problem`
# with the fix or `can't tell` with the reason, also to the step's summary.
# Exits 1 if there is a problem. It only reads: GET requests and `git fetch`.
#
# Everything comes in through the environment:
#
#   YONK                the yonk binary
#   GH_TOKEN            token that may read the repository (or GITHUB_TOKEN)
#   GITHUB_REPOSITORY   owner/name    (set by GitHub Actions)
#   GITHUB_API_URL      the REST API  (set by GitHub Actions)
#   MAIN                the branch the queue lands on (default `main`)
#   REMOTE              the remote with the queue ref (default `origin`)
#   LABEL               the label that queues a pull request (default `queue`)
#   TEST_WORKFLOW       the `test-workflow` of the queue, if it has one
#
# What the queue workflow itself sets for `main`, `label` and `test-workflow`
# counts over MAIN, LABEL and TEST_WORKFLOW.
#
# Needs bash, git and `gh`.
set +x # a caller's `bash -x` would print the token
set -uo pipefail
export LC_ALL=C

token="${GH_TOKEN:-${GITHUB_TOKEN:-}}"
repo="${GITHUB_REPOSITORY:-}"
api="${GITHUB_API_URL:-https://api.github.com}/repos/$repo"
yonk="${YONK:-yonk}"
main="${MAIN:-main}"
remote="${REMOTE:-origin}"
label="${LABEL:-queue}"
test_workflow="${TEST_WORKFLOW:-}"

# One line of text from outside: no token, no control characters, and nothing
# that the runner would take for a workflow command (`##[name]`).
clean() {
  local text
  text="$(printf '%s' "$1" | tr '\n\t' '  ' | tr -d '\001-\037\177' |
    sed -e 's,\(://\)[^/@ ]*@,\1***@,g' -e 's/##\[/# [/g')"
  if [ -n "$token" ]; then text="${text//"$token"/***}"; fi
  printf '%s' "$text"
}

problems=0
# report ok|problem|unknown TEXT
report() {
  local kind=$1 text
  text="$(clean "$2")"
  case "$kind" in
    ok) kind='ok' ;;
    problem) problems=$((problems + 1)) ;;
    *) kind="can't tell" ;;
  esac
  printf '%s: %s\n' "$kind" "$text"
  if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    printf -- '- **%s:** %s\n' "$kind" "${text//</&lt;}" >>"$GITHUB_STEP_SUMMARY"
  fi
}

die() {
  report problem "$1"
  exit 1
}

[[ "$repo" =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]] || die "GITHUB_REPOSITORY is not owner/name: '$repo'"
[ -n "$token" ] || die 'no token: set GH_TOKEN'
command -v gh >/dev/null || die 'gh is not installed'
tmp="$(mktemp -d)" || die 'no temporary directory'
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/wf"

# A GET request, and nothing else: no `--method`, `-f` or `--input` here.
version=2022-11-28
get() {
  GH_TOKEN="$token" GH_ENTERPRISE_TOKEN="$token" GH_DEBUG='' DEBUG='' \
    GH_PROMPT_DISABLED=1 GH_NO_UPDATE_NOTIFIER=1 \
    gh api -H "X-GitHub-Api-Version: $version" "$@" </dev/null 2>"$tmp/err"
}

why() {
  local text
  text="$(head -c 300 "$tmp/err" | tr '\n' ' ')"
  printf '%s' "${text:-no reason given}"
}

not_found() { grep -q 'HTTP 404' "$tmp/err"; }

# Percent-encode $1 for one part of a URL.
enc() {
  local text=$1 i c n out=''
  case "$text" in
    . | ..)
      printf '%s' "${text//./%2E}"
      return ;;
  esac
  for ((i = 0; i < ${#text}; i++)); do
    c=${text:i:1}
    case "$c" in
      [a-zA-Z0-9_.~-]) out+=$c ;;
      *)
        printf -v n '%d' "'$c"
        printf -v c '%%%02X' $((n & 255))
        out+=$c ;;
    esac
  done
  printf '%s' "$out"
}

# The repository.
visibility=''
if answer="$(get "$api" --jq '.visibility // (if .private then "private" else "public" end)')"; then
  visibility=$answer
else
  repo_why="$(why)"
fi

# The workflows on the default branch (no `ref`: that is what GitHub reads).
# $tmp/wf/N is a file without its comments, $tmp/wf/N.name its name.
listed=yes unread='' list_why='' count=0
if names="$(get "$api/contents/.github/workflows" --jq '.[] | select(.type == "file") | .name')"; then
  while IFS= read -r name; do
    [[ "$name" =~ \.ya?ml$ ]] || continue
    if get -H 'Accept: application/vnd.github.raw+json' \
      "$api/contents/.github/workflows/$(enc "$name")" >"$tmp/raw"; then
      count=$((count + 1))
      tr -d '\r' <"$tmp/raw" | sed -E 's/(^|[[:space:]])#.*$//' >"$tmp/wf/$count"
      printf '%s' "$name" >"$tmp/wf/$count.name"
    else
      unread="$name: $(why)"
    fi
  done <<<"$names"
elif ! not_found; then
  listed='' list_why="$(why)"
fi

# The workflow that runs the queue, `yonk-queue.yml` first.
queue_file='' queue_name=''
for ((i = 1; i <= count; i++)); do
  grep -qE "uses:[[:space:]]*['\"]?[^[:space:]]*/action/queue(@|['\"]?[[:space:]]*$)" "$tmp/wf/$i" &&
    grep -qE "command:[[:space:]]*['\"]?run['\"]?[[:space:]]*$" "$tmp/wf/$i" || continue
  name="$(cat "$tmp/wf/$i.name")"
  if [ -z "$queue_file" ] || [ "$name" = yonk-queue.yml ]; then
    queue_file="$tmp/wf/$i" queue_name=$name
  fi
done

# A value that the queue workflow writes out for the input $1.
set_in_queue() {
  [ -n "$queue_file" ] || return 0
  sed -nE "s/^[[:space:]]+$1:[[:space:]]+['\"]?([^'\"\$]*[^'\"\$[:space:]])['\"]?[[:space:]]*\$/\\1/p" \
    "$queue_file" | head -n 1
}
value="$(set_in_queue main)" && [ -n "$value" ] && main=$value
value="$(set_in_queue label)" && [ -n "$value" ] && label=$value
value="$(set_in_queue test-workflow)" && [ -n "$value" ] && test_workflow=$value
test_workflow="${test_workflow#.github/workflows/}"

# Another key than the workflow's own token: `ssh-key` or `token` of a checkout.
other_key=''
if [ -n "$queue_file" ] && awk '
  function flush() { if (checkout && key) found = 1; checkout = 0; key = 0 }
  /^[[:space:]]*- / { flush() }
  /uses:[[:space:]]*.?actions\/checkout@/ { checkout = 1 }
  /^[[:space:]-]*(ssh-key|token):[[:space:]]*[^[:space:]]/ {
    if ($0 !~ /github\.token|secrets\.GITHUB_TOKEN/) key = 1
  }
  END { flush(); exit !found }' "$queue_file"; then
  other_key=yes
fi

# 1. The label.
if get "$api/labels/$(enc "$label")" --jq .name >/dev/null; then
  report ok "the label \`$label\` exists"
elif not_found && [ -n "$visibility" ]; then
  report problem "there is no label \`$label\`. Fix: gh label create $(printf '%q' "$label") --description \"Land this with the merge queue\""
else
  report unknown "whether the label \`$label\` exists: $(why)"
fi

# 2. The queue workflow.
if [ -n "$queue_file" ]; then
  report ok "the queue workflow .github/workflows/$queue_name is on the default branch"
elif [ -z "$listed" ]; then
  report unknown "whether the queue workflow is on the default branch: $list_why"
elif [ -n "$unread" ]; then
  report unknown "whether the queue workflow is on the default branch: could not read $unread"
elif [ -z "$visibility" ]; then
  report unknown "whether the queue workflow is on the default branch: $repo_why"
else
  report problem 'no workflow on the default branch runs the queue (`command: run`). Fix: add .github/workflows/yonk-queue.yml there, see "Set it up" in the merge queue guide'
fi

# 3. The event policy of a public repository.
policies() {
  local path=".github/workflows/${queue_name:-yonk-queue.yml}"
  local answer enforcement allows include exclude pattern patterns covers yes='' no=''
  case "$visibility" in
    '') report unknown "whether \`pull_request_target\` is allowed: $repo_why"; return ;;
    public) ;;
    *) report ok "the repository is $visibility, so \`pull_request_target\` needs no event policy"; return ;;
  esac
  version=2026-03-10
  answer="$(get --paginate "$api/actions/policies?per_page=100" --jq '.policies[]
    | ([.rules[]? | select(.type == "restrict_action_events")]) as $events
    | select($events | length > 0)
    | [.enforcement,
       (if all($events[]; any(.parameters.allowed_events[]?; . == "pull_request_target")) then "yes" else "no" end),
       ((.conditions.workflow_path.include // []) | join("|") | if . == "" then "-" else . end),
       ((.conditions.workflow_path.exclude // []) | join("|") | if . == "" then "-" else . end)]
    | @tsv')"
  local code=$?
  version=2022-11-28
  if [ "$code" -ne 0 ]; then
    report unknown "whether an event policy allows \`pull_request_target\` for $path: $(why). If the label does nothing, see \"Public repositories\" in the merge queue guide"
    return
  fi
  while IFS=$'\t' read -r enforcement allows include exclude; do
    [ "$enforcement" = active ] || continue
    covers=''
    [ "$include" != - ] || covers=1
    IFS='|' read -ra patterns <<<"$include"
    for pattern in "${patterns[@]}"; do
      # shellcheck disable=SC2053 # a pattern
      if [ "$pattern" = '~ALL' ] || [[ "$path" == $pattern ]]; then covers=1; fi
    done
    IFS='|' read -ra patterns <<<"$exclude"
    for pattern in "${patterns[@]}"; do
      # shellcheck disable=SC2053
      if [[ "$path" == $pattern ]]; then covers=''; fi
    done
    [ -n "$covers" ] || continue
    if [ "$allows" = yes ]; then yes=1; else no=1; fi
  done <<<"$answer"
  if [ -n "$yes" ] && [ -z "$no" ]; then
    report ok "an event policy allows \`pull_request_target\` for $path"
  elif [ -n "$yes" ]; then
    report unknown "one event policy for $path allows \`pull_request_target\` and another does not: see Policy insights in the repository's Actions settings"
  else
    report problem "no active event policy allows \`pull_request_target\` for $path, so GitHub blocks it in a public repository. Fix: an admin creates the policy, see \"Public repositories\" in the merge queue guide"
  fi
}
policies

# 4. The workflow that tests a merge.
if [ -z "$test_workflow" ]; then
  report ok 'no `test-workflow` is set: nothing to check'
elif ! [[ "$test_workflow" =~ ^[A-Za-z0-9_.-]+\.ya?ml$ ]]; then
  report problem "\`test-workflow\` is not the file name of a workflow, such as ci.yml: '$test_workflow'"
elif get -H 'Accept: application/vnd.github.raw+json' \
  "$api/contents/.github/workflows/$test_workflow" >"$tmp/raw"; then
  # Only what is under `on:`.
  if tr -d '\r' <"$tmp/raw" | sed -E 's/(^|[[:space:]])#.*$//' |
    awk '/^["\047]?on["\047]?[[:space:]]*:/ { on = 1; print; next } /^[^][[:space:]{}-]/ { on = 0 } on' |
    grep -w workflow_dispatch >/dev/null; then
    report ok "$test_workflow is on the default branch and has \`workflow_dispatch\`"
  else
    report problem "$test_workflow has no \`workflow_dispatch\` trigger on the default branch. Fix: add it under \`on:\` there"
  fi
elif not_found && [ -n "$visibility" ]; then
  report problem "the \`test-workflow\` $test_workflow is not on the default branch. Fix: add .github/workflows/$test_workflow there, with a \`workflow_dispatch\` trigger"
else
  report unknown "whether $test_workflow is on the default branch with \`workflow_dispatch\`: $(why)"
fi

# The job names of a workflow, one a line. `?` for one that can't be known.
job_names() {
  awk '
    function flush() { if (job != "") print name; job = "" }
    /^[[:space:]]*$/ { next }
    /^jobs[[:space:]]*:/ { if ($0 !~ /^jobs[[:space:]]*:[[:space:]]*$/) print "?"; jobs = 1; seen = 1; next }
    /^[^[:space:]]/ { flush(); jobs = 0 }
    !jobs { next }
    {
      match($0, /^[[:space:]]*/); depth = RLENGTH
      line = substr($0, depth + 1); sub(/[[:space:]]+$/, "", line)
      if (!outer) outer = depth
      if (depth == outer) {
        flush(); inner = 0
        if (line !~ /:$/) { print "?"; next }
        job = line; sub(/[[:space:]]*:$/, "", job); gsub(/["\047]/, "", job); name = job
        next
      }
      if (!inner) inner = depth
      if (line ~ /^matrix[[:space:]]*:/ || line ~ /[{,][[:space:]]*matrix[[:space:]]*:/) print "?"
      if (depth != inner) next
      if (line ~ /^uses[[:space:]]*:/) print "?"
      if (line ~ /^name[[:space:]]*:/) {
        name = line; sub(/^name[[:space:]]*:[[:space:]]*/, "", name)
        if (name ~ /^["\047].*["\047]$/) name = substr(name, 2, length(name) - 2)
        if (name == "" || name ~ /^[|>]/ || index(name, "${{")) print "?"
      }
    }
    END { flush(); if (!seen) print "?" }' "$1"
}

# 5. The rules on the queue's branch, and the names of the required checks.
# GitHub Actions is the app 15368.
rules() {
  local answer type context app key="the workflow's own token can't pass it. Fix: push with a key that may bypass it, see \"Protected main\" in the merge queue guide, or remove the rule"
  if ! answer="$(get --paginate "$api/rules/branches/$(enc "$main")?per_page=100" --jq '.[]
      | if .type == "required_status_checks"
        then .parameters.required_status_checks[] | ["check", .context, (.integration_id // "-")]
        elif .type == "pull_request"
        then [.type, "-", "-"], (.parameters // {}
          | (select(.require_code_owner_review == true) | ["review", "owner", "-"]),
            (select(.require_last_push_approval == true) | ["review", "approval by someone who did not push last", "-"]),
            (select(.required_reviewers // [] | any(.minimum_approvals != 0)) | ["review", "approval by named reviewers", "-"]))
        else [.type, "-", "-"] end | @tsv')"; then
    report unknown "what the rulesets ask of \`$main\`: $(why)"
    return
  fi
  local found=''
  # rule TYPE WHAT
  rule() {
    if ! cut -f1 <<<"$answer" | grep -qxF "$1"; then
      report ok "no ruleset on \`$main\` $3"
    elif [ -z "$queue_file" ]; then
      report unknown "a ruleset on \`$main\` $3. Without the queue workflow it isn't known with which key the queue pushes"
    elif [ -n "$other_key" ]; then
      report unknown "a ruleset on \`$main\` $3. The queue workflow pushes with another key than its own token, and GitHub doesn't say here whether that key may bypass it"
    elif [ "$1" = check ] && [ -n "$test_workflow" ]; then
      report unknown "a ruleset on \`$main\` $3. The workflow's own token can't skip them: the push passes only if $test_workflow reports each of them on the commit it tests"
    else
      report problem "a ruleset on \`$main\` $3: $key"
    fi
  }
  rule pull_request - 'requires a pull request'
  # What `verify.sh` can and can't check of the reviews.
  if [ "$(set_in_queue verify-entries)" != false ]; then
    while IFS=$'\t' read -r type context app; do
      [ "$type" = review ] || continue
      if [ "$context" = owner ]; then
        report ok "a ruleset on \`$main\` requires a code owner's approval, which the queue checks with the CODEOWNERS file of \`$main\`. It sends a pull request back if it can't tell: for an owner that is an e-mail address, and for a team if the token may not see it"
      else
        report problem "a ruleset on \`$main\` requires $context, which the queue can't check, so it sends every pull request back. Fix: remove that from the rule"
      fi
    done < <(sort -u <<<"$answer")
  fi
  rule check - 'requires status checks'
  rule update - 'restricts updates'

  # Which jobs there are, and whether something else may report a check.
  local dynamic='' i
  : >"$tmp/jobs"
  for ((i = 1; i <= count; i++)); do
    job_names "$tmp/wf/$i" >>"$tmp/jobs"
    if grep -qE "write-all|(checks|statuses)['\"]?[[:space:]]*:[[:space:]]*['\"]?write" "$tmp/wf/$i"; then dynamic=1; fi
  done
  if [ -z "$listed" ] || [ -n "$unread" ] || [ "$count" = 0 ] || grep -qx '?' "$tmp/jobs"; then dynamic=1; fi
  while IFS=$'\t' read -r type context app; do
    [ "$type" = check ] || continue
    found=1
    if grep -qxF -e "$context" "$tmp/jobs"; then
      report ok "the required check \`$context\` is the name of a job in a workflow"
    elif [ "$app" = 15368 ] && [ -z "$dynamic" ]; then
      report problem "the required check \`$context\` must come from GitHub Actions, and no workflow on the default branch has a job of that name. Fix: correct the name in the ruleset, or add the job"
    else
      report unknown "which workflow reports the required check \`$context\`: no job has that name as written, but an app, a matrix, a reusable workflow or a step may report it"
    fi
  done <<<"$answer"
  [ -n "$found" ] || report ok 'no required check names to look for'
}
rules

# 6. The branch that `test-workflow` is run on.
branch_rules() {
  local sample=yonk-queue/0000000000000000000000000000000000000000 answer types bad='' maybe='' type
  if [ -z "$test_workflow" ]; then
    report ok 'the queue pushes no `yonk-queue/` branch without `test-workflow`'
    return
  fi
  if ! answer="$(get --paginate "$api/rules/branches/$(enc "$sample")?per_page=100" --jq '.[]
      | [.type, (.parameters.do_not_enforce_on_create // false)] | @tsv')"; then
    report unknown "whether a ruleset refuses the branches \`yonk-queue/<commit>\`: $(why)"
    return
  fi
  while IFS=$'\t' read -r type types; do
    case "$type" in
      creation | deletion | required_signatures | required_linear_history | pull_request) bad+="${bad:+, }$type" ;;
      required_status_checks) [ "$types" = true ] || bad+="${bad:+, }$type" ;;
      '' | non_fast_forward) ;;
      *) maybe+="${maybe:+, }$type" ;;
    esac
  done <<<"$answer"
  if [ -n "$bad" ] && [ -n "$queue_file" ] && [ -z "$other_key" ]; then
    report problem "a ruleset would refuse the queue's branches \`yonk-queue/<commit>\` ($bad). Fix: exclude \`yonk-queue/**\` from that ruleset"
  elif [ -n "$bad$maybe" ]; then
    report unknown "whether a ruleset refuses the branches \`yonk-queue/<commit>\`: they have the rules $bad${bad:+${maybe:+, }}$maybe. If a run can't push them, exclude \`yonk-queue/**\`"
  else
    report ok 'no ruleset refuses the branches `yonk-queue/<commit>`'
  fi
}
branch_rules

# 7. Classic branch protection, which takes administration rights to read.
report unknown "whether classic branch protection stops the push to \`$main\`: reading it takes administration rights. Look under Settings, Branches"

# 8. The queue ref, and a broken main.
if ! git ls-remote -- "$remote" refs/yonk/queue >/dev/null 2>"$tmp/err"; then
  report unknown "whether the queue can be read: git can't reach \`$remote\`: $(why). The job needs actions/checkout first"
elif status="$("$yonk" queue --remote "$remote" --main "$main" status 2>"$tmp/err")"; then
  report ok 'the queue (`refs/yonk/queue`) can be read'
  # Information: someone paused it on purpose.
  if paused="$(grep -m 1 '^the queue is paused' <<<"$status")"; then
    report ok "$paused. Queued pull requests keep their places; \`yonk queue resume\` ends the pause"
  fi
  if broken="$(grep -m 1 '^main is broken at ' <<<"$status")"; then
    report problem "the queue holds every pull request: $broken. Fix: repair \`$main\`, see \"When main is broken\" in the merge queue guide"
  else
    report ok "\`$main\` is not held as broken"
  fi
else
  report problem "the queue (\`refs/yonk/queue\`) can't be read: $(why)"
fi

[ "$problems" = 0 ]
