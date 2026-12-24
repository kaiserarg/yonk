//! A release candidate tag runs the release pipeline without publishing a
//! package. Runs the "may this tag publish?" script of each publishing job of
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
        .env("NPM_TOKEN", "set")
        .env("PYPI_API_TOKEN", "set")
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
const STABLE: &str = "v0.0.1";

#[test]
fn pypi_uploads_stable_tags_only() {
    let job = job(&read(".github/workflows/release.yml"), "pypi");
    let mode = step(&job, "id: mode");
    assert_eq!(outputs(&mode, RC), "publish=false\n");
    assert_eq!(outputs(&mode, "v0.0.1-beta.1"), "publish=false\n");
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
        assert!(outputs(&mode, STABLE).contains("dry_run=false\n"), "{name}");
        let publish = step(&job, "&& npm publish ");
        assert!(publish.contains("DRY_RUN: ${{ steps.mode.outputs.dry_run }}"));
        assert!(publish.contains("flags+=(--dry-run)"), "{name}");
    }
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
        "brew-audit",
        "homebrew",
        "packaging-update",
        "setup-action-tag",
    ] {
        assert!(
            job(&wf, name).contains("    if: ${{ !contains(github.ref_name, '-') }}\n"),
            "{name}"
        );
    }
    // The yonk-core wheels have a workflow of their own.
    let publish = job(&read(".github/workflows/pypi.yml"), "publish");
    assert!(publish.contains("if: needs.check-version.outputs.prerelease == 'false'"));
}

/// crates.io: a pre-release leaves the script before `cargo publish`.
#[test]
fn crates_io_stops_before_publishing_a_pre_release() {
    let job = job(&read(".github/workflows/release.yml"), "crates");
    let publish = step(&job, "cargo publish");
    let (before, _) = publish.split_once("cargo publish").unwrap();
    let (_, guard) = before.split_once("            *-*)\n").expect("guard");
    assert!(guard.contains("              exit 0\n"), "{guard}");
}
