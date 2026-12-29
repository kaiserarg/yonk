#!/usr/bin/env bash
# Render icon.svg to icon.png (1024x1024) for the Claude plugin directory.
# Usage: integrations/claude-plugin/.claude-plugin/render-icon.sh
# Rasterizer: rsvg-convert, resvg, or Node with the `playwright` package.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
svg="$here/icon.svg"
out="$here/icon.png"
if command -v rsvg-convert >/dev/null 2>&1; then
  rsvg-convert -w 1024 -h 1024 -o "$out" "$svg"
elif command -v resvg >/dev/null 2>&1; then
  resvg -w 1024 -h 1024 "$svg" "$out"
elif command -v node >/dev/null 2>&1 && node -e "require('playwright')" >/dev/null 2>&1; then
  node - "$svg" "$out" <<'JS'
const { chromium } = require('playwright');
const [svg, out] = process.argv.slice(2);
(async () => {
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: 1024, height: 1024 } });
  await page.goto('file://' + svg);
  await page.screenshot({ path: out, omitBackground: true, clip: { x: 0, y: 0, width: 1024, height: 1024 } });
  await browser.close();
})().catch((e) => { console.error(e); process.exit(1); });
JS
else
  echo "render-icon.sh: install rsvg-convert (librsvg) or resvg, or Node with playwright" >&2
  exit 1
fi
echo "wrote $out"
