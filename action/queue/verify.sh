#!/usr/bin/env bash
# Confirm the entries of the queue with GitHub: the `--verify-cmd` of
# `yonk queue run`.
#
# The queue is a git ref that everyone who can push can write, so an entry
# proves nothing. This asks GitHub, for each one, whether it is an open pull
# request into the queue's branch, whose head is the entry's head, not from a
# fork (unless FORKS allows it), with the queue label added by someone who can
# push, and with the approvals that the branch requires.
#
# stdin   {"target":"main","entries":[{"pr":7,"head":"<commit>"}]}
# stdout  {"drop":[{"pr":7,"head":"<commit>","reason":"..."}]}
#
# The exit codes, and what the queue does then:
#
#   0   GitHub answered: the entries in `drop` are sent back, the others go on
#   75  GitHub could not be asked: nothing lands, nobody is sent back, and the
#       queue tries again
#   78  the setup is wrong, such as a missing permission: the queue stops, and
#       nobody is sent back
#
# Everything else comes in through the environment:
#
#   MAIN                the branch that pull requests land on
#   LABEL               the queue label (default `queue`)
#   FORKS               `true` lets pull requests from forks land
#   YONK_QUEUE_VERIFY_TOKEN  token with `pull-requests: read` (or GH_TOKEN), and
#                       `contents: read` to check code owners. Yonk gives it to
#                       this command and to no other
#   YONK_QUEUE_VERIFY_PAUSE  seconds before GitHub is asked again (default 2)
#   GITHUB_REPOSITORY   owner/name        (set by GitHub Actions)
#   GITHUB_API_URL      the REST API      (set by GitHub Actions)
#   GITHUB_GRAPHQL_URL  the GraphQL API   (set by GitHub Actions)
#
# One request reads all the pull requests, so that they are as they were at one
# moment. GitHub's own `reviewDecision` is asked for as well as the branch's
# rulesets, because this token can't read classic branch protection. If a ruleset
# requires a code owner's approval, `codeowners.sh` checks it with more requests,
# and only for the pull requests that nothing else is wrong with.
#
# Needs bash, awk and `gh`, nothing else.
set +x # a caller's `bash -x` would print the token
set -uo pipefail
export LC_ALL=C

token="${YONK_QUEUE_VERIFY_TOKEN:-${GH_TOKEN:-${GITHUB_TOKEN:-}}}"
repo="${GITHUB_REPOSITORY:-}"
api="${GITHUB_API_URL:-https://api.github.com}/repos/$repo"
pause="${YONK_QUEUE_VERIFY_PAUSE:-2}"
export MAIN="${MAIN:-main}" LABEL="${LABEL:-queue}" FORKS="${FORKS:-false}"
readonly unknown=75 bad_setup=78

# Say $1, as the last line of all, which the queue shows, and exit with $2.
# Without the token, and as one line that is no command for the runner.
die() {
  local msg="${1//[$'\x01'-$'\x1f'$'\x7f']/ }"
  if [ -n "$token" ]; then msg="${msg//"$token"/***}"; fi
  printf 'verify: %s\n' "${msg:0:600}" >&2
  exit "$2"
}

[[ "$repo" =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]] ||
  die "GITHUB_REPOSITORY is not owner/name: '$repo'" "$bad_setup"
[ -n "$token" ] || die 'no token: set YONK_QUEUE_VERIFY_TOKEN' "$bad_setup"
command -v gh >/dev/null || die 'gh is not installed' "$bad_setup"
tmp="$(mktemp -d)" || die 'no temporary directory' "$unknown"
trap 'rm -rf "$tmp"' EXIT
# shellcheck source=codeowners.sh
. "$(dirname "${BASH_SOURCE[0]}")/codeowners.sh" || die 'codeowners.sh is missing' "$bad_setup"

# github WHAT ARGS...: `gh api ARGS`, tried three times. The answer is left in
# $tmp/out. Returns 4 if GitHub says that there is no such thing, and 5 if the
# repository's plan doesn't have it; ends the script if it can't tell WHAT. The token goes to gh in both variables: which
# one it reads depends on the host.
github() {
  local what="$1" try reason
  shift
  for try in 1 2 3; do
    if GH_TOKEN="$token" GH_ENTERPRISE_TOKEN="$token" GH_DEBUG='' DEBUG='' \
      GH_PROMPT_DISABLED=1 GH_NO_UPDATE_NOTIFIER=1 \
      gh api -H 'X-GitHub-Api-Version: 2022-11-28' "$@" >"$tmp/out" 2>"$tmp/err"; then
      return 0
    fi
    reason="$(head -c 1500 "$tmp/err")"
    case "$reason" in
      # Before the others: it comes as a 403 too. Asking more makes it worse.
      *'rate limit'* | *'abuse detection'* | *'HTTP 429'*) break ;;
      *'HTTP 404'*) return 4 ;;
      # A private repository on a free plan: it can have no rules.
      *'Upgrade to GitHub '*'HTTP 403'*) return 5 ;;
      *'HTTP 4'[0-9][0-9]* | *'not accessible'* | *'Could not resolve to a Repository'*)
        die "the token can't read $what: $reason" "$bad_setup" ;;
    esac
    [ "$try" = 3 ] || sleep "$pause"
  done
  die "GitHub could not be asked about $what: ${reason:-no reason given}" "$unknown"
}

# Percent-encode $1 for one segment of a path.
encode() {
  local text="$1" out='' c i
  for ((i = 0; i < ${#text}; i++)); do
    c="${text:i:1}"
    case "$c" in
      [A-Za-z0-9._~-]) out+="$c" ;;
      *) printf -v c '%%%02X' "'$c"
         # Bytes over 127 come out negative.
         out+="%${c: -2}" ;;
    esac
  done
  printf '%s' "$out"
}

ENTRIES="$(cat)"
export ENTRIES
numbers="$(grep -oE '"pr": ?[0-9]+' <<<"$ENTRIES" | grep -oE '[0-9]+' | sort -nu)"
[ -n "$numbers" ] || die 'no entries on stdin' "$bad_setup"

# --- What the branch's rulesets require of a pull request's reviews: one line
# per rule, as several can apply. Each part counts if any rule asks for it.

approvals=0 REVIEWED=false HEAD_ONLY=false OWNERS=false last='' teams=''
# shellcheck disable=SC2016 # jq's variables, not the shell's
if github "the rules of \`$MAIN\`" --paginate "$api/rules/branches/$(encode "$MAIN")?per_page=100" --jq '
    def flag($name): .[$name] // false | if type == "boolean" then tostring else error("a rule is not as expected") end;
    if type != "array" then error("the rules are not a list") else .[] end
    | select(.type == "pull_request") | .parameters
    | if type != "object" then error("a rule has no parameters") else . end
    | [ (.required_approving_review_count // 0
          | if type == "number" then tostring else error("a rule is not as expected") end),
        flag("dismiss_stale_reviews_on_push"), flag("require_last_push_approval"),
        flag("require_code_owner_review"),
        (.required_reviewers // [] | any(.[]; .minimum_approvals != 0) | tostring) ]
    | join(" ")'; then
  while read -r count stale last_push owner reviewers; do
    [[ "$count" =~ ^[0-9]+$ ]] || die "the rules of \`$MAIN\` are not as expected" "$unknown"
    REVIEWED=true
    if [ "$count" -gt "$approvals" ]; then approvals="$count"; fi
    if [ "$stale" = true ] || [ "$last_push" = true ]; then HEAD_ONLY=true; fi
    if [ "$owner" = true ]; then OWNERS=true; fi
    if [ "$last_push" = true ]; then last='approval by someone who did not push last'; fi
    if [ "$reviewers" = true ]; then teams='approval by named reviewers'; fi
  done <"$tmp/out"
elif [ $? -ne 5 ]; then
  die "GitHub finds no rules of \`$MAIN\` in $repo, or the token may not see them" "$bad_setup"
fi
UNCHECKED=''
for what in "$last" "$teams"; do
  if [ -n "$what" ]; then UNCHECKED+="${UNCHECKED:+ and }$what"; fi
done
export APPROVALS="$approvals" REVIEWED HEAD_ONLY UNCHECKED

# --- The pull requests. Both lists are the last 100: one review of each person,
# and the label events.

# shellcheck disable=SC2016 # GraphQL variables, not the shell's
query='query($owner: String!, $name: String!) { repository(owner: $owner, name: $name) {'
for n in $numbers; do query+=" p$n: pullRequest(number: $n) { ...entry }"; done
query+=' } } fragment entry on PullRequest {
  number state headRefOid baseRefName isCrossRepository headRepository { id } reviewDecision
  author { login }
  labels(first: 100) { nodes { name } }
  timelineItems(last: 100, itemTypes: [LABELED_EVENT, UNLABELED_EVENT]) { nodes {
    __typename
    ... on LabeledEvent { label { name } actor { __typename login } }
    ... on UnlabeledEvent { label { name } }
  } }
  latestOpinionatedReviews(last: 100) {
    pageInfo { hasPreviousPage }
    nodes { state authorCanPushToRepository commit { oid } author { __typename login } }
  }
}'
query="${query//$'\n'/ }"

# One line per entry, with tabs between:
#   moved     `moved` if the only thing wrong may be that GitHub is behind
#   login     who added the label and has to be able to push; `-` to not ask
#   refusal   what to drop the entry for if they can't push
#   drop      what to drop the entry for anyway, or `-`
# and for one that may land, what the check of the code owners needs: its number,
# its head, its author, and the people whose approval counts.
# shellcheck disable=SC2016 # jq's variables, not the shell's
judge='
  if [.errors // [] | .[] | select(.type != "NOT_FOUND" or (.path | length) != 2)] != [] then
    error([.errors[].message] | join("; ")) else . end
  | .data.repository
  | if type != "object" then error("Could not resolve to a Repository") else . end
  | . as $pulls
  | $ENV.MAIN as $main | $ENV.LABEL as $label | ($label | ascii_downcase) as $wanted
  | ($ENV.APPROVALS | tonumber) as $needed
  | $ENV.ENTRIES | fromjson | .entries[] | . as $entry
  | def drop($why): {pr: $entry.pr, head: $entry.head, reason: $why} | tojson;
    if ($pulls | has("p\($entry.pr)")) then . else error("an answer without #\($entry.pr)") end
  | $pulls["p\($entry.pr)"] as $pull
  | if $pull == null then
      ["-", "-", "-", drop("there is no pull request #\($entry.pr) on GitHub")]
    elif $pull.number != $entry.pr then error("an answer about another pull request")
    elif $pull.state != "OPEN" then ["-", "-", "-", drop("the pull request is not open")]
    elif $pull.baseRefName != $main then
      ["-", "-", "-", drop("the pull request is not for the queue\u0027s branch, `\($main)`")]
    elif ($pull.headRefOid // "" | ascii_downcase) != ($entry.head | ascii_downcase) then
      ["moved", "-", "-", drop("the queued commit is not the head of the pull request")]
    elif ($pull.isCrossRepository != false or $pull.headRepository == null) and $ENV.FORKS != "true" then
      ["-", "-", "-", drop("this queue does not take forks")]
    elif [$pull.labels.nodes[].name | ascii_downcase | select(. == $wanted)] == [] then
      ["-", "-", "-", drop("the pull request does not have the `\($label)` label")]
    else
      ([$pull.timelineItems.nodes[] | select((.label.name // "" | ascii_downcase) == $wanted)] | last) as $event
      | if $event.__typename != "LabeledEvent" or ($event.actor.login // "") == "" then
          ["-", "-", "-", drop("GitHub does not say who added the `\($label)` label")]
        else
          # GraphQL leaves out what tells an app from the person of that name.
          ($event.actor | .login + (if .__typename == "Bot" then "[bot]" else "" end)) as $adder
          | [$pull.latestOpinionatedReviews.nodes[] | select(.authorCanPushToRepository == true)] as $reviews
          | [$reviews[] | select(.state == "CHANGES_REQUESTED")] as $objections
          | [$reviews[] | select(.state == "APPROVED")
              | select($ENV.HEAD_ONLY != "true"
                  or (.commit.oid // "" | ascii_downcase) == ($entry.head | ascii_downcase))] as $approvals
          | ($pull.author.login // "-" | ascii_downcase) as $author
          # The last one: an app can have the name of a person, and nobody
          # approves their own.
          | ["-", $adder,
              drop("\($adder | tojson) added the `\($label)` label but can\u0027t push to the repo"),
              (if $ENV.UNCHECKED != "" then
                drop("`\($main)` requires \($ENV.UNCHECKED), which the queue can\u0027t check")
              elif $ENV.REVIEWED == "true" and $objections != [] then
                drop("\($objections[0].author.login // "ghost" | tojson) asked for changes")
              elif $ENV.REVIEWED == "true" and ($approvals | length) < $needed then
                drop("it has \($approvals | length) of the \($needed) approvals that `\($main)` requires")
              elif $ENV.REVIEWED == "true" and $pull.latestOpinionatedReviews.pageInfo.hasPreviousPage != false then
                drop("it has more reviews than the queue can check")
              elif $pull.reviewDecision == null or $pull.reviewDecision == "APPROVED" then "-"
              elif $pull.reviewDecision == "CHANGES_REQUESTED" then
                drop("GitHub says that changes were requested")
              else drop("GitHub says that it still needs a review") end),
              ($entry.pr | tostring), $entry.head,
              $author, ([$approvals[].author | select(.__typename == "User") | .login
                  | ascii_downcase | select(. != $author)] | join(" "))]
        end
    end
  | join("\t")'

for look in 1 2 3; do
  github 'the queued pull requests' "${GITHUB_GRAPHQL_URL:-https://api.github.com/graphql}" \
    --method POST --input - --jq "$judge" \
    <<<"{\"query\":\"$query\",\"variables\":{\"owner\":\"${repo%%/*}\",\"name\":\"${repo#*/}\"}}" ||
    die 'GitHub has no GraphQL API at this address' "$bad_setup"
  # A push that was just made, such as a repair, takes GitHub a moment to see.
  if [ "$look" = 3 ] || ! grep -q '^moved' "$tmp/out"; then break; fi
  sleep "$pause"
done
mv "$tmp/out" "$tmp/judged"

drop='' judged=0
while IFS=$'\t' read -r _ login refusal why pr head author approvers; do
  judged=$((judged + 1))
  if [ "$login" != - ]; then
    [[ "$login" =~ ^[A-Za-z0-9_-]+(\[bot\])?$ ]] || die "a login is not valid: '$login'" "$unknown"
    # Asked once for each person.
    if ! [ -f "$tmp/can-$login" ]; then
      permission=none
      if github "whether $login can push" "$api/collaborators/$(encode "$login")/permission" \
        --jq '.permission | if type == "string" then . else error("no permission in the answer") end'; then
        permission="$(cat "$tmp/out")"
      fi
      printf '%s' "$permission" >"$tmp/can-$login"
    fi
    # GitHub reports the maintain role as `write`, and triage as `read`.
    case "$(cat "$tmp/can-$login")" in
      admin | write) ;;
      *) why="$refusal" ;;
    esac
  fi
  if [ "$why" = - ] && [ "$OWNERS" = true ] && ! owners_approved "$pr" "$head" "$author" "$approvers"; then
    json_string refusal "$refusal"
    why="{\"pr\":$pr,\"head\":\"$head\",\"reason\":$refusal}"
  fi
  if [ "$why" != - ]; then drop+="${drop:+,}$why"; fi
done <"$tmp/judged"

# A line for every entry, or something went wrong here.
[ "$judged" = "$(grep -oE '"pr": ?[0-9]+' <<<"$ENTRIES" | wc -l | tr -d ' ')" ] ||
  die 'the answer is not about every queued pull request' "$unknown"
printf '{"drop":[%s]}\n' "$drop"
