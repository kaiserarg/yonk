#!/usr/bin/env bash
# Reads the reviews of the queued pull requests from GitHub, for the `review`
# rules of `.yonk/policy.json`, and prints one JSON object per pull request and
# line. `yonk queue run --reviews` decides what counts as an approval.
#
# A step of its own, before the queue: the queue runs the pull requests' code,
# which must not have the token in its environment. Everything comes in through
# the environment:
#
#   YONK                the yonk binary
#   MAIN, REMOTE        the branch that pull requests land on, and its remote
#   GH_TOKEN            token with `pull-requests: read` (or GITHUB_TOKEN)
#   GITHUB_REPOSITORY   owner/name        (set by GitHub Actions)
#   GITHUB_GRAPHQL_URL  the GraphQL API   (set by GitHub Actions)
#
# It always exits 0: what can't be read is a warning on stderr and is left out,
# and a pull request that is left out waits.
set +x # a caller's `bash -x` would print the token
set -uo pipefail
export LC_ALL=C

token="${GH_TOKEN:-${GITHUB_TOKEN:-}}"

# A warning annotation. Escaped, so text from GitHub can't start a new workflow
# command.
warn() {
  local msg="$1"
  if [ -n "$token" ]; then msg="${msg//"$token"/***}"; fi
  msg="${msg:0:600}"
  msg="${msg//'%'/%25}"
  msg="${msg//$'\r'/%0D}"
  msg="${msg//$'\n'/%0A}"
  printf '::warning title=yonk queue reviews::%s\n' "$msg" >&2
}

# Most repositories have no such rule: ask nothing then. If this can't tell, the
# rule's pull requests are left out, and wait.
if ! git fetch --quiet --no-tags "$REMOTE" "refs/heads/$MAIN"; then
  warn "can't read $MAIN"
  exit 0
fi
git cat-file blob FETCH_HEAD:.yonk/policy.json 2>/dev/null |
  grep '"review"' >/dev/null || exit 0

if ! "$YONK" queue --remote "$REMOTE" --main "$MAIN" status >/dev/null; then
  warn "can't read the queue"
  exit 0
fi
state="$(git show-ref --verify --hash refs/yonk/queue 2>/dev/null)" || exit 0 # nothing was ever queued
# yonk writes one field per line, `entries` before `splits`, and no string holds
# a line break.
prs="$(git cat-file blob "$state:queue.json" |
  sed -n '1,/^  "splits"/s/^ *"pr": \([0-9][0-9]*\),*$/\1/p')"

repo="${GITHUB_REPOSITORY:-}"
if ! [[ "$repo" =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]]; then
  warn "GITHUB_REPOSITORY is not owner/name: '$repo'"
  exit 0
fi
if [ -z "$token" ]; then
  warn 'no token: set GH_TOKEN'
  exit 0
fi

# `latestOpinionatedReviews` has one review of each person: their last one that
# approves, asks for changes, or was dismissed.
# shellcheck disable=SC2016 # GraphQL variables, not the shell's
query='query($owner: String!, $name: String!, $pr: Int!) {
  repository(owner: $owner, name: $name) { pullRequest(number: $pr) {
    number
    headRefOid
    author { __typename login }
    latestOpinionatedReviews(last: 100) { nodes {
      state
      authorCanPushToRepository
      commit { oid }
      author { __typename login }
    } }
  } }
}'
query="${query//$'\n'/ }"

for pr in $prs; do
  # A GraphQL error comes with status 200, so look for `errors` too. The token
  # goes to gh in both variables: which one it reads depends on the host.
  if answer="$(GH_TOKEN="$token" GH_ENTERPRISE_TOKEN="$token" \
    GH_DEBUG='' DEBUG='' GH_PROMPT_DISABLED=1 GH_NO_UPDATE_NOTIFIER=1 \
    gh api "${GITHUB_GRAPHQL_URL:-https://api.github.com/graphql}" --method POST --input - \
    --jq 'if .errors then error([.errors[].message] | join("; ")) else . end
      | .data.repository.pullRequest
      | if . == null then error("no such pull request") else tojson end' \
    <<<"{\"query\":\"$query\",\"variables\":{\"owner\":\"${repo%%/*}\",\"name\":\"${repo#*/}\",\"pr\":$pr}}" 2>&1)"; then
    printf '%s\n' "$answer"
  else
    warn "could not read the reviews of #$pr, so it waits if a rule asks for one: ${answer:-gh failed}"
  fi
done
exit 0
