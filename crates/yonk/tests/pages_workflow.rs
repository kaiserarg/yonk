//! yonk-621s: `.github/workflows/pages.yml` builds site/ and deploys it to
//! GitHub Pages with the official Pages actions. Guards the triggers, the
//! least-privilege permissions (Pages write access in the deploy job only)
//! and that the deployed directory is the one `site/build.sh` wrote.

#[path = "../src/test_support.rs"]
mod test_support;

fn read(rel: &str) -> String {
    let path = test_support::manifest_dir().join("../..").join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// Whether `line` is at job-key depth (exactly two spaces of indent).
fn job_depth(line: &str) -> bool {
    line.starts_with("  ") && !line.starts_with("   ")
}

/// The block of job `name`: its key line up to the next line at job depth.
fn job_block<'a>(wf: &'a str, name: &str) -> &'a str {
    let key = format!("\n  {name}:\n");
    let start = wf.find(&key).unwrap_or_else(|| panic!("no job {name}")) + 1;
    let rest = &wf[start..];
    let body = rest.find('\n').map_or(rest.len(), |i| i + 1);
    let mut off = body;
    for line in rest[body..].split_inclusive('\n') {
        if job_depth(line) {
            break;
        }
        off += line.len();
    }
    &rest[..off]
}

/// The part of the workflow before `jobs:`.
fn header(wf: &str) -> &str {
    &wf[..wf.find("\njobs:\n").expect("jobs:")]
}

#[test]
fn pages_workflow_triggers_on_site_and_bench_results() {
    let wf = read(".github/workflows/pages.yml");
    let head = header(&wf);
    for needle in [
        "  push:\n    branches: [main]\n    paths:\n",
        "      - \"site/**\"\n",
        "      - \"bench/results.json\"\n",
        "  workflow_dispatch:\n",
        "concurrency:\n  group: pages\n  cancel-in-progress: false\n",
    ] {
        assert!(head.contains(needle), "pages.yml lacks `{needle}`");
    }
    assert!(
        !head.contains("pull_request"),
        "pages.yml must not deploy from pull requests"
    );
}

#[test]
fn pages_workflow_builds_tests_and_uploads_the_site() {
    let wf = read(".github/workflows/pages.yml");
    let build = job_block(&wf, "build");
    let steps = [
        "cargo build --locked -p yonk",
        "YONK_BIN: ${{ github.workspace }}/target/debug/yonk",
        "run: python3 site/test_site.py",
        "run: sh site/build.sh --out \"$RUNNER_TEMP/site\"",
        "uses: actions/configure-pages@v5",
        "uses: actions/upload-pages-artifact@v3",
        "path: ${{ runner.temp }}/site",
    ];
    let mut last = 0;
    for needle in steps {
        let at = build
            .find(needle)
            .unwrap_or_else(|| panic!("build job lacks `{needle}`:\n{build}"));
        assert!(at >= last, "build job runs `{needle}` out of order");
        last = at;
    }
}

/// yonk-aqoc: vnu and Lighthouse check the built site after `site/build.sh`
/// and before the upload, from tools pinned by a lockfile.
#[test]
fn pages_workflow_runs_vnu_and_lighthouse_on_the_built_site() {
    let wf = read(".github/workflows/pages.yml");
    let build = job_block(&wf, "build");
    let steps = [
        "run: sh site/build.sh --out \"$RUNNER_TEMP/site\"",
        "cache-dependency-path: site/ci/package-lock.json",
        "uses: actions/setup-java@v4",
        "working-directory: site/ci\n        run: npm ci --ignore-scripts",
        "run: java -jar site/ci/node_modules/vnu-jar/build/dist/vnu.jar --Werror --also-check-css --skip-non-html \"$RUNNER_TEMP/site\"",
        "run: npx --no-install lhci autorun --config=../lighthouserc.json --collect.staticDistDir=\"$RUNNER_TEMP/site\"",
        "uses: actions/upload-pages-artifact@v3",
    ];
    let mut last = 0;
    for needle in steps {
        let at = build
            .find(needle)
            .unwrap_or_else(|| panic!("build job lacks `{needle}`:\n{build}"));
        assert!(at >= last, "build job runs `{needle}` out of order");
        last = at;
    }
    // `npx --no-install`: never fetch an unpinned tool at run time.
    assert!(!build.contains("npx lhci") && !build.contains("npm install"));
}

/// yonk-q0ugl: the playground is built before the site, is required in it, and
/// matches the CLI before anything is uploaded.
#[test]
fn pages_workflow_builds_and_tests_the_playground() {
    let wf = read(".github/workflows/pages.yml");
    let build = job_block(&wf, "build");
    let steps = [
        "targets: wasm32-unknown-unknown",
        "cargo install wasm-bindgen-cli --version \"$version\" --locked",
        "run: bash site/playground/build.sh",
        "run: sh site/build.sh --out \"$RUNNER_TEMP/site\" --require-playground",
        "run: node site/playground/test/compare.mjs --yonk target/debug/yonk --chrome google-chrome",
        "uses: actions/upload-pages-artifact@v3",
    ];
    let mut last = 0;
    for needle in steps {
        let at = build
            .find(needle)
            .unwrap_or_else(|| panic!("build job lacks `{needle}`:\n{build}"));
        assert!(at >= last, "build job runs `{needle}` out of order");
        last = at;
    }
}

/// The versions are exact, and the lockfile pins them (and everything they
/// pull in), so a new release can't change the result.
#[test]
fn site_checks_are_pinned() {
    let pkg: serde_json::Value = serde_json::from_str(&read("site/ci/package.json")).unwrap();
    let lock: serde_json::Value = serde_json::from_str(&read("site/ci/package-lock.json")).unwrap();
    let deps = pkg["devDependencies"].as_object().unwrap();
    for name in ["vnu-jar", "@lhci/cli"] {
        let v = deps[name].as_str().unwrap();
        assert!(
            v.chars().all(|c| c.is_ascii_digit() || c == '.'),
            "{name} must be pinned exactly, not `{v}`"
        );
        assert_eq!(
            lock["packages"][format!("node_modules/{name}")]["version"],
            v,
            "package-lock.json is stale for {name}"
        );
    }
    assert!(
        lock["packages"]["node_modules/lighthouse"]["version"].is_string(),
        "the lockfile pins Lighthouse itself"
    );
    let ignore = read("site/ci/.gitignore");
    assert!(ignore.contains("node_modules/") && ignore.contains(".lighthouseci/"));
}

/// Lighthouse: one run, only the deterministic categories, each at 100, and
/// reports kept on disk (no upload to a public server).
#[test]
fn lighthouse_config_is_offline_and_not_flaky() {
    let rc: serde_json::Value = serde_json::from_str(&read("site/lighthouserc.json")).unwrap();
    let ci = &rc["ci"];
    assert_eq!(ci["collect"]["numberOfRuns"], 1);
    let mut cats: Vec<&str> = ci["collect"]["settings"]["onlyCategories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap())
        .collect();
    cats.sort_unstable();
    assert_eq!(cats, ["accessibility", "best-practices", "seo"]);
    let asserts = ci["assert"]["assertions"].as_object().unwrap();
    for cat in &cats {
        let a = &asserts[&format!("categories:{cat}")];
        assert_eq!(a[0], "error", "{cat}");
        assert_eq!(a[1]["minScore"], 1, "{cat}");
    }
    assert!(
        !asserts.keys().any(|k| k.contains("performance")),
        "performance varies with the runner: never gate on it"
    );
    assert_eq!(ci["upload"]["target"], "filesystem");
}

/// The site's own tests run on every pull request, in the CI rust job that
/// has just built the yonk binary they use.
#[test]
fn ci_runs_the_site_tests() {
    let wf = read(".github/workflows/ci.yml");
    let rust = job_block(&wf, "rust");
    let test = rust
        .find("run: cargo test --workspace --locked")
        .expect("cargo test");
    let site = rust
        .find("YONK_BIN: ${{ github.workspace }}/target/debug/yonk\n        run: python3 site/test_site.py")
        .unwrap_or_else(|| panic!("ci.yml rust job lacks the site tests:\n{rust}"));
    assert!(
        site > test,
        "the site tests need the binary cargo test built"
    );
    assert!(header(&wf).contains("  pull_request:\n"));
}

#[test]
fn pages_workflow_least_privilege() {
    let wf = read(".github/workflows/pages.yml");
    assert!(
        header(&wf).contains("\npermissions:\n  contents: read\n"),
        "the workflow default must be read-only"
    );
    let build = job_block(&wf, "build");
    assert!(
        !build.contains("permissions:") && !build.contains("write"),
        "the build job must not get write access:\n{build}"
    );
    let deploy = job_block(&wf, "deploy");
    for needle in [
        "needs: build",
        "permissions:\n      pages: write\n      id-token: write\n",
        "name: github-pages",
        "url: ${{ steps.deployment.outputs.page_url }}",
        "id: deployment",
        "uses: actions/deploy-pages@v4",
    ] {
        assert!(
            deploy.contains(needle),
            "deploy job lacks `{needle}`:\n{deploy}"
        );
    }
    assert!(!deploy.contains("contents: write"));
    // Only the deploy job holds Pages or OIDC write access.
    assert_eq!(wf.matches("pages: write").count(), 1);
    assert_eq!(wf.matches("id-token: write").count(), 1);
}

#[test]
fn pages_setup_is_documented() {
    let readme = read("site/README.md");
    for needle in [
        ".github/workflows/pages.yml",
        "Source** to **GitHub Actions",
    ] {
        assert!(readme.contains(needle), "site/README.md lacks `{needle}`");
    }
}
