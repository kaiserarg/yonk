#!/usr/bin/env bash
# Render docs/social/social-preview.svg to docs/social/social-preview.png
# (1280x640), with {{HEADLINE}} filled from docs/BENCHMARK.md.
#
# Usage: docs/social/render.sh [OUT.png]
#
# The headline comes from the first `| **Total** |` row in docs/BENCHMARK.md
# (the five-repo run the launch kit quotes): its "Merges" and "Added by Yonk"
# columns. Set HEADLINE="..." to override it.
#
# Rasterizer: the first one found of rsvg-convert, resvg, or Node with the
# `playwright` package (headless Chromium). No network access.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
svg="$here/social-preview.svg"
out="${1:-$here/social-preview.png}"
bench="$root/docs/BENCHMARK.md"

headline_from_benchmark() {
  awk -F'|' '
    function clean(s) { gsub(/[*` ]/, "", s); return s }
    /^\|/ && $0 ~ /Merges/ && $0 ~ /Added/ {
      m = a = 0
      for (i = 1; i <= NF; i++) {
        if ($i ~ /^ *Merges *$/) m = i
        if ($i ~ /Added/) a = i
      }
      next
    }
    /^\| *\*\*Total\*\*/ && m && a {
      printf "%s conflicts added vs git in %s real merges\n", clean($a), clean($m)
      exit
    }
  ' "$bench"
}

headline="${HEADLINE:-$(headline_from_benchmark)}"
if [ -z "$headline" ]; then
  echo "render.sh: no Total row with Merges and Added columns in $bench; set HEADLINE" >&2
  exit 1
fi
echo "headline: $headline"

esc="$(printf '%s' "$headline" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g' -e 's/[\/|]/\\&/g')"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
filled="$tmp/social-preview.svg"
sed "s|{{HEADLINE}}|$esc|" "$svg" > "$filled"

if command -v rsvg-convert >/dev/null 2>&1; then
  rsvg-convert -w 1280 -h 640 -o "$out" "$filled"
elif command -v resvg >/dev/null 2>&1; then
  resvg -w 1280 -h 640 "$filled" "$out"
elif command -v node >/dev/null 2>&1 && node -e "require('playwright')" >/dev/null 2>&1; then
  node - "$filled" "$out" <<'JS'
const { chromium } = require('playwright');
const [svg, out] = process.argv.slice(2);
(async () => {
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: 1280, height: 640 } });
  await page.goto('file://' + svg);
  await page.screenshot({ path: out, clip: { x: 0, y: 0, width: 1280, height: 640 } });
  await browser.close();
})().catch((e) => { console.error(e); process.exit(1); });
JS
else
  echo "render.sh: install rsvg-convert (librsvg) or resvg, or Node with playwright" >&2
  exit 1
fi
echo "wrote $out"
