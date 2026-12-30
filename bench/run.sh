#!/usr/bin/env bash
# Public benchmark for Yonk: clone the repos in bench/repos.toml, replay their
# past merges with `yonk bench --json`, and aggregate the results.
#
#   bench/run.sh [--repos N] [--only NAME,NAME] [--jobs N] [--limit N]
#                [--config FILE] [--work DIR] [--out FILE] [--markdown FILE]
#                [--yonk PATH] [--prune] [--why]
#                [--tools LIST] [--weave PATH] [--mergiraf PATH] [--corpus]
#                [--filter SPEC]
#
#   --repos N      only the first N repos of the config
#   --only LIST    only these repos (comma-separated `name`s)
#   --jobs N       passed to `yonk bench --jobs`; only for a yonk that has the flag
#                  (main does not yet, bead yonk-5nv). Default: not passed
#   --limit N      cap merges per repo below the config's max_merges
#   --config FILE  default bench/repos.toml
#   --work DIR     clones and per-repo outputs (default bench/work, git-ignored);
#                  existing clones are reused, so a rerun is offline
#   --out FILE     default bench/results.json
#   --markdown FILE  default bench/results.md
#   --yonk PATH    the yonk binary (default: $YONK_BIN, else `cargo build --release`)
#   --prune        delete each repo's clone right after its run (keeps disk use
#                  to one clone at a time; a rerun then clones again)
#   --why          pass `--why` to `yonk bench`: every file Yonk leaves
#                  conflicted gets one reason, and aggregate.py sums the
#                  reasons (all files, and code files under `why.code`)
#   --tools LIST   merge tools to run on every repo, comma-separated, from
#                  git, yonk, weave, mergiraf (default: yonk). git is the
#                  baseline every run already replays; yonk is plain `yonk
#                  bench`; weave and mergiraf run through `yonk bench --driver`
#                  (bench/tools.sh says how to install them). A tool that is not
#                  installed is skipped with a note in the results, never a
#                  failure. With more than yonk, results gain a per-tool table
#                  (`tools` in the JSON); with yonk alone they are as before
#   --weave PATH, --mergiraf PATH
#                  the tool's binary (default: `weave-driver`, `mergiraf` on PATH)
#   --corpus       replay the agent-PR corpus: same as
#                  --config bench/agent-prs/corpus.toml. --config also takes
#                  any file in the corpus format (`[[merge]]` entries). Each
#                  repo of the corpus is cloned, the listed merges and sides
#                  it lacks are fetched (a squash merge's PR side from
#                  refs/pull/<pr>/head), and `yonk bench --merges` replays
#                  exactly those merges. A side that can't be fetched makes
#                  that merge a skipped one, never a failed run
#   --filter SPEC  clone with `git clone --filter=SPEC`, such as blob:none: a
#                  partial clone keeps the full history (merge bases still
#                  resolve) but fetches file contents only when a replay
#                  reads them. For big repos (vscode, next.js) on a small
#                  disk; `yonk bench` then reaches the network through git's
#                  lazy fetch, so such a rerun is not offline
#
# Only this script touches the network (git clone/fetch). `yonk bench` itself
# runs offline on the local clone. Needs git, bash and python3 (3.11+).
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/.." && pwd)"
config="$here/repos.toml"
work="$here/work"
out="$here/results.json"
md="$here/results.md"
yonk="${YONK_BIN:-}"
jobs=""
limit=""
prune=""
why=""
tools="yonk"
weave=""
mergiraf=""
filter=""
select=()

usage() { sed -n '2,51p' "$0" | sed 's/^# \{0,1\}//'; }

while [ $# -gt 0 ]; do
  case "$1" in
    --repos) select+=(--repos "$2"); shift 2 ;;
    --only) select+=(--only "$2"); shift 2 ;;
    --jobs) jobs="$2"; shift 2 ;;
    --limit) limit="$2"; shift 2 ;;
    --config) config="$2"; shift 2 ;;
    --work) work="$2"; shift 2 ;;
    --out) out="$2"; shift 2 ;;
    --markdown) md="$2"; shift 2 ;;
    --yonk) yonk="$2"; shift 2 ;;
    --prune) prune=1; shift ;;
    --why) why=1; shift ;;
    --tools) tools="$2"; shift 2 ;;
    --weave) weave="$2"; shift 2 ;;
    --mergiraf) mergiraf="$2"; shift 2 ;;
    --corpus) config="$here/agent-prs/corpus.toml"; shift ;;
    --filter) filter="$2"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "run.sh: unknown argument: $1" >&2; usage >&2; exit 2 ;;
  esac
done

agg() { python3 -I "$here/aggregate.py" "$@"; }

if [ -z "$yonk" ]; then
  (cd "$root" && cargo build --release -p yonk --quiet)
  yonk="$root/target/release/yonk"
fi
yonk="$(cd "$(dirname "$yonk")" && pwd)/$(basename "$yonk")"
yonk_version="$("$yonk" --version 2>/dev/null || echo unknown)"

mkdir -p "$work"
work="$(cd "$work" && pwd)"
list="$(agg list "$config" "${select[@]}")"

# Resolve the tools once: TOOL<TAB>CMD for each one that runs (an empty CMD
# for yonk, Yonk's own engine), and $work/tools.json, read by aggregate.py,
# with every tool's status, driver line, version and skip note.
tool_args=()
[ -n "$weave" ] && tool_args+=(--weave "$weave")
[ -n "$mergiraf" ] && tool_args+=(--mergiraf "$mergiraf")
runs=""
tools_json="[]"
seen=","
IFS=',' read -r -a tool_list <<<"$tools"
for t in "${tool_list[@]}"; do
  t="${t//[[:space:]]/}"
  [ -n "$t" ] || continue
  case "$seen" in *",$t,"*) continue ;; esac
  seen+="$t,"
  rc=0
  driver="$(bash "$here/tools.sh" driver "$t" "${tool_args[@]}")" || rc=$?
  case "$rc" in
    0) status=ok; note=""
       version="$(bash "$here/tools.sh" version "$t" "${tool_args[@]}")"
       [ "$t" = yonk ] && version="$yonk_version"
       [ "$t" = git ] || runs+="$t"$'\t'"$driver"$'\n' ;;
    3) status=skipped; note="${driver#skipped: }"; driver=""; version=""
       echo "== $t: $note" >&2 ;;
    *) exit 2 ;;
  esac
  tools_json="$(python3 -I -c '
import json, sys
doc = json.loads(sys.argv[1])
name, status, driver, version, note = sys.argv[2:7]
doc.append({"name": name, "status": status, "driver": driver or None,
            "version": version or None, "note": note or None})
print(json.dumps(doc))' "$tools_json" "$t" "$status" "$driver" "$version" "$note")"
done
printf '%s\n' "$tools_json" >"$work/tools.json"

# Clone (or reuse) the repo at the pinned commit. Full history of the default
# branch: replaying a merge needs its merge base, which a shallow clone may lack.
checkout() {
  local url="$1" commit="$2" dir="$3"
  if [ ! -d "$dir/.git" ]; then
    rm -rf "$dir"
    git clone --quiet --no-tags --single-branch ${filter:+"--filter=$filter"} "$url" "$dir"
  fi
  if ! git -C "$dir" cat-file -e "$commit^{commit}" 2>/dev/null; then
    git -C "$dir" fetch --quiet --no-tags origin "$commit"
  fi
  git -C "$dir" -c advice.detachedHead=false checkout --quiet --force --detach "$commit"
}

now() { date +%s.%N; }

# The merge list of corpus repo $1 (in clone $2) for `yonk bench --merges`,
# written to $3. Commits the clone lacks are fetched first, in one fetch when
# it can: a squash merge's PR side as refs/pull/<pr>/head, anything else by
# id. One that still can't be fetched stays listed; `yonk bench` then skips
# that merge with git's error.
merge_list() {
  local name="$1" dir="$2" list="$3" m o t kind pr c
  local want=()
  : >"$list"
  while IFS=$'\t' read -r m o t kind pr; do
    [ -n "$m" ] || continue
    printf '%s %s %s\n' "$m" "$o" "$t" >>"$list"
    for c in "$m" "$o" "$t"; do
      git -C "$dir" cat-file -e "$c^{commit}" 2>/dev/null && continue
      if [ "$c" = "$t" ] && [ "$kind" = squash ]; then
        want+=("refs/pull/$pr/head")
      else
        want+=("$c")
      fi
    done
  done < <(agg merges "$config" "$name")
  [ ${#want[@]} -gt 0 ] || return 0
  echo "   fetching ${#want[@]} missing commits" >&2
  if ! git -C "$dir" fetch --quiet --no-tags origin "${want[@]}"; then
    for c in "${want[@]}"; do
      git -C "$dir" fetch --quiet --no-tags origin "$c" || echo "   could not fetch $c" >&2
    done
  fi
}

while IFS=$'\t' read -r name slug url commit language max_merges mode; do
  [ -n "$name" ] || continue
  n="$max_merges"
  if [ -n "$limit" ] && [ "$limit" -lt "$n" ]; then n="$limit"; fi
  dir="$work/repos/$slug"
  meta="$work/$slug.meta.json"
  rm -f "$meta" "$work/$slug.bench.json" "$work/$slug"@*.meta.json "$work/$slug"@*.bench.json \
    "$work/$slug.merges.txt"
  echo "== $name ($language): cloning" >&2
  if ! checkout "$url" "$commit" "$dir" 2>"$work/$slug.clone.log"; then
    err="$(tail -n 1 "$work/$slug.clone.log")"
    # The repo's own meta file, and one per driver tool, so every tool's
    # row reports the clone failure.
    while IFS=$'\t' read -r tool _; do
      if [ "$tool" = yonk ] || [ -z "$tool" ]; then m="$meta"; else m="$work/$slug@$tool.meta.json"; fi
      python3 -I -c 'import json,sys; print(json.dumps({"status":"error","error":"clone failed: "+sys.argv[1],"seconds":None,"yonk_version":sys.argv[2],"jobs":None}))' \
        "$err" "$yonk_version" >"$m"
    done <<<"yonk"$'\t'$'\n'"$runs"
    echo "   clone failed: $err" >&2
    if [ -n "$prune" ]; then rm -rf "$dir"; fi
    continue
  fi
  list_args=()
  if [ "$mode" = list ]; then
    merge_list "$name" "$dir" "$work/$slug.merges.txt" 2>>"$work/$slug.clone.log"
    list_args=(--merges "$work/$slug.merges.txt")
  fi
  while IFS=$'\t' read -r tool driver; do
    [ -n "$tool" ] || continue
    # Yonk keeps the file names of a single-tool run; a driver run gets
    # <slug>@<tool>.bench.json and <slug>@<tool>.meta.json (`@` is never in
    # a slug, so no repo's files can be taken for another's).
    if [ "$tool" = yonk ]; then sfx=""; else sfx="@$tool"; fi
    tmeta="$work/$slug$sfx.meta.json"
    args=(bench --json --limit "$n" ${list_args[@]+"${list_args[@]}"})
    [ -n "$jobs" ] && args+=(--jobs "$jobs")
    if [ "$tool" = yonk ]; then
      [ -n "$why" ] && args+=(--why)
    else
      args+=(--driver "$driver")
      outer="$(bash "$here/tools.sh" driver-timeout "$tool" "${tool_args[@]}")"
      [ -z "$outer" ] || args+=(--driver-timeout "$outer")
    fi
    echo "== $name: $tool: yonk ${args[*]}" >&2
    start="$(now)"
    status=ok
    error=""
    if ! (cd "$dir" && "$yonk" "${args[@]}" </dev/null) >"$work/$slug$sfx.bench.json" 2>"$work/$slug$sfx.bench.log"; then
      status=error
      error="yonk bench failed: $(tail -n 1 "$work/$slug$sfx.bench.log")"
    fi
    end="$(now)"
    python3 -I -c '
import json, sys
st, err, start, end, ver, jobs, tool = sys.argv[1:8]
print(json.dumps({"status": st, "error": err or None,
                  "seconds": round(float(end) - float(start), 1),
                  "yonk_version": ver, "jobs": int(jobs) if jobs else None,
                  "tool": tool}))' \
      "$status" "$error" "$start" "$end" "$yonk_version" "$jobs" "$tool" >"$tmeta"
    echo "   $status in $(python3 -I -c 'import sys; print(round(float(sys.argv[2])-float(sys.argv[1])))' "$start" "$end")s" >&2
  done <<<"$runs"
  if [ -n "$prune" ]; then rm -rf "$dir"; fi
done <<<"$list"

agg combine "$config" "$work" "$out" "$md" --tools "$tools" "${select[@]}"
echo "wrote $out and $md" >&2
