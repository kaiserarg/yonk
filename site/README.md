# Project site

The static home page for Yonk. No framework, no third-party requests: the
page loads only its own HTML, CSS, a small tabs script, a favicon and the demo
GIF.

```bash
sh site/build.sh                # writes site/dist/ (offline, python3 stdlib only)
sh site/build.sh --out /tmp/x   # somewhere else
python3 site/test_site.py       # build, HTML validity, accessibility, data checks
```

| Path | What it is |
|---|---|
| `src/` | Page template (`index.html`, `{{PLACEHOLDERS}}`), `style.css`, `tabs.js`, `favicon.svg` |
| `hero/` | The three-way merge in the hero: `base.ts`, `ours.ts`, `theirs.ts`, and the real `git merge-file` (`git.ts`) and `yonk merge` (`yonk.ts`) results. `test_site.py` re-runs both. |
| `data/benchmark.json` | Benchmark rows, transcribed from the yonk-9h9 table in `docs/BENCHMARK.md` (a test checks they match). The build uses `bench/results.json` instead when the repo has one (same schema as `yonk bench` results). |
| `build_site.py` | The generator `build.sh` runs |

The look is the "Precision" design:
dark only, near-black with hairline grids, SF Pro Display / Inter Display at
weight 600 and Berkeley Mono / JetBrains Mono for code (used only if
installed: no web fonts), the green phosphor CRT logo in the header and
footer, and green and red only inside the product views. The colour tokens
are the design's, and `test_site.py` checks them, WCAG AA contrast, and that
the product colours stay in the product views. The page
only describes what has shipped.

The build also copies `docs/assets/demo.gif`, `llms.txt` and `llms-full.txt`
into `dist/`. To change a benchmark number, change its source first
(`docs/BENCHMARK.md` or `bench/results.json`), then the data file.

The playground (`playground/`) is copied to `/playground/` and linked from the
page once `bash site/playground/build.sh` has built its WebAssembly bundle.
Without the bundle the site builds with no playground link;
`--require-playground`, which the Pages workflow passes, fails instead.

## Deployment

`.github/workflows/pages.yml` deploys the site to GitHub Pages on every push
to `main` that changes `site/**` or `bench/results.json`, and on demand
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

