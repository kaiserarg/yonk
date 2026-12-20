//! yonk-wqly: the release workflow builds the yonk-node napi addon for every
//! platform package and publishes them to npm. Guards the `node-build` matrix
//! against npm/yonk-node (one leg per optional dependency, the loader's Rust
//! target for each), the `node-npm` job's gating and least privilege, and runs
//! its staging and publish scripts with a fake `npm` to check what each kind
//! of tag publishes, and in which order.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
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

/// The `needs:` list of a job.
fn job_needs(job: &str) -> Vec<String> {
    let line = job
        .lines()
        .find(|l| l.starts_with("    needs:"))
        .unwrap_or_else(|| panic!("job has no needs:\n{job}"));
    let list = line.trim_start().trim_start_matches("needs:").trim();
    list.trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect()
}

/// The `run: |` script of the step named `step` in a job body, dedented.
fn step_script(job: &str, step: &str) -> String {
    let at = job
        .find(&format!("- name: {step}\n"))
        .unwrap_or_else(|| panic!("no step `{step}`:\n{job}"));
    let rest = &job[at..];
    let run = rest.find("run: |\n").expect("step has a run: | block") + "run: |\n".len();
    let mut lines = rest[run..].lines();
    let first = lines.next().expect("run block has a line");
    let indent = first.len() - first.trim_start().len();
    let mut script = format!("{}\n", &first[indent..]);
    for line in lines {
        if line.trim().is_empty() {
            script.push('\n');
        } else if line.len() - line.trim_start().len() >= indent {
            script.push_str(&line[indent..]);
            script.push('\n');
        } else {
            break;
        }
    }
    script
}

/// The node-build matrix: platform key -> its `target:`.
fn node_matrix(job: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut key = None;
    for line in job.lines() {
        let t = line.trim();
        if let Some(k) = t.strip_prefix("- key:") {
            key = Some(k.trim().to_string());
        } else if let (Some(tgt), Some(k)) = (t.strip_prefix("target:"), key.take()) {
            out.insert(k, tgt.trim().to_string());
        }
    }
    out
}

/// npm/yonk-node's optional dependencies, as platform keys.
fn optional_keys() -> Vec<String> {
    let pkg: serde_json::Value =
        serde_json::from_str(&read("npm/yonk-node/package.json")).expect("package.json");
    pkg["optionalDependencies"]
        .as_object()
        .expect("optionalDependencies")
        .keys()
        .map(|n| {
            n.strip_prefix("@yonk-cli/node-")
                .unwrap_or_else(|| panic!("unexpected optional dependency {n}"))
                .to_string()
        })
        .collect()
}

#[test]
fn node_build_covers_every_platform_package() {
    let wf = read(".github/workflows/release.yml");
    let job = job_block(&wf, "node-build");
    let matrix = node_matrix(job);
    let mut keys = optional_keys();
    keys.sort();
    assert_eq!(
        matrix.keys().cloned().collect::<Vec<_>>(),
        keys,
        "node-build must build one addon per optional dependency of npm/yonk-node"
    );
    // The targets the spec requires, at least.
    for k in [
        "linux-x64-gnu",
        "linux-arm64-gnu",
        "darwin-x64",
        "darwin-arm64",
        "win32-x64-msvc",
    ] {
        assert!(matrix.contains_key(k), "node-build lacks {k}");
    }
    // Each key builds the Rust target npm/yonk-node/loader.js maps it to.
    let loader = read("npm/yonk-node/loader.js");
    for (key, target) in &matrix {
        let entry = loader
            .lines()
            .find(|l| l.trim_start().starts_with(&format!("\"{key}\":")))
            .unwrap_or_else(|| panic!("loader.js has no platform {key}"));
        assert!(
            entry.contains(&format!("target: \"{target}\"")),
            "{key} builds {target}, but loader.js says: {entry}"
        );
    }
    for needle in [
        "needs: check-version",
        "cargo build --release --locked -p yonk-node --features napi --target \"$TARGET\"",
        "RUSTFLAGS=\"-C target-feature=-crt-static\"",
        "cp \"target/$TARGET/release/$lib\" \"node-addon/yonk.$KEY.node\"",
        "name: node-addon-${{ matrix.key }}",
        "if-no-files-found: error",
    ] {
        assert!(job.contains(needle), "node-build lacks `{needle}`:\n{job}");
    }
    // Its artifacts must not match `dist-*`, which the GitHub Release and the
    // yonk-cli npm job download, and its matrix must not use `- target:`
    // entries, which the CLI asset-contract tests read as release targets.
    assert!(!job.contains("name: dist-"));
    assert!(!job.contains("- target:"));
    assert!(
        !job.contains("permissions:"),
        "node-build needs no extra permissions"
    );
}

#[test]
fn node_npm_is_gated_and_least_privilege() {
    let wf = read(".github/workflows/release.yml");
    let job = job_block(&wf, "node-npm");
    let needs = job_needs(job);
    for n in ["release", "node-build"] {
        assert!(
            needs.iter().any(|x| x == n),
            "node-npm must need {n}: {needs:?}"
        );
    }
    for line in job.lines().filter(|l| l.starts_with("    if:")) {
        for f in ["always()", "failure()", "cancelled()"] {
            assert!(
                !line.contains(f),
                "node-npm must not override needs: {line}"
            );
        }
    }
    assert!(
        job.contains("permissions:\n      contents: read\n")
            && job.contains("      id-token: write\n"),
        "node-npm: contents read and id-token write (provenance):\n{job}"
    );
    assert!(!job.contains("contents: write"));
    for needle in [
        "NPM_TOKEN: ${{ secrets.NPM_TOKEN }}",
        "pattern: node-addon-*",
        "node npm/scripts/stage-node.mjs --version \"$VERSION\"",
        "flags+=(--provenance)",
        "is already on npm; skipping it",
    ] {
        assert!(job.contains(needle), "node-npm lacks `{needle}`");
    }
}

/// Writes an executable `name` into `dir` with `body`.
fn fake_bin(dir: &Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}")).expect("write fake");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs node-npm's three steps for `tag` in a scratch copy of npm/ with a fake
/// addon per platform and a fake `npm` that logs its arguments. Returns the
/// `npm publish` lines (package name, flags) in order, or None without node.
fn node_npm_publishes(tag: &str, addons: &[String]) -> Option<Result<Vec<String>, String>> {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("node not found on PATH; skipping (CI has it)");
        return None;
    }
    let wf = read(".github/workflows/release.yml");
    let job = job_block(&wf, "node-npm");
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let t = Tmp(std::env::temp_dir().join(format!(
        "yonk-node-npm-{}-{}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        tag.replace(['.', '-'], "_")
    )));
    let _ = std::fs::remove_dir_all(&t.0);
    let work = t.0.join("work");
    let bin = t.0.join("bin");
    std::fs::create_dir_all(work.join("node-addon")).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let copy = Command::new("cp")
        .arg("-R")
        .arg(repo_root().join("npm"))
        .arg(&work)
        .status()
        .unwrap();
    assert!(copy.success());
    // stage.mjs (imported by stage-node.mjs) reads the workspace version.
    std::fs::copy(repo_root().join("Cargo.toml"), work.join("Cargo.toml")).unwrap();
    for key in addons {
        std::fs::write(work.join(format!("node-addon/yonk.{key}.node")), key).unwrap();
    }
    let log = t.0.join("npm.log");
    // `npm view` says nothing is published yet; `npm publish` logs.
    fake_bin(
        &bin,
        "npm",
        "if [ \"$1\" = view ]; then exit 1; fi\nname=$(node -p 'require(\"./package.json\").name')\necho \"$name $*\" >> \"$FAKE_LOG\"\n",
    );
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out_file = t.0.join("github_output");
    std::fs::write(&out_file, "").unwrap();
    let run = |step: &str, extra: &[(&str, &str)]| {
        let mut c = Command::new("bash");
        c.arg("-c")
            .arg(step_script(job, step))
            .current_dir(&work)
            .env("PATH", &path)
            .env("TAG", tag)
            .env("GITHUB_OUTPUT", &out_file)
            .env("RUNNER_TEMP", &t.0)
            .env("FAKE_LOG", &log)
            .env("NPM_TOKEN", "fake")
            .env("NODE_AUTH_TOKEN", "fake");
        for (k, v) in extra {
            c.env(k, v);
        }
        c.output().unwrap()
    };
    let mode = run("Decide how to publish", &[]);
    assert!(mode.status.success(), "{mode:?}");
    let outputs = std::fs::read_to_string(&out_file).unwrap();
    let get = |k: &str| {
        outputs
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{k}=")))
            .unwrap_or_default()
            .to_string()
    };
    let (version, dry, dist) = (get("version"), get("dry_run"), get("dist_tag"));
    let stage = run(
        "Stage the yonk-node packages from the addons",
        &[("VERSION", &version)],
    );
    if !stage.status.success() {
        return Some(Err(format!(
            "{}{}",
            String::from_utf8_lossy(&stage.stdout),
            String::from_utf8_lossy(&stage.stderr)
        )));
    }
    let publish = run(
        "Publish (platform packages first, then yonk-node)",
        &[
            ("VERSION", &version),
            ("DRY_RUN", &dry),
            ("DIST_TAG", &dist),
        ],
    );
    assert!(
        publish.status.success(),
        "{}",
        String::from_utf8_lossy(&publish.stderr)
    );
    // The staged main package pins every platform package to this version.
    let main: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(work.join("npm-node-dist/yonk-node/package.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(main["version"], version.as_str());
    for v in main["optionalDependencies"].as_object().unwrap().values() {
        assert_eq!(v, version.as_str());
    }
    Some(Ok(std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()))
}

#[test]
fn node_npm_publishes_platforms_first_with_the_right_tag() {
    let keys = optional_keys();
    for (tag, flags) in [
        ("v1.2.3", "--access public --tag latest --provenance"),
        ("v1.2.3-beta.1", "--access public --tag next --provenance"),
        ("v1.2.3-rc.1", "--access public --tag next --dry-run"),
    ] {
        let Some(result) = node_npm_publishes(tag, &keys) else {
            return;
        };
        let lines = result.unwrap_or_else(|e| panic!("{tag}: staging failed:\n{e}"));
        assert_eq!(lines.len(), keys.len() + 1, "{tag}: {lines:?}");
        let last = lines.last().unwrap();
        assert_eq!(last, &format!("yonk-node publish {flags}"), "{tag}");
        let mut platforms: Vec<&str> = lines[..keys.len()]
            .iter()
            .map(|l| {
                assert!(l.ends_with(&format!(" publish {flags}")), "{tag}: {l}");
                l.split(' ').next().unwrap()
            })
            .collect();
        platforms.sort();
        let mut want: Vec<String> = keys.iter().map(|k| format!("@yonk-cli/node-{k}")).collect();
        want.sort();
        assert_eq!(platforms, want, "{tag}");
    }
}

#[test]
fn node_npm_refuses_a_missing_addon() {
    let mut keys = optional_keys();
    let missing = keys.pop().unwrap();
    let Some(result) = node_npm_publishes("v1.2.3", &keys) else {
        return;
    };
    let err = result.expect_err("staging must fail without every addon");
    assert!(
        err.contains(&format!("no addon built for {missing}")),
        "{err}"
    );
}

#[test]
fn releasing_doc_describes_the_node_jobs() {
    let doc = read("docs/RELEASING.md");
    for needle in [
        "`node-build`",
        "`node-npm`",
        "`yonk-node` last",
        "`yonk-node`, and the `@yonk-cli` scope",
    ] {
        assert!(doc.contains(needle), "docs/RELEASING.md lacks `{needle}`");
    }
    assert!(!read("npm/README.md").contains("No release job publishes them yet"));
}

/// yonk-4lst: the pre-publish npm name check is documented and present.
#[test]
fn releasing_documents_npm_name_check() {
    let doc = read("docs/RELEASING.md");
    assert!(doc.contains("npm/scripts/check-names.mjs"));
    assert!(doc.contains("npm org"));
    assert!(repo_root().join("npm/scripts/check-names.mjs").is_file());
}
