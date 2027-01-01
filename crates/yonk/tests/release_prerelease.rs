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

/// A fake `npm` for the steps of the publishing jobs. `npm view <p> dist-tags`
/// answers with `$VIEW_OUT` and `$VIEW_EXIT`, no version is published yet, and
/// `npm publish` and `npm dist-tag` are logged; `$NEXT_EXIT` is what the latter
/// exits with, and publishing `$FAIL_PUBLISH` fails.
const FAKE_NPM: &str = r#"#!/bin/bash
name=$(basename "$PWD")
case "$1 ${3-}" in
  "view dist-tags") echo "ask $2" >> "$LOG"; printf '%s' "$VIEW_OUT"; exit "$VIEW_EXIT" ;;
  view*) exit 1 ;;
  publish*)
    echo "publish $name $*" >> "$LOG"
    if [ "$name" = "$FAIL_PUBLISH" ]; then exit 1; fi ;;
  dist-tag*) cat > /dev/null; echo "$*" >> "$LOG"; exit "$NEXT_EXIT" ;;
  *) echo "unexpected: npm $*" >&2; exit 9 ;;
esac
"#;

/// What npm does in one run of a publishing job.
#[derive(Clone, Copy)]
struct Npm<'a> {
    view: (&'a str, &'a str),
    next_exit: &'a str,
    fail_publish: &'a str,
}

struct NpmRun {
    /// Every `npm view <package> dist-tags`, `publish` and `dist-tag` call.
    calls: Vec<String>,
    /// stdout and stderr of the steps.
    text: String,
    ok: bool,
}

/// Runs the "how to publish", dist-tag and publish steps of a job for `tag`,
/// for one platform package and the main one. None without node.
fn npm_release(job_name: &str, main: &str, tag: &str, npm: Npm) -> Option<NpmRun> {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("node not found on PATH; skipping (CI has it)");
        return None;
    }
    let job = job(&read(".github/workflows/release.yml"), job_name);
    let mode = outputs(&step(&job, "id: mode"), tag);
    let get = |outputs: &str, key: &str| {
        outputs
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{key}=")))
            .map(str::to_string)
    };
    let dir = test_support::TempDir::new("release-npm");
    let (bin, log) = (dir.path().join("bin"), dir.path().join("log"));
    std::fs::create_dir(&bin).unwrap();
    // Another process creates the script: one that this process had open for
    // writing can be "text file busy" while another test starts a command.
    std::fs::write(dir.path().join("npm.sh"), FAKE_NPM).unwrap();
    let install = Command::new("install")
        .args(["-m", "755"])
        .args([dir.path().join("npm.sh"), bin.join("npm")])
        .status()
        .expect("run install");
    assert!(install.success());
    std::fs::create_dir(dir.path().join("npm")).unwrap();
    std::os::unix::fs::symlink(
        test_support::manifest_dir().join("../../npm/scripts"),
        dir.path().join("npm/scripts"),
    )
    .unwrap();
    let mut dirs = String::new();
    for name in ["platform", main] {
        let d = dir.path().join(name);
        std::fs::create_dir(&d).unwrap();
        std::fs::write(d.join("package.json"), format!("{{\"name\":\"{name}\"}}")).unwrap();
        dirs.push_str(&format!("{}\n", d.display()));
    }
    for file in ["npm-dirs.txt", "npm-node-dirs.txt"] {
        std::fs::write(dir.path().join(file), &dirs).unwrap();
    }
    let output = dir.path().join("output");
    std::fs::write(&output, "").unwrap();
    let mut text = String::new();
    let mut run = |script: &str, dist_tag: &str| {
        let path = std::env::var("PATH").unwrap_or_default();
        let out = Command::new("bash")
            .args(["-e", "-c", script])
            .current_dir(dir.path())
            .env("PATH", format!("{}:{path}", bin.display()))
            .env("GITHUB_OUTPUT", &output)
            .env("LOG", &log)
            .env("VIEW_OUT", npm.view.0)
            .env("VIEW_EXIT", npm.view.1)
            .env("NEXT_EXIT", npm.next_exit)
            .env("FAIL_PUBLISH", npm.fail_publish)
            .env("VERSION", get(&mode, "version").unwrap())
            .env("DRY_RUN", get(&mode, "dry_run").unwrap())
            .env("DIST_TAG", dist_tag)
            .output()
            .expect("run bash");
        text.push_str(&String::from_utf8_lossy(&out.stdout));
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        out.status.success()
    };

    // The `if:` of the dist-tag step, as GitHub reads it.
    let pick = step(&job, "id: tag\n");
    assert!(pick.contains(
        "        if: steps.mode.outputs.run == 'true' && steps.mode.outputs.dry_run == 'false' \
         && steps.mode.outputs.dist_tag == 'next'\n"
    ));
    let mut ok = true;
    if mode.contains("dry_run=false\n") && mode.contains("dist_tag=next\n") {
        let script = pick.split("        run: ").nth(1).expect("run");
        ok = run(script, "");
    }
    if ok {
        let publish = step(&job, "&& npm publish ");
        assert!(publish.contains(
            "DIST_TAG: ${{ steps.tag.outputs.dist_tag || steps.mode.outputs.dist_tag }}\n"
        ));
        let script: String = publish
            .split("        run: |\n")
            .nth(1)
            .expect("run block")
            .lines()
            .map(|l| format!("{}\n", l.strip_prefix("          ").unwrap_or(l)))
            .collect();
        let picked = get(&std::fs::read_to_string(&output).unwrap(), "dist_tag");
        ok = run(&script, &picked.or_else(|| get(&mode, "dist_tag")).unwrap());
    }
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    let calls = calls.lines().map(str::to_string).collect();
    Some(NpmRun { calls, text, ok })
}

const NPM_JOBS: [(&str, &str); 2] = [("npm", "yonk-cli"), ("node-npm", "yonk-node")];
const BETA_2: &str = "v0.0.1-beta.2";
const ON_BETA: Npm = Npm {
    view: (r#"{"latest":"0.0.1-beta.1","next":"0.0.1-beta.1"}"#, "0"),
    next_exit: "0",
    fail_publish: "",
};

#[test]
fn a_beta_is_npms_latest_until_there_is_a_stable_version() {
    let no_version = r#"{"error":{"code":"E404","summary":"Not Found"}}"#;
    for (view, want) in [
        ((no_version, "1"), "latest"),
        ((r#"{"next":"0.0.1-beta.1"}"#, "0"), "latest"),
        (ON_BETA.view, "latest"),
        ((r#"{"latest":"1.0.0-rc.1+build"}"#, "0"), "latest"),
        ((r#"{"latest":"0.0.1","next":"0.0.2-beta.1"}"#, "0"), "next"),
        // Build metadata with a hyphen is no pre-release.
        ((r#"{"latest":"0.0.1+a-b"}"#, "0"), "next"),
    ] {
        for (job, main) in NPM_JOBS {
            let Some(run) = npm_release(job, main, BETA_2, Npm { view, ..ON_BETA }) else {
                return;
            };
            assert!(run.ok, "{job} {view:?}: {}", run.text);
            // Asked once, for the main package, before the first publish.
            let mut calls = vec![format!("ask {main}")];
            for name in ["platform", main] {
                calls.push(format!(
                    "publish {name} publish --access public --tag {want} --provenance"
                ));
                if want == "latest" {
                    calls.push(format!("dist-tag add {name}@0.0.1-beta.2 next"));
                }
            }
            assert_eq!(run.calls, calls, "{job} {view:?}");
            assert!(!run.text.contains("::notice::"), "{}", run.text);
        }
    }
}

#[test]
fn a_beta_is_not_published_when_npms_latest_cant_be_read() {
    for view in [
        (
            r#"{"error":{"code":"ECONNREFUSED","summary":"failed"}}"#,
            "1",
        ),
        (r#"{"error":{"code":"E500","summary":"failed"}}"#, "1"),
        ("", "1"),
        ("", "0"),
        ("<html>", "0"),
        ("null", "0"),
        ("[]", "0"),
        (r#"{"error":{"code":"E404"}}"#, "0"),
        (r#"{"latest":"0.0.1-beta.1"}"#, "1"),
        (r#"{"latest":"newest"}"#, "0"),
    ] {
        for (job, main) in NPM_JOBS {
            let Some(run) = npm_release(job, main, BETA_2, Npm { view, ..ON_BETA }) else {
                return;
            };
            assert!(!run.ok, "{job} {view:?}");
            assert_eq!(run.calls, [format!("ask {main}")], "{job} {view:?}");
            assert!(
                run.text.contains("::error::can't read npm's"),
                "{}",
                run.text
            );
        }
    }
}

#[test]
fn npm_is_not_asked_for_a_release_candidate_or_a_stable_tag() {
    for (tag, flags) in [
        (RC, "--access public --tag next --dry-run"),
        (STABLE, "--access public --tag latest --provenance"),
    ] {
        for (job, main) in NPM_JOBS {
            let Some(run) = npm_release(job, main, tag, ON_BETA) else {
                return;
            };
            assert!(run.ok, "{job} {tag}: {}", run.text);
            let want = ["platform", main].map(|n| format!("publish {n} publish {flags}"));
            assert_eq!(run.calls, want, "{job} {tag}");
        }
    }
}

/// npm moves `next` only for a trust with "Allow npm dist-tag": without it the
/// release succeeds and names the command, also when a later publish fails.
#[test]
fn a_refused_next_is_a_notice_with_the_command() {
    for (job, main) in NPM_JOBS {
        for (fail_publish, left) in [("", format!("platform {main}")), (main, "platform".into())] {
            let npm = Npm {
                next_exit: "1",
                fail_publish,
                ..ON_BETA
            };
            let Some(run) = npm_release(job, main, BETA_2, npm) else {
                return;
            };
            assert_eq!(run.ok, fail_publish.is_empty(), "{job}: {}", run.text);
            let command =
                format!("for p in {left}; do npm dist-tag add \"$p@0.0.1-beta.2\" next; done");
            let notices: Vec<&str> = run
                .text
                .lines()
                .filter(|l| l.starts_with("::notice::"))
                .collect();
            assert_eq!(notices.len(), 1, "{job}: {}", run.text);
            assert!(notices[0].contains(&command), "{job}: {}", notices[0]);
        }
    }
    let doc = read("docs/RELEASING.md");
    assert!(doc.contains("npm dist-tag add yonk-cli@\"$VERSION\" next"));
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
