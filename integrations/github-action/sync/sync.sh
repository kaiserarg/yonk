#!/usr/bin/env bash
# Yonk sync: re-merge the base into every open PR labelled $LABEL with
# `yonk sync-pr`, which pushes only a clean, checked merge (never forced).
# Fork PRs are skipped (their branches aren't on this remote). On a conflict,
# one comment on the PR lists the conflicted files and, from each file's
# conflict packet, the conflicted entities (kind, name, how each side changed
# them) and both sides' intents; later runs update it, and delete it once
# the PR merges cleanly again (merged and pushed, or already up to date).
#
# Env: YONK (the yonk binary), LABEL (default yonk-sync), GH (default gh),
# REMOTE (default origin). Needs a checkout whose credentials can push, and
# a GH_TOKEN that can read PRs and write PR comments.
# Exit: 0 unless listing the PRs failed; per-PR problems are warnings.
set -uo pipefail

YONK=${YONK:-yonk}
LABEL=${LABEL:-yonk-sync}
GH=${GH:-gh}
REMOTE=${REMOTE:-origin}
MARKER='<!-- yonk-sync -->'
LOGO='<img src="https://raw.githubusercontent.com/kaiserarg/yonk/main/docs/social/icon.png" width="20" height="20" align="top" alt="">'

prs=$("$GH" pr list --label "$LABEL" --state open --limit 200 \
  --json number,headRefName,baseRefName,isCrossRepository) || {
  echo "::error title=yonk sync::could not list the open PRs labelled $LABEL"
  exit 1
}

# Post or update the one yonk-sync comment on PR $1 with the body in file $2.
comment() {
  local pr=$1 body=$2 id
  id=$("$GH" api --paginate "repos/{owner}/{repo}/issues/$pr/comments?per_page=100" \
    --jq ".[] | select(.body | contains(\"$MARKER\")) | .id" 2>/dev/null | tail -n 1) || id=
  if [ -n "$id" ]; then
    "$GH" api -X PATCH "repos/{owner}/{repo}/issues/comments/$id" -F "body=@$body" >/dev/null
  else
    "$GH" pr comment "$pr" --body-file "$body" >/dev/null
  fi || echo "::warning title=yonk sync::could not comment on #$pr"
}

# Delete the yonk-sync comment(s) on PR $1: the conflict they report is gone.
# A PR that never conflicted has none, and only the listing call is made.
uncomment() {
  local pr=$1 ids id
  ids=$("$GH" api --paginate "repos/{owner}/{repo}/issues/$pr/comments?per_page=100" \
    --jq ".[] | select(.body | startswith(\"$MARKER\")) | .id" 2>/dev/null) || {
    echo "::warning title=yonk sync::could not list the comments on #$pr"
    return 0
  }
  for id in $ids; do
    case "$id" in *[!0-9]*) continue ;; esac
    if "$GH" api -X DELETE "repos/{owner}/{repo}/issues/comments/$id" >/dev/null; then
      echo "#$pr: deleted the stale yonk-sync conflict comment"
    else
      echo "::warning title=yonk sync::could not delete the stale comment on #$pr"
    fi
  done
}


n=$(jq length <<<"$prs")
for ((i = 0; i < n; i++)); do
  pr=$(jq -r ".[$i].number" <<<"$prs")
  head=$(jq -r ".[$i].headRefName" <<<"$prs")
  base=$(jq -r ".[$i].baseRefName" <<<"$prs")
  if [ "$(jq -r ".[$i].isCrossRepository" <<<"$prs")" = true ]; then
    echo "#$pr ($head): skipped, a fork PR"
    continue
  fi
  out=$("$YONK" sync-pr "$head" --base "$base" --remote "$REMOTE" --json)
  outcome=$(jq -r '.outcome // "error"' <<<"$out" 2>/dev/null)
  outcome=${outcome:-error}
  message=$(jq -r '.message // ""' <<<"$out" 2>/dev/null)
  echo "#$pr ($head): $outcome${message:+, $message}"
  case "$outcome" in
    merged | up-to-date)
      uncomment "$pr"
      ;;
    conflict)
      body=$(mktemp)
      {
        echo "$MARKER"
        echo "$LOGO **Yonk sync:** \`$base\` no longer merges cleanly into this branch, even with Yonk's function-level merge, so nothing was pushed. Conflicted files:"
        echo
        # Each file, then its packet summary: the conflicted entities and
        # why each side changed the file (ours is this branch, theirs $base).
        jq -r --arg base "$base" '
          # One line of text: no newlines, no backticks to break the
          # markdown, and no @mention pings from a commit subject.
          def one: tostring | gsub("[\r\n]+"; " ") | gsub("`"; "\u0027") | gsub("@"; "@\u200b");
          def some: . != null and . != "";
          (.packets // []) as $packets
          | .conflicts[] as $path
          | "- `\($path)`",
            ($packets[] | select(.path == $path)
             | ((.entities // [])[]
                | "  - \(.kind // "entity") `\(.name | one)`: this branch \(.ours // "changed") it, `\($base)` \(.theirs // "changed") it"),
               (select((.intent.ours | some) or (.intent.theirs | some))
                | "  - Intent: this branch \"\(if .intent.ours | some then .intent.ours | one else "unknown" end)\"; `\($base)` \"\(if .intent.theirs | some then .intent.theirs | one else "unknown" end)\""))
        ' <<<"$out"
        echo
        echo "To fix: \`yonk sync --onto $base\` on this branch, then \`yonk conflicts\` and \`yonk resolve\`, and push."
      } >"$body"
      comment "$pr" "$body"
      rm -f "$body"
      ;;
    breaks)
      echo "::warning title=yonk sync::#$pr: $message"
      ;;
    error)
      echo "::warning title=yonk sync::#$pr: ${message:-yonk sync-pr failed}"
      ;;
  esac
done
exit 0
