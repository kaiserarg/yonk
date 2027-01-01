#!/usr/bin/env bash
# Whether the code owners of a pull request's files approved it, for a branch
# whose ruleset requires that. Part of `verify.sh`, which sources this file: it
# uses `github`, `die`, `$tmp`, `$repo`, MAIN and HEAD_ONLY from there.
#
# The syntax is the one of GitHub's page "About code owners". What can't be
# told for certain is never taken for an approval.
#
# shellcheck disable=SC2154 # the variables of verify.sh
# Needs bash, awk and `gh`, nothing else.

# json_string VAR TEXT: set VAR to TEXT as a JSON string. TEXT has no control
# characters.
json_string() {
  local s="$2" bs='\' dq='"'
  s="${s//"$bs"/"$bs$bs"}"
  s="${s//"$dq"/"$bs$dq"}"
  printf -v "$1" '"%s"' "$s"
}

# owners_graphql WHAT QUERY VARIABLES JQ: leaves the answer in $tmp/out. QUERY
# has its quotes escaped for JSON, VARIABLES starts with a comma or is empty.
owners_graphql() {
  github "$1" "${GITHUB_GRAPHQL_URL:-https://api.github.com/graphql}" --method POST --input - --jq "$4" \
    <<<"{\"query\":\"${2//$'\n'/ }\",\"variables\":{\"owner\":\"${repo%%/*}\",\"name\":\"${repo#*/}\"$3}}" ||
    die 'GitHub has no GraphQL API at this address' "$bad_setup"
}

# Read CODEOWNERS once, from the tip of main on GitHub: the commit that the
# batch lands on, or git refuses the push and everything is asked again. Never
# from the pull request. The first line of $tmp/owners-state is
#   none            there is no such file
#   ok PATH         the text is in $tmp/codeowners
#   bad PATH: WHY   it can't be read
# shellcheck disable=SC2016 # GraphQL's and jq's variables, not the shell's
read_codeowners() {
  [ -f "$tmp/owners-state" ] && return
  local ref file='{ mode type object { ... on Blob { text byteSize isTruncated } } }'
  json_string ref "refs/heads/$MAIN"
  owners_graphql "CODEOWNERS of \`$MAIN\`" 'query($owner: String!, $name: String!, $ref: String!) {
    repository(owner: $owner, name: $name) { ref(qualifiedName: $ref) { target { ... on Commit {
      a: file(path: \".github/CODEOWNERS\") '"$file"'
      b: file(path: \"CODEOWNERS\") '"$file"'
      c: file(path: \"docs/CODEOWNERS\") '"$file"' } } } } }' ",\"ref\":$ref" '
    if (.errors // []) != [] then error([.errors[].message] | join("; ")) else . end
    | .data.repository.ref.target
    | if type != "object" or ([has("a", "b", "c")] | all | not) then error("no CODEOWNERS in the answer") else . end
    | [[".github/CODEOWNERS", .a], ["CODEOWNERS", .b], ["docs/CODEOWNERS", .c]]
    | map(select(.[1] != null)) | first // null
    | if . == null then "none" else
        .[0] as $path | .[1] as $file | $file.object as $blob
        # 100644 and 100755 in octal. A link holds the path of another file, which would read as a pattern.
        | if $file.type != "blob" or ($file.mode != 33188 and $file.mode != 33261) then "bad \($path): it is not a plain file"
          elif $blob.byteSize >= 3000000 then "bad \($path): it is over the 3 MB that GitHub reads"
          elif $blob.isTruncated != false or ($blob.text | type) != "string" then "bad \($path): GitHub doesn\u0027t show all of its text"
          else "ok \($path)\n\($blob.text)" end
      end'
  sed 1d "$tmp/out" >"$tmp/codeowners" && head -n 1 "$tmp/out" >"$tmp/owners-state" ||
    die 'CODEOWNERS could not be saved' "$unknown"
}

# Set `refusal` and return 1 if the list of files of pull request $1 at head $2
# can't be known. Else $tmp/files has a line for each name: `f NAME`, or
# `x NAME` with a name that can't be compared. A renamed file has two.
# shellcheck disable=SC2016
read_files() {
  local pr="$1" cursor=null pages=0 count=0 total='' line more
  # gh writes a control character as ^ and a letter.
  local name='def name: (if (explode | any(. < 32 or . == 127 or . == 65533)) or test("\\^[?-_]") then "x \(@json)" else "f \(.)" end);'
  : >"$tmp/files"
  while [ "$cursor" != '' ]; do
    # Each answer has the head in it, so that all pages are about one commit.
    HEAD="$2" owners_graphql "the files of #$pr" 'query($owner: String!, $name: String!, $pr: Int!, $after: String) {
      repository(owner: $owner, name: $name) { pullRequest(number: $pr) {
        headRefOid baseRefName changedFiles
        files(first: 100, after: $after) { pageInfo { hasNextPage endCursor } nodes { path changeType } } } } }' \
      ",\"pr\":$pr,\"after\":$cursor" "$name"'
      if (.errors // []) != [] then error([.errors[].message] | join("; ")) else . end
      | .data.repository.pullRequest
      | if (.headRefOid // "" | ascii_downcase) != ($ENV.HEAD | ascii_downcase) or .baseRefName != $ENV.MAIN then "moved"
        else
          "\(.changedFiles) \(if .files.pageInfo.hasNextPage then .files.pageInfo.endCursor | tojson else "" end)",
          (.files.nodes // [] | .[] | select(. != null) | (if .changeType == "RENAMED" then "r" else "-" end) + (.path | name))
        end'
    { IFS= read -r line; cat >"$tmp/page"; } <"$tmp/out"
    if [ "$line" = moved ]; then
      refusal='the pull request changed while its files were read'
      return 1
    fi
    total="${line%% *}" cursor="${line#* }"
    [[ "$total" =~ ^[0-9]+$ ]] && [[ "$cursor" =~ ^(\"[A-Za-z0-9+/=:_-]+\")?$ ]] ||
      die "the files of #$pr are not as expected" "$unknown"
    more="$(wc -l <"$tmp/page")"
    count=$((count + more)) pages=$((pages + 1))
    cat "$tmp/page" >>"$tmp/files" || die 'the files could not be saved' "$unknown"
    # GitHub lists 3000 files at most.
    if [ "$total" -gt 3000 ] || [ "$pages" -ge 40 ]; then break; fi
  done
  if [ "$total" != "$count" ] || [ "$cursor" != '' ]; then
    refusal="can't tell who owns its $total files: GitHub doesn't list them all"
    return 1
  fi
  # GraphQL has only the new name of a renamed file. The address of each file in
  # the REST answer ends with the head.
  if grep -q '^r' "$tmp/files"; then
    HEAD="$2" github "the renamed files of #$pr" --paginate "$api/pulls/$pr/files?per_page=100" --jq "$name"'
      .[] | select(.status == "renamed")
      | select((.contents_url | split("?ref=") | last | ascii_downcase) == ($ENV.HEAD | ascii_downcase))
      | "r\(.filename | name)", "-\(.previous_filename | name)"' ||
      die "GitHub finds no files of #$pr" "$unknown"
    mv "$tmp/out" "$tmp/renamed"
    # Every one of them, or an old name is missing.
    if [ "$(grep '^r' "$tmp/files" | sort)" != "$(grep '^r' "$tmp/renamed" | sort)" ]; then
      refusal="can't tell who owns its renamed files: GitHub doesn't say what each was called"
      return 1
    fi
    cat "$tmp/renamed" >>"$tmp/files" || die 'the files could not be saved' "$unknown"
  fi
  cut -c 2- "$tmp/files" | sort -u >"$tmp/names" && mv "$tmp/names" "$tmp/files" ||
    die 'the files could not be saved' "$unknown"
}

# For each rule of $tmp/codeowners that owns one of $tmp/files, with tabs
# between: `owned`, its owners, and the first of its files. For files whose
# owner can't be told: `line N` or `name`, `-`, and the first of them.
match_owners() {
  awk '
    # The regular expression for a pattern, or "" for one that is not clear.
    function regex(p,   seg, n, i, j, c, dir, out) {
      if (p ~ /^!/ || p == "/" || p ~ /\/\// || p ~ /\*\*\*/ || p ~ /(^|\/)\*\*\/$/) return ""
      if (index(p, "[") || index(p, "]") || index(p, "\\") || index(p, "#")) return ""
      dir = sub(/\/$/, "", p)
      if (p ~ /\//) sub(/^\//, "", p)
      else p = "**/" p
      n = split(p, seg, "/")
      out = "^"
      for (i = 1; i <= n; i++) {
        if (seg[i] == "**") { out = out (i < n ? "(.*/)?" : ".+"); continue }
        for (j = 1; j <= length(seg[i]); j++) {
          c = substr(seg[i], j, 1)
          if (c == "*") out = out "[^/]*"
          else if (c == "?") out = out "[^/]"
          else if (c == "^") out = out "\\^"
          else out = out "[" c "]"
        }
        if (i < n) out = out "/"
      }
      if (dir) return out "/.+$"
      # As GitHub says, `docs/*` is not for what is in folders of docs.
      if (seg[n] == "*" || seg[n] == "**") return out "$"
      return out "(/.+)?$"
    }
    FILENAME == ARGV[1] {
      sub(/\r$/, "")
      if ($0 ~ /^[ \t]*(#.*)?$/) next
      rules++; at[rules] = FNR; re[rules] = ""
      # White space that is not for certain white space to GitHub, characters
      # that got lost, and control characters as gh writes them.
      sub(/[ \t]+#.*$/, ""); sub(/[ \t]+$/, "")
      if ($0 ~ /^[ \t]/ || $0 ~ /[\001-\010\013-\037\177]/ || $0 ~ /\^[?-_]/) next
      if (index($0, "\302\240") || index($0, "\342\200") || index($0, "\343\200\200") ||
          index($0, "\357\273\277") || index($0, "\357\277\275")) next
      n = split($0, word, /[ \t]+/)
      list = ""
      for (i = 2; i <= n; i++) {
        if (word[i] !~ /^@[A-Za-z0-9_-]+(\/[A-Za-z0-9._-]+)?$/ && word[i] !~ /^[^@"\\]+@[^@"\\]+$/) next
        list = list (i > 2 ? " " : "") word[i]
      }
      owners[rules] = list; re[rules] = regex(word[1])
      next
    }
    /^x / { if (!odd++) print "name\t-\t" substr($0, 3); next }
    { file[++left] = substr($0, 3) }
    END {
      # The last line that matches counts, so from the end. A line that is not
      # clear may be for every file that no later line is for.
      for (r = rules; r > 0 && left; r--) {
        if (re[r] == "") { print "line " at[r] "\t-\t" file[1]; exit }
        kept = 0; first = ""
        for (i = 1; i <= left; i++) {
          if (file[i] !~ re[r]) file[++kept] = file[i]
          else if (first == "") first = file[i]
        }
        left = kept
        if (first != "" && owners[r] != "") print "owned\t" owners[r] "\t" first
      }
    }' "$tmp/codeowners" "$tmp/files" >"$tmp/owned" || die 'awk could not read CODEOWNERS' "$unknown"
}

# The teams, as org/team, on whose behalf pull request $1 was approved at head
# $2, one per line in $tmp/teams. Only approvals that count, and none by the
# author. The line `?` if GitHub doesn't show all of that. A request of its own:
# a token that may not see a team gets no review at all with it.
# shellcheck disable=SC2016
read_teams() {
  HEAD="$2" owners_graphql "the reviewers' teams of #$1" 'query($owner: String!, $name: String!, $pr: Int!) {
    repository(owner: $owner, name: $name) { pullRequest(number: $pr) {
      headRefOid author { login }
      latestOpinionatedReviews(last: 100) { nodes {
        state authorCanPushToRepository commit { oid } author { __typename login }
        onBehalfOf(first: 100) { pageInfo { hasNextPage } nodes { combinedSlug } } } } } } }' ",\"pr\":$1" '
    ([.errors // [] | .[] | .type // ""]) as $errors
    | if $errors - ["FORBIDDEN", "INSUFFICIENT_SCOPES", "NOT_FOUND"] != [] then
        error([.errors[].message] | join("; ")) else . end
    | (if $errors != [] then "?" else empty end),
      (.data.repository.pullRequest // {} | (.author.login // "" | ascii_downcase) as $author
        | if (.headRefOid // "" | ascii_downcase) != ($ENV.HEAD | ascii_downcase) then "?" else
            .latestOpinionatedReviews.nodes // [null] | .[]
            | if . == null then "?"
              elif .state == "APPROVED" and .authorCanPushToRepository == true
                and .author.__typename == "User" and (.author.login | ascii_downcase) != $author
                and ($ENV.HEAD_ONLY != "true" or (.commit.oid // "" | ascii_downcase) == ($ENV.HEAD | ascii_downcase))
              then .onBehalfOf
                | (if .pageInfo.hasNextPage != false then "?" else empty end),
                  (.nodes // [null] | .[] | .combinedSlug // "?" | ascii_downcase)
              else empty end
          end)'
  mv "$tmp/out" "$tmp/teams"
}

# owners_approved PR HEAD AUTHOR LOGINS: whether each file of the pull request
# that has code owners has the approval of one. LOGINS are the people whose
# approval counts, in lower case and with a space between. If not, `refusal`
# says why.
owners_approved() {
  local pr="$1" head="$2" author="$3" logins=" $4 " state path kind list file owner lower
  local ok team mail own shown shown_count asked=''
  refusal=''
  read_codeowners
  state="$(cat "$tmp/owners-state")"
  case "$state" in
    none) return 0 ;;
    'ok '*) path="${state#ok }" ;;
    'bad '*) refusal="can't tell who owns its files, from ${state#bad }"; return 1 ;;
    *) die 'CODEOWNERS is not as expected' "$unknown" ;;
  esac
  read_files "$pr" "$head" || return 1
  match_owners
  while IFS=$'\t' read -r kind list file; do
    case "$kind" in
      owned) ;;
      name) refusal="can't tell who owns \`$file\`: its name has characters that can't be compared"; return 1 ;;
      *) refusal="can't tell who owns \`$file\`: $kind of \`$path\` can't be understood"; return 1 ;;
    esac
    ok='' team='' mail='' own='' shown='' shown_count=0
    # No owner has a character that the shell expands but in an e-mail address.
    set -f
    for owner in $list; do
      lower="$(tr '[:upper:]' '[:lower:]' <<<"${owner#@}")"
      shown_count=$((shown_count + 1))
      if [ "$shown_count" -le 3 ]; then shown+="${shown:+ or }\`$owner\`"; fi
      case "$owner" in
        @*/*)
          if [ -z "$asked" ]; then read_teams "$pr" "$head"; asked=1; fi
          if grep -qxF -e "$lower" "$tmp/teams"; then ok=1; fi
          team=1 ;;
        @*)
          if [[ "$logins" == *" $lower "* ]]; then ok=1; fi
          if [ "$lower" = "$author" ]; then own=1; fi ;;
        *) mail=1 ;;
      esac
    done
    set +f
    [ -z "$ok" ] || continue
    if [ "$shown_count" -gt 3 ]; then shown+=" or $((shown_count - 3)) more"; fi
    if [ -n "$mail" ]; then
      refusal="can't tell if $shown approved \`$file\`: an e-mail address doesn't say whose review it is"
    elif [ -n "$team" ] && grep -qxF '?' "$tmp/teams"; then
      refusal="can't tell if $shown approved \`$file\`: GitHub doesn't show the reviewers' teams"
    else
      refusal="it needs the approval of code owner $shown for \`$file\`${own:+ (not by its author)}"
    fi
    return 1
  done <"$tmp/owned"
  return 0
}
