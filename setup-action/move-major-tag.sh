#!/bin/sh
# Moves the major-version tag of the setup-yonk action (v0 for v0.x.y) to a
# stable release, so `uses: kaiserarg/yonk/setup-action@v0` follows the newest
# v0 release. Run by the `setup-action-tag` job of
# .github/workflows/release.yml.
#
# Usage: move-major-tag.sh <release-tag> <commit> [remote]
#   release-tag  the tag just released, e.g. v0.3.1
#   commit       the commit that tag points at (GITHUB_SHA in the workflow)
#   remote       git remote to update (default: origin)
#
# - Pre-releases (anything but vMAJOR.MINOR.PATCH) never move the tag.
# - Only the newest stable release of that major moves it, so re-running an
#   older release never moves it backwards.
# - Idempotent: a tag that already points at <commit> is left alone; otherwise
#   it is force-updated in one push.
set -eu

if [ "$#" -lt 2 ] || [ "$#" -gt 3 ]; then
  echo "usage: move-major-tag.sh <release-tag> <commit> [remote]" >&2
  exit 2
fi
tag=$1
commit=$2
remote=${3:-origin}

stable='^v[0-9]+\.[0-9]+\.[0-9]+$'
if ! printf '%s\n' "$tag" | grep -Eq "$stable"; then
  echo "$tag is not a stable release tag (vMAJOR.MINOR.PATCH); leaving the major tag alone."
  exit 0
fi
major=${tag%%.*}

if ! sha=$(git rev-parse --verify --quiet "${commit}^{commit}"); then
  echo "error: $commit is not a commit" >&2
  exit 1
fi

# The newest stable release of this major on the remote (this one included,
# in case the remote listing lags). Numeric sort on minor, then patch.
tags=$(git ls-remote --tags --refs "$remote") || {
  echo "error: cannot list the tags of $remote" >&2
  exit 1
}
newest=$({
  printf '%s\n' "$tags" | sed -n 's|^[0-9a-f]*[[:space:]]*refs/tags/||p'
  printf '%s\n' "$tag"
} | grep -E "$stable" | grep "^${major}\." |
  sort -t. -k2,2n -k3,3n | tail -n 1)
if [ "$newest" != "$tag" ]; then
  echo "$newest is newer than $tag; leaving $major alone."
  exit 0
fi

current=$(printf '%s\n' "$tags" | sed -n "s|^\([0-9a-f]*\)[[:space:]]*refs/tags/${major}\$|\1|p")
if [ "$current" = "$sha" ]; then
  echo "$major already points at $sha ($tag)."
  exit 0
fi

git push --force "$remote" "${sha}:refs/tags/${major}"
echo "$major now points at $sha ($tag)."
