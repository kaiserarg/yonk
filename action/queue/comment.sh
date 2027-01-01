#!/usr/bin/env bash
# The queue's comment on a pull request: one per PR, updated in place. It also
# closes a pull request that landed as a squash commit.
#
# Everything comes in through the environment or a file, never an argument:
#
#   PR                  pull request number
#   STATE               `queued`, `landed` or `sent back`; the last one also
#                       for a PR that was taken out of the queue or refused.
#                       `trial` after a trial (`watch-only`): only the comment.
#                       `tried` changes nothing: it prints the head and the
#                       commit of main in the comment that a trial left, or
#                       nothing if the comment is not a trial's
#   BODY_FILE           Markdown file with the comment's text
#   LANDED_HEAD         with `landed`, the head that is on main as a squash
#                       commit: the pull request is closed if it is still its
#                       head, and the comment says so if it is not
#   LABEL               the queue label (default `queue`); `sent back` removes
#                       it, so adding it again queues the PR again
#   GH_TOKEN            token with `pull-requests: write` (or GITHUB_TOKEN)
#   GITHUB_REPOSITORY   owner/name        (set by GitHub Actions)
#   GITHUB_GRAPHQL_URL  the GraphQL API   (set by GitHub Actions)
#
# Needs bash and `gh`, nothing else. It always exits 0: a problem is a warning
# on stderr, because a failed comment or close must not stop the queue.
#
# GraphQL rather than REST: `viewerDidAuthor` finds our own comment whatever
# the token is (Actions, app or person), one request also reads the labels, and
# every value travels in the request body, on gh's stdin.
set +x # a caller's `bash -x` would print the token
set -uo pipefail
export LC_ALL=C # match bytes: the same on every runner, and faster

MARKER='<!-- yonk-queue-comment -->'
# The line above the text, so that it shows whose comment this is.
LOGO='<img src="https://raw.githubusercontent.com/kaiserarg/yonk/main/docs/social/icon.png" width="20" height="20" align="top" alt=""> **yonk**'

# A warning annotation. Escaped, so text from GitHub can't start a new workflow
# command.
warn() {
  local msg="$1"
  if [ -n "${token:-}" ]; then msg="${msg//"$token"/***}"; fi
  msg="${msg:0:600}"
  msg="${msg//'%'/%25}"
  msg="${msg//$'\r'/%0D}"
  msg="${msg//$'\n'/%0A}"
  printf '::warning title=yonk queue comment::%s\n' "$msg" >&2
}

# json VAR TEXT: set VAR to TEXT, which has no control characters but new lines
# and tabs, as a JSON string.
json() {
  local s="$2" bs='\' dq='"'
  s="${s//"$bs"/"$bs$bs"}"
  s="${s//"$dq"/"$bs$dq"}"
  s="${s//$'\n'/"${bs}n"}"
  s="${s//$'\t'/"${bs}t"}"
  printf -v "$1" '"%s"' "$s"
}

# clean VAR TEXT: set VAR to TEXT without what doesn't come back as it was sent:
# trailing white space, carriage returns, and the control characters (a test
# log's colors) that gh rewrites when it prints an answer.
clean() {
  local s="$2"
  s="${s//[$'\x01'-$'\x08'$'\x0b'-$'\x1f'$'\x7f']/}"
  s="${s//$'\xc2'[$'\x80'-$'\x9f']/}" # U+0080 to U+009F in UTF-8
  s="${s%"${s##*[![:space:]]}"}"
  printf -v "$1" '%s' "$s"
}

# graphql WHAT QUERY VARIABLES JQ: print what JQ selects from the answer, or
# warn that WHAT failed. A GraphQL error comes with status 200, so JQ runs only
# on an answer without `errors`. The token goes to gh in both variables: which
# one it reads depends on the host (github.com or an Enterprise server).
graphql() {
  local query err
  json query "$2"
  {
    err="$(GH_TOKEN="$token" GH_ENTERPRISE_TOKEN="$token" \
      GH_DEBUG='' DEBUG='' GH_PROMPT_DISABLED=1 GH_NO_UPDATE_NOTIFIER=1 \
      gh api "$url" --method POST --input - \
      --jq 'if .errors then error([.errors[].message] | join("; ")) else . end | '"$4" \
      <<<"{\"query\":$query,\"variables\":$3}" 2>&1 >&3 3>&-)"
  } 3>&1 || {
    warn "could not $1: ${err:-gh failed}"
    return 1
  }
}

token="${GH_TOKEN:-${GITHUB_TOKEN:-}}"
url="${GITHUB_GRAPHQL_URL:-https://api.github.com/graphql}"
pr="${PR:-}" state="${STATE:-}" label="${LABEL:-queue}" file="${BODY_FILE:-}"
repo="${GITHUB_REPOSITORY:-}" landed_head="${LANDED_HEAD:-}"

if ! [[ "$pr" =~ ^[1-9][0-9]{0,8}$ ]]; then
  warn "PR is not a pull request number: '$pr'"
  exit 0
fi
case "$state" in
  queued | landed | 'sent back' | trial | tried) ;;
  *)
    warn "STATE is '$state', not queued, landed or sent back"
    exit 0
    ;;
esac
if ! [[ "$repo" =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]]; then
  warn "GITHUB_REPOSITORY is not owner/name: '$repo'"
  exit 0
fi
if [ -z "$token" ]; then
  warn 'no token: set GH_TOKEN'
  exit 0
fi
if ! command -v gh >/dev/null; then
  warn 'gh is not installed'
  exit 0
fi

# Without a text there is no comment, but `sent back` still removes the label.
text=''
if [ "$state" = tried ]; then
  : # only reads
elif [ -f "$file" ] && [ -r "$file" ]; then
  { text="$(<"$file")"; } 2>/dev/null
  clean text "$text"
  [ -n "$text" ] || warn 'BODY_FILE is empty: no comment'
else
  warn "can't read BODY_FILE '$file': no comment"
fi

json owner_json "${repo%%/*}"
json name_json "${repo#*/}"
export YONK_QUEUE_LABEL="$label" # read by the jq program below

# Read page by page until our comment turns up.
pr_id='' label_id='' comment_id='' old='' cursor=null listed=''
while :; do
  page="$(graphql "read the comments of #$pr" \
    'query($owner: String!, $name: String!, $pr: Int!, $cursor: String) {
      repository(owner: $owner, name: $name) { pullRequest(number: $pr) {
        id
        labels(first: 100) { nodes { id name } }
        comments(first: 100, after: $cursor) {
          nodes { id body viewerDidAuthor }
          pageInfo { hasNextPage endCursor }
        }
      } }
    }' \
    "{\"owner\":$owner_json,\"name\":$name_json,\"pr\":$pr,\"cursor\":$cursor}" \
    '.data.repository.pullRequest
      | if . == null then error("no such pull request") else . end
      | ([.comments.nodes[] | select(.viewerDidAuthor and (.body | startswith("'"$MARKER"'")))][0]) as $own
      | .id,
        ([.labels.nodes[] | select((.name | ascii_downcase) == ($ENV.YONK_QUEUE_LABEL | ascii_downcase)) | .id][0] // ""),
        ($own.id // ""),
        (if .comments.pageInfo.hasNextPage then .comments.pageInfo.endCursor else "" end),
        ($own.body // "")')" || break
  {
    IFS= read -r pr_id
    IFS= read -r label_id
    IFS= read -r comment_id
    IFS= read -r next
    IFS= read -r -d '' old
  } <<<"$page"
  if [ -n "$comment_id" ] || [ -z "$next" ]; then
    listed=1
    break
  fi
  json cursor "$next"
done

# Only on the line after the marker: the text below it can quote a test log.
if [ "$state" = tried ]; then
  mark="${old#*$'\n'}"
  mark="${mark%%$'\n'*}"
  if [[ "${mark%$'\r'}" =~ ^'<!-- yonk-queue-trial '([0-9a-f]{40,64}\ [0-9a-f]{40,64})' -->'$ ]]; then
    printf '%s\n' "${BASH_REMATCH[1]}"
  fi
  exit 0
fi

# Set once the pull request has our comment, with the text of this run.
said=''

# Only with the whole list read: a comment we failed to see would be doubled.
if [ -n "$listed" ] && [ -n "$text" ]; then
  # A trial's mark stays on the line after the marker, where `tried` reads it.
  mark=''
  if [ "$state" = trial ] && [[ "$text" == '<!-- yonk-queue-trial '* ]]; then
    mark="${text%%$'\n'*}"$'\n'
    text="${text#*$'\n'}"
  fi
  body="$MARKER"$'\n'"$mark$LOGO"$'\n\n'"$text"
  clean old "$old"
  json body_json "$body"
  if [ -z "$comment_id" ]; then
    json id_json "$pr_id"
    comment_id="$(graphql "comment on #$pr" \
      'mutation($id: ID!, $body: String!) {
        addComment(input: {subjectId: $id, body: $body}) { commentEdge { node { id } } }
      }' "{\"id\":$id_json,\"body\":$body_json}" '.data.addComment.commentEdge.node.id')" &&
      said=1
  elif [ "$old" != "$body" ]; then
    json id_json "$comment_id"
    graphql "update the comment on #$pr" \
      'mutation($id: ID!, $body: String!) {
        updateIssueComment(input: {id: $id, body: $body}) { clientMutationId }
      }' "{\"id\":$id_json,\"body\":$body_json}" empty && said=1
  else
    said=1
  fi
fi

# GitHub doesn't see a squash commit as a merge, so close the pull request. Only
# after the comment says where it landed, and only if its head, read now, is the
# one that landed: commits pushed since are not on main.
if [ "$state" = landed ] && [ -n "$landed_head" ] && [ -n "$said" ] &&
  now="$(graphql "read the head of #$pr, so it stays open" \
    'query($owner: String!, $name: String!, $pr: Int!) {
      repository(owner: $owner, name: $name) { pullRequest(number: $pr) { id state headRefOid } }
    }' "{\"owner\":$owner_json,\"name\":$name_json,\"pr\":$pr}" \
    '.data.repository.pullRequest | .id, .state, .headRefOid')"; then
  {
    IFS= read -r pr_id
    IFS= read -r pr_state
    IFS= read -r head
  } <<<"$now"
  if [ "$pr_state" != OPEN ]; then
    : # closed already
  elif [ "$head" = "$landed_head" ]; then
    json id_json "$pr_id"
    graphql "close #$pr" \
      'mutation($id: ID!) {
        closePullRequest(input: {pullRequestId: $id}) { clientMutationId }
      }' "{\"id\":$id_json}" empty
  elif [ -n "$comment_id" ]; then
    json id_json "$comment_id"
    json body_json "$body"$'\n\n''This pull request stays open: its head is not the commit that landed, so it may have changes that are not on the main branch.'
    graphql "update the comment on #$pr" \
      'mutation($id: ID!, $body: String!) {
        updateIssueComment(input: {id: $id, body: $body}) { clientMutationId }
      }' "{\"id\":$id_json,\"body\":$body_json}" empty
  fi
fi

# After the comment, and even if that failed.
if [ "$state" = 'sent back' ] && [ -n "$label_id" ]; then
  json id_json "$pr_id"
  json label_json "$label_id"
  graphql "remove the label '$label' from #$pr" \
    'mutation($id: ID!, $labels: [ID!]!) {
      removeLabelsFromLabelable(input: {labelableId: $id, labelIds: $labels}) { clientMutationId }
    }' "{\"id\":$id_json,\"labels\":[$label_json]}" empty
fi
exit 0
