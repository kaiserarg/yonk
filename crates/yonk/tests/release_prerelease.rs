//! A release candidate tag runs the release pipeline without publishing a
//! package; any other pre-release goes to npm and crates.io only. Runs the "may this tag publish?" script of each publishing job of
//! `release.yml` and `docker.yml` with every token set, and checks that the
//! steps that upload or push depend on its answer.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::process::Command;

fn read(rel: &str) -> String {
    let path = test_support::manifest_dir().join("../..").join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

/// The lines of the top-level job `name`.
fn job(workflow: &str, name: &str) -> String {
    let key = format!("  {name}:");
    let lines: Vec<&str> = workflow
        .lines()
        .skip_while(|l| *l != key)
        .enumerate()
        .take_while(|(i, l)| *i == 0 || !l.starts_with("  ") || l.starts_with("   "))
        .map(|(_, l)| l)
        .collect();
    assert!(!lines.is_empty(), "no job {name}");
    lines.join("\n")
}

/// The steps of a job, each from its `- ` line on. Comments are dropped.
fn steps(job: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let body = job.split("\n    steps:\n").nth(1).expect("steps");
    for l in body.lines() {
        if l.starts_with("      #") {
            continue;
        }
        if l.starts_with("      - ") {
            out.push(String::new());
        }
        if let Some(step) = out.last_mut() {
            step.push_str(l);
            step.push('\n');
        }
    }
    out
}

fn step(job: &str, needle: &str) -> String {
    let found: Vec<String> = steps(job)
        .into_iter()
        .filter(|s| s.contains(needle))
        .collect();
    assert_eq!(found.len(), 1, "steps with `{needle}`: {found:#?}");
    found.into_iter().next().unwrap()
}

/// Runs the `run: |` script of `step` for `tag`, with the job's variables and
/// every token set, and returns what it wrote to `$GITHUB_OUTPUT`.
fn outputs(step: &str, tag: &str) -> String {
    outputs_with(step, tag, "set", "kaiserarg/yonk")
}

fn outputs_with(step: &str, tag: &str, token: &str, repo: &str) -> String {
    let script: String = step
        .split("        run: |\n")
        .nth(1)
        .expect("run block")
        .lines()
        .map(|l| format!("{}\n", l.strip_prefix("          ").unwrap_or(l)))
        .collect();
    let dir = test_support::TempDir::new("release-mode");
    let file = dir.path().join("output");
    let out = Command::new("bash")
        .args(["-e", "-c", &script])
        .env("GITHUB_OUTPUT", &file)
        .env("TAG", tag)
        .env("RAW", tag)
        .env("IMAGE", "ghcr.io/example/image")
        .env("GITHUB_REPOSITORY", repo)
        .env("PYPI_API_TOKEN", token)
        .env("HOMEBREW_TAP_TOKEN", token)
        .output()
        .expect("run bash");
    assert!(
        out.status.success(),
        "{tag}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::read_to_string(&file).unwrap()
}

const RC: &str = "v0.0.1-rc.1";
const BETA: &str = "v0.0.1-beta.1";
const STABLE: &str = "v0.0.1";

#[test]
fn pypi_uploads_stable_tags_only() {
    let job = job(&read(".github/workflows/release.yml"), "pypi");
    let mode = step(&job, "id: mode");
    assert_eq!(outputs(&mode, RC), "publish=false\n");
    assert_eq!(outputs(&mode, BETA), "publish=false\n");
    assert_eq!(outputs(&mode, STABLE), "publish=true\n");
    let upload = step(&job, "twine upload");
    assert!(upload.contains("        if: steps.mode.outputs.publish == 'true'\n"));
}

#[test]
fn npm_only_dry_runs_a_release_candidate() {
    let wf = read(".github/workflows/release.yml");
    for name in ["npm", "node-npm"] {
        let job = job(&wf, name);
        let mode = step(&job, "id: mode");
        assert!(outputs(&mode, RC).contains("dry_run=true\n"), "{name}");
        let beta = outputs(&mode, BETA);
        assert!(beta.contains("dry_run=false\n"), "{name}: {beta}");
        assert!(beta.contains("dist_tag=next\n"), "{name}: {beta}");
        let stable = outputs(&mode, STABLE);
        assert!(stable.contains("dry_run=false\n"), "{name}: {stable}");
        assert!(stable.contains("dist_tag=latest\n"), "{name}: {stable}");
        let publish = step(&job, "&& npm publish ");
        assert!(publish.contains("DRY_RUN: ${{ steps.mode.outputs.dry_run }}"));
        assert!(publish.contains("flags+=(--dry-run)"), "{name}");
    }
}

/// npm signs the release in by its workflow identity (trusted publishing):
/// no stored token, an npm that knows how, and a check of every package before
/// the first one is published.
#[test]
fn npm_publishes_without_a_token() {
    let wf = read(".github/workflows/release.yml");
    for gone in ["NPM_TOKEN", "NODE_AUTH_TOKEN", "_authToken"] {
        assert!(!wf.contains(gone), "release.yml still uses {gone}");
    }
    for name in ["npm", "node-npm"] {
        let job = job(&wf, name);
        assert!(job.contains("      id-token: write\n"), "{name}");
        assert!(step(&job, "actions/setup-node@").contains("node-version: \"24\""));
        let check = step(&job, "check-trust.mjs");
        assert!(check.contains("if: steps.mode.outputs.run == 'true'"));
        assert!(!check.contains("continue-on-error"), "{name}");
        let at = |needle: &str| job.find(needle).unwrap();
        assert!(
            at("check-trust.mjs") < at("&& npm publish "),
            "{name}: check first"
        );
        let mode = step(&job, "id: mode");
        assert_eq!(
            outputs_with(&mode, STABLE, "set", "someone/yonk"),
            "run=false\n",
            "{name}: a fork publishes nothing"
        );
    }
}

/// docs/RELEASING.md sets the trust for exactly the packages the two jobs
/// publish, on this workflow file.
#[test]
fn releasing_doc_trusts_every_npm_package() {
    let doc = read("docs/RELEASING.md");
    let list = doc
        .split("for p in ")
        .nth(1)
        .and_then(|s| s.split("; do").next())
        .expect("the package loop");
    let out = Command::new("bash")
        .args(["-c", &format!("printf '%s\\n' {list}")])
        .output()
        .expect("run bash");
    let mut got: Vec<String> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    let mut want = Vec::new();
    for main in ["yonk-cli", "yonk-node"] {
        let json: serde_json::Value =
            serde_json::from_str(&read(&format!("npm/{main}/package.json"))).unwrap();
        want.push(main.to_string());
        want.extend(
            json["optionalDependencies"]
                .as_object()
                .unwrap()
                .keys()
                .cloned(),
        );
    }
    got.sort();
    want.sort();
    assert_eq!(got, want);
    assert!(doc.contains("--repo kaiserarg/yonk --file release.yml --allow-publish"));
}

#[test]
fn container_images_are_pushed_for_stable_tags_only() {
    for (file, name, id) in [
        ("release.yml", "runner-image", "tags"),
        ("docker.yml", "publish", "version"),
    ] {
        let job = job(&read(&format!(".github/workflows/{file}")), name);
        let mode = step(&job, &format!("id: {id}\n"));
        let rc = outputs(&mode, RC);
        assert!(rc.contains("push=false\n"), "{file}: {rc}");
        assert!(!rc.contains(":latest"), "{file}: {rc}");
        let beta = outputs(&mode, BETA);
        assert!(beta.contains("push=false\n"), "{file}: {beta}");
        let stable = outputs(&mode, STABLE);
        assert!(stable.contains("push=true\n"), "{file}: {stable}");
        assert!(stable.contains(":0.0.1,") && stable.contains(":latest\n"));

        let on = format!("steps.{id}.outputs.push == 'true'");
        let login = step(&job, "docker/login-action@");
        assert!(login.contains(&format!("        if: {on}\n")), "{login}");
        let pushes: Vec<&str> = job.lines().filter(|l| l.contains(" push: ")).collect();
        assert_eq!(pushes, [format!("          push: ${{{{ {on} }}}}")]);
        // The image that wasn't pushed is still run.
        let load = step(&job, "load: true");
        assert!(load.contains(&format!("if: steps.{id}.outputs.push != 'true'")));
    }
}

#[test]
fn homebrew_and_the_action_tag_skip_pre_releases() {
    let wf = read(".github/workflows/release.yml");
    for name in [
        "homebrew-token",
        "homebrew",
        "packaging-update",
        "setup-action-tag",
    ] {
        assert!(
            job(&wf, name).contains("    if: ${{ !contains(github.ref_name, '-') }}\n"),
            "{name}"
        );
    }
    assert!(job(&wf, "brew-audit").contains("    if: ${{ !contains(github.ref_name, '-') && "));
    // The yonk-core wheels have a workflow of their own.
    let publish = job(&read(".github/workflows/pypi.yml"), "publish");
    assert!(publish.contains("if: needs.check-version.outputs.prerelease == 'false'"));
}

/// The audit needs no token of its own, so `homebrew-token` turns it off when
/// there is no tap to publish to.
#[test]
fn homebrew_is_off_without_the_tap_token() {
    let job = job(&read(".github/workflows/release.yml"), "homebrew-token");
    let token = step(&job, "id: token");
    assert_eq!(outputs(&token, STABLE), "present=true\n");
    assert_eq!(
        outputs_with(&token, STABLE, "", "kaiserarg/yonk"),
        "present=false\n"
    );
}

/// Runs the crates.io script with stand-ins for `cargo`, `rustup` and `curl`,
/// and returns the cargo commands it ran. `indexed` is on crates.io already.
fn cargo_calls(tag: &str, token: &str, indexed: &str) -> Vec<String> {
    let job = job(&read(".github/workflows/release.yml"), "crates");
    let script: String = step(&job, "cargo publish")
        .split("        run: |\n")
        .nth(1)
        .expect("run block")
        .lines()
        .map(|l| format!("{}\n", l.strip_prefix("          ").unwrap_or(l)))
        .collect();
    let dir = test_support::TempDir::new("release-crates");
    let log = dir.path().join("log");
    let stubs = r#"
cargo() { echo "$*" >> "$LOG"; }
rustup() { :; }
curl() {
  case "${*: -1}" in
    "https://index.crates.io/yo/nk/$INDEXED") echo '{"name":"x","vers":"0.0.1-beta.1"}' ;;
    *) return 22 ;;
  esac
}
"#;
    let out = Command::new("bash")
        .args(["-e", "-c", &format!("{stubs}{script}")])
        .env("LOG", &log)
        .env("TAG", tag)
        .env("CARGO_REGISTRY_TOKEN", token)
        .env("INDEXED", indexed)
        .output()
        .expect("run bash");
    assert!(
        out.status.success(),
        "{tag}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    calls.lines().map(str::to_string).collect()
}

#[test]
fn crates_io_packages_a_release_candidate_and_publishes_the_rest() {
    let package = "package --workspace --locked";
    let core = "publish --locked -p yonk-core";
    let cli = "publish --locked -p yonk";
    assert_eq!(cargo_calls(RC, "set", ""), [package]);
    assert_eq!(cargo_calls(BETA, "set", ""), [core, cli]);
    assert_eq!(cargo_calls(STABLE, "set", ""), [core, cli]);
    assert!(cargo_calls(BETA, "", "").is_empty());
    // A re-run finishes what a half-failed run left out; another version of
    // the crate in the index doesn't count.
    assert_eq!(cargo_calls(BETA, "set", "yonk-core"), [cli]);
    assert_eq!(cargo_calls(STABLE, "set", "yonk-core"), [core, cli]);
}

/// GitHub cancels a job whose runner image is retired, and these workflows
/// first run on a tag, when it is too late to notice.
#[test]
fn release_builds_use_a_live_macos_image() {
    for file in ["release.yml", "pypi.yml"] {
        let wf = read(&format!(".github/workflows/{file}"));
        let macos: Vec<&str> = wf
            .lines()
            .filter_map(|l| l.trim().strip_prefix("os: macos-"))
            .collect();
        assert!(!macos.is_empty(), "{file}");
        assert!(macos.iter().all(|v| *v == "15"), "{file}: {macos:?}");
    }
}
