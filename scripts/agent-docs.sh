#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

# The union entries are literal repository paths.
union=$(awk '/^[[:space:]]*#/ {next} {for(i=2;i<=NF;i++) if ($i=="merge=union") print $1}' .gitattributes)
case "${1:-}" in
    --list-paths) printf '%s\n' "$union"; exit ;;
    --commit|"") ;;
    *) echo "usage: $0 [--commit|--list-paths]" >&2; exit 2 ;;
esac

paths=(crates/yonk/assets/ integrations/claude-plugin/skills/yonk/SKILL.md)
while IFS= read -r path; do
    [[ -z "$path" ]] || paths+=("$path")
done <<< "$union"

if [[ ${1:-} == --commit ]]; then
    untracked=$(git ls-files --others -- "${paths[@]}")
    if ! git diff --quiet HEAD -- "${paths[@]}" ||
        ! git diff --cached --quiet HEAD -- "${paths[@]}" || [[ -n "$untracked" ]]; then
        echo "Agent docs have local edits. Commit or stash them before regenerating." >&2
        exit 1
    fi
fi

if [[ -n ${YONK_AGENT_DOCS_REGEN:-} ]]; then
    bash -c "$YONK_AGENT_DOCS_REGEN"
else
    UPDATE_AGENT_DOCS=1 cargo test -p yonk --bin yonk --locked agent_docs -q
fi

# Only stage changed files, leaving unrelated staged work in the index.
changed=()
while IFS= read -r -d '' path; do
    printf '%s\n' "$path"
    changed+=("$path")
done < <(git ls-files -z --modified --others -- "${paths[@]}")
if [[ ${1:-} == --commit && ${#changed[@]} -gt 0 ]]; then
    git add -- "${changed[@]}"
    message="docs: regenerate agent docs after merge"
    if [[ ${YONK_POST_MERGE:-} == 1 && -f $(git rev-parse --git-path MERGE_HEAD) ]]; then
        # Git still has MERGE_HEAD during post-merge and rejects partial
        # commits. Build a single-parent commit from HEAD in a private index.
        parent=$(git rev-parse HEAD)
        scratch=$(mktemp -d)
        trap 'rm -rf "$scratch"' EXIT
        export GIT_INDEX_FILE="$scratch/index"
        git read-tree "$parent"
        git add -- "${changed[@]}"
        tree=$(git write-tree)
        commit=$(git commit-tree "$tree" -p "$parent" -m "$message")
        git update-ref -m "commit: $message" HEAD "$commit" "$parent"
    else
        git commit --only -m "$message" -- "${changed[@]}"
    fi
fi
