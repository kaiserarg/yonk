# Project site

The static site for Yonk: home, Checks, Queue, Tools, Benchmark, Docs and the
playground. No framework, no third-party requests: a page loads only its own
HTML, CSS, fonts, two small scripts and a favicon.

```bash
sh site/build.sh                # writes site/dist/ (offline, python3 stdlib only)
sh site/build.sh --out /tmp/x   # somewhere else
python3 site/test_site.py       # build, HTML validity, accessibility, data checks
```

| Path | What it is |
|---|---|
| `src/` | `layout.html` (every page's header and footer), `pages/` (the content of home, Checks, Queue, Tools and Benchmark, with `{{PLACEHOLDERS}}`), `style.css`, `site.js` (copy buttons, the Git / Yonk switch, the command filter), `theme.js` (dark or light, and closing the header's menu), `flock.svg` (the geese), `favicon.svg` (the logo mark), and `fonts/` with their licenses |
| `hero/` | The three-way merge on the page: `base.ts`, `ours.ts`, `theirs.ts`, and the real `git merge-file` (`git.ts`) and `yonk merge` (`yonk.ts`) results. `test_site.py` re-runs both. |
| `data/demo.txt` | What `yonk demo` prints; the eight-branch board is built from it. `test_site.py` re-runs it. |
| `data/agent-prs.json` | The Yonk, weave and Mergiraf comparison on agent pull requests, transcribed from `docs/BENCHMARK.md` (a test checks they match) |
| `data/human-merges.json` | The same comparison on merges people made, also from `docs/BENCHMARK.md` |
| `data/sessions.json` | The terminal output on the Checks, Queue and Tools pages, recorded by `python3 site/data/sessions.py`. `test_site.py` records it again and compares. |
| `../docs/*.md`, `../docs/guides/*.md`, `../integrations/README.md` | The docs pages. `DOCS` in `build_site.py` says which files are pages; `docs/CLI.md` becomes one page per command, grouped by `COMMANDS`. A new command fails the build until it has a group. |
| `mdlite.py` | Turns that Markdown into HTML |
| `../bench/latest.json` | The 20-repo benchmark run, the same one `docs/BENCHMARK.md`'s headline table shows |
| `art/` | How `flock.svg` was drawn: `goose.py` draws the birds feather by feather, `halftone.py` turns a PNG of them into dots (needs Pillow). `mark.txt` is the logo as text and `mark.py` turns it into SVG |
| `build_site.py` | The generator `build.sh` runs |

## The brand

- **The goose.** Snow geese flying in formation, drawn as a dot screen, white on
  near-black with an orange bill. Use it large and once a page, never as a
  character. The logo mark is a 16 by 16 pixel goose, typed
  out in `art/mark.txt`; `art/mark.py` prints its SVG. Size it in multiples of 16.
- **The head.** Small square icons, such as the plugin's and profile pictures,
  show only the goose's head on near-black: `docs/social/icon.png`, drawn in
  `integrations/claude-plugin/.claude-plugin/icon.svg`. The logo stays the whole goose.
- **Colour.** Near-black `#0f1112`, white, grey `#f4f5f5`, and one accent, the
  bill's orange `#ff7a3d`, kept for the main action, conflicts and breaks.
  Agent A is always blue, agent B always violet.
- **Theme.** Dark for everyone, whatever their system says. The button in the
  header switches to light and the browser remembers it.
- **Type.** Instrument Sans at medium weight, Commit Mono for code. Both are
  served from `src/fonts/` (SIL Open Font License).
- **Voice.** Plain and short. Say what Git does, then what Yonk does. Lead
  with the strongest real number and name its run. No self-criticism on a page:
  known wrong merges and losses go in `docs/BENCHMARK.md`, which the page links.
  Never claim zero wrong merges beyond a run, and describe only what has shipped.

`test_site.py` checks the palette, WCAG AA contrast and the fonts. The README
banner and link preview, `docs/social/social-preview.svg`, uses the same brand, and
so does `docs/social/launch.svg`, the image for posts.

The build also copies `docs/social/social-preview.png`, `llms.txt` and
`llms-full.txt` into `dist/`. To change a benchmark number, change its source
first, then the data file.

The header's menu and the footer's links are `PRODUCT`, `NAV` and `FOOT` in
`build_site.py`. The playground's header and footer are a copy of the ones in `src/layout.html`
(a test compares them). The playground (`playground/`) is copied to `/playground/` and linked from the
page once `bash site/playground/build.sh` has built its WebAssembly bundle.
Without the bundle the site builds with no playground link;
`--require-playground`, which the Pages workflow passes, fails instead.

## Deployment

`.github/workflows/pages.yml` deploys the site to GitHub Pages every morning
(8 AM in New York), and on demand
(Actions > Pages > Run workflow). Its `build` job builds `yonk`, runs
`site/test_site.py`, builds the site with `site/build.sh`, checks the built
site with vnu (the Nu Html Checker, HTML and CSS, warnings as errors) and
Lighthouse (accessibility, best practices and SEO must score 100;
performance is not scored, since it varies with the runner), and uploads it
with `actions/upload-pages-artifact`; the `deploy` job, the only one with
`pages: write` and `id-token: write`, publishes it with `actions/deploy-pages`.

One-time setup, by a maintainer: in the repository's Settings > Pages >
Build and deployment, set **Source** to **GitHub Actions**. Until then the
deploy job fails (the build and the tests still run). The workflow guard test
is `crates/yonk/tests/pages_workflow.rs`.

## Checks in CI

`ci.yml` runs `site/test_site.py` on every pull request. vnu and Lighthouse
run in `pages.yml` only: both are pinned, with all their dependencies, by
`site/ci/package-lock.json` (`site/ci/package.json` names the versions), and
`site/lighthouserc.json` holds the Lighthouse settings and score thresholds.
To run them locally (needs Node, Java and Chrome):

```bash
sh site/build.sh --out /tmp/site
(cd site/ci && npm ci --ignore-scripts)
java -jar site/ci/node_modules/vnu-jar/build/dist/vnu.jar --Werror --also-check-css --skip-non-html /tmp/site
(cd site/ci && npx --no-install lhci autorun --config=../lighthouserc.json --collect.staticDistDir=/tmp/site)
```

To update a tool, change its version in `site/ci/package.json`, run
`npm install --package-lock-only --ignore-scripts` in `site/ci`, and commit
both files.

