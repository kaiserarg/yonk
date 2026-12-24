//! Runs the packaging tests (install.sh and the Homebrew formula renderer,
//! owned by `packaging/`) as part of `cargo test`, so CI and swarm/verify.sh
//! cover them. The install/formula assertions live in
//! `packaging/tests/test-install.sh`; the release asset contract checks
//! (release.yml vs install.sh, the formula and packaging/README.md) are below.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;
use std::process::{Command, Output};

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

#[test]
fn install_script_against_fake_release() {
    let root = repo_root();
    let out = Command::new("sh")
        .arg(root.join("packaging/tests/test-install.sh"))
        .output()
        .expect("run sh");
    assert!(
        out.status.success(),
        "packaging tests failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn publish_tap_against_local_bare_repo() {
    let root = repo_root();
    let out = Command::new("sh")
        .arg(root.join("packaging/tests/test-publish-tap.sh"))
        .output()
        .expect("run sh");
    assert!(
        out.status.success(),
        "publish-tap tests failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// shellcheck is preinstalled on GitHub's ubuntu runners; locally it runs
/// only when installed.
#[test]
fn shellcheck_packaging_scripts() {
    let root = repo_root();
    let Ok(out) = Command::new("shellcheck")
        .args(["-s", "sh"])
        .arg(root.join("install.sh"))
        .arg(root.join("packaging/homebrew/render-formula.sh"))
        .arg(root.join("packaging/homebrew/audit-formula.sh"))
        .arg(root.join("packaging/homebrew/publish-tap.sh"))
        .arg(root.join("packaging/tests/test-install.sh"))
        .arg(root.join("packaging/tests/test-publish-tap.sh"))
        .output()
    else {
        eprintln!("shellcheck not found on PATH; skipping (CI runs it)");
        return;
    };
    assert!(
        out.status.success(),
        "shellcheck failed:\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

// ---------------------------------------------------------------------------
// Release asset contract: .github/workflows/release.yml must produce exactly
// the asset names that install.sh, the Homebrew formula template and
// packaging/README.md expect (unversioned `yonk-<target>.tar.gz` with the
// binary at the archive root, plus one `SHA256SUMS`).
// ---------------------------------------------------------------------------

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

/// Every `yonk-<target>.tar.gz` literal (with a concrete target) in `text`.
fn tarball_names(text: &str) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    let mut rest = text;
    while let Some(i) = rest.find("yonk-") {
        let tail = &rest[i..];
        let len = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'))
            .unwrap_or(tail.len());
        let word = &tail[..len];
        if let Some(target) = word
            .strip_prefix("yonk-")
            .and_then(|w| w.strip_suffix(".tar.gz"))
        {
            if !target.is_empty() && target.contains('-') {
                out.insert(word.to_string());
            }
        }
        rest = &tail[5..];
    }
    out
}

/// The `- target: <triple>` entries of the release build matrix.
fn release_targets(release: &str) -> Vec<String> {
    release
        .lines()
        .filter_map(|l| l.trim().strip_prefix("- target:"))
        .map(|t| t.trim().to_string())
        .collect()
}

/// The non-Windows release assets, named the way release.yml names them.
fn release_tarballs(release: &str) -> std::collections::BTreeSet<String> {
    release_targets(release)
        .into_iter()
        .filter(|t| !t.contains("windows"))
        .map(|t| format!("yonk-{t}.tar.gz"))
        .collect()
}

#[test]
fn release_workflow_archive_naming_matches_contract() {
    let release = read(".github/workflows/release.yml");
    // Unversioned name, binary at the archive root, one SHA256SUMS over all
    // archives, attached to a release tagged v<version>.
    for needle in [
        r#"asset="yonk-${TARGET}.tar.gz""#,
        r#"tar -C stage -czf "dist/${asset}" yonk"#,
        "> SHA256SUMS",
        r#"tags: ["v*"]"#,
        "dist/*",
    ] {
        assert!(
            release.contains(needle),
            "release.yml no longer contains `{needle}`; update packaging/README.md, install.sh and the formula together"
        );
    }
    for line in release
        .lines()
        .filter(|l| l.trim_start().starts_with("asset="))
    {
        assert!(
            !line.to_ascii_lowercase().contains("version") && !line.contains("TAG"),
            "release asset names must not carry the version: {line}"
        );
    }
}

#[test]
fn release_assets_match_formula_and_readme() {
    let release = read(".github/workflows/release.yml");
    let built = release_tarballs(&release);
    assert_eq!(built.len(), 4, "expected four unix targets, got {built:?}");

    let formula = read("packaging/homebrew/yonk.rb.in");
    assert_eq!(
        tarball_names(&formula),
        built,
        "formula template URLs differ from the release.yml build matrix"
    );
    for asset in &built {
        let url = format!("releases/download/v@VERSION@/{asset}");
        assert!(formula.contains(&url), "formula lacks {url}");
    }

    let readme = read("packaging/README.md");
    assert_eq!(
        tarball_names(&readme),
        built,
        "packaging/README.md asset table differs from release.yml"
    );
    assert!(readme.contains("`SHA256SUMS`"));

    // The release job's own presence check must cover the same four assets.
    let start = release
        .find("for t in ")
        .expect("release.yml target check loop");
    let end = start + release[start..].find("; do").expect("end of the loop list");
    let checked: std::collections::BTreeSet<String> = release[start + "for t in ".len()..end]
        .split(|c: char| c.is_whitespace() || c == '\\')
        .filter(|w| !w.is_empty())
        .map(|t| format!("yonk-{t}.tar.gz"))
        .collect();
    assert_eq!(checked, built, "release.yml SHA256SUMS check list drifted");
}

#[test]
fn release_assets_cover_install_script_targets() {
    let release = read(".github/workflows/release.yml");
    let built = release_tarballs(&release);
    let install = read("install.sh");
    assert!(install.contains(r#"asset="yonk-$target.tar.gz""#));
    assert!(install.contains(r#""$base/SHA256SUMS""#));
    assert!(install.contains("releases/latest/download") || install.contains("releases/download"));
    // Every (os, arch) pair detect_target can print must be built.
    for arch in ["x86_64", "aarch64"] {
        assert!(
            install.contains(&format!("arch={arch}")),
            "install.sh lost arch {arch}"
        );
        for suffix in ["unknown-linux-gnu", "apple-darwin"] {
            assert!(install.contains(&format!("%s-{suffix}")));
            let asset = format!("yonk-{arch}-{suffix}.tar.gz");
            assert!(
                built.contains(&asset),
                "install.sh can ask for {asset}, release.yml does not build it"
            );
        }
    }
}

/// yonk-srao: both version bumps in docs/RELEASING.md (section 2, and the
/// pre-release branch in 8.3) also bump `server.json` (its own version and the
/// `yonk-cli` package's) and the Claude plugin's `plugin.json`, which the
/// listings tests pin to the workspace version, and the runner Helm chart's
/// `appVersion`. Runs each block's `perl -pi`
/// lines on scratch copies and checks every version moved.
#[test]
fn releasing_bump_steps_update_server_and_plugin_json() {
    let doc = read("docs/RELEASING.md");
    let bump_blocks: Vec<&str> = doc
        .split("```sh\n")
        .skip(1)
        .map(|b| b.split("```").next().unwrap_or_default())
        .filter(|b| b.contains("cargo update --workspace"))
        .collect();
    assert_eq!(
        bump_blocks.len(),
        2,
        "expected the bump in section 2 and in 8.3"
    );
    let files = [
        "Cargo.toml",
        "server.json",
        "integrations/claude-plugin/.claude-plugin/plugin.json",
        "packaging/runner/helm/yonk-runner/Chart.yaml",
    ];
    for (i, block) in bump_blocks.iter().enumerate() {
        let edits: String = block
            .lines()
            .filter(|l| l.starts_with("perl -pi "))
            .map(|l| format!("{l}\n"))
            .collect();
        let dir = std::env::temp_dir().join(format!("yonk-bump-{}-{i}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for f in files {
            let to = dir.join(f);
            std::fs::create_dir_all(to.parent().expect("parent")).expect("mkdir");
            std::fs::copy(repo_root().join(f), &to).expect("copy");
        }
        let version = "9.8.7-rc.6";
        let out = Command::new("bash")
            .args(["-euo", "pipefail", "-c", &edits])
            .current_dir(&dir)
            .env("VERSION", version)
            .output()
            .expect("run bash");
        assert!(
            out.status.success(),
            "bump block {i} failed:\n{edits}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let json = |f: &str| -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(dir.join(f)).expect("read"))
                .unwrap_or_else(|e| panic!("bump block {i} broke {f}: {e}"))
        };
        let server = json("server.json");
        assert_eq!(server["version"], version, "block {i}: server.json version");
        assert_eq!(
            server["packages"][0]["version"], version,
            "block {i}: server.json package version"
        );
        let plugin = json("integrations/claude-plugin/.claude-plugin/plugin.json");
        assert_eq!(plugin["version"], version, "block {i}: plugin.json version");
        // yonk-egi9: the runner chart's appVersion is its default image tag.
        let chart =
            std::fs::read_to_string(dir.join("packaging/runner/helm/yonk-runner/Chart.yaml"))
                .expect("read Chart.yaml");
        assert_eq!(
            chart
                .matches(&format!("\nappVersion: \"{version}\"\n"))
                .count(),
            1,
            "block {i}: Chart.yaml appVersion"
        );
        let cargo = std::fs::read_to_string(dir.join("Cargo.toml")).expect("read Cargo.toml");
        assert_eq!(
            cargo.matches(&format!("version = \"{version}\"")).count(),
            2,
            "block {i}: Cargo.toml workspace and yonk-core versions"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The body of the top-level job `name` in a workflow file: the lines after
/// `  name:` up to the next two-space-indented key.
fn workflow_job<'a>(workflow: &'a str, name: &str) -> &'a str {
    let header = format!("\n  {name}:\n");
    let start = workflow
        .find(&header)
        .unwrap_or_else(|| panic!("no job `{name}`"))
        + header.len();
    let rest = &workflow[start..];
    let end = rest
        .match_indices('\n')
        .map(|(i, _)| i + 1)
        .find(|&i| {
            let line = &rest[i..];
            line.starts_with("  ") && !line.starts_with("   ") && !line.starts_with("  #")
        })
        .unwrap_or(rest.len());
    &rest[..end]
}

/// yonk-b4l: the release workflow audits the release's formula with
/// brew-audit.yml (called with the release version) before the homebrew job
/// pushes it to the tap, and only for the stable tags the tap tracks.
#[test]
fn release_audits_the_formula_before_the_tap_push() {
    let root = repo_root();
    let release = std::fs::read_to_string(root.join(".github/workflows/release.yml"))
        .expect("read release.yml");
    let audit_wf = std::fs::read_to_string(root.join(".github/workflows/brew-audit.yml"))
        .expect("read brew-audit.yml");

    // brew-audit.yml is callable and takes the version.
    let on = audit_wf.split("\njobs:").next().unwrap_or_default();
    let call = on
        .split("  workflow_call:")
        .nth(1)
        .expect("brew-audit.yml has a workflow_call trigger");
    assert!(
        call.contains("      version:"),
        "workflow_call takes a version input"
    );

    let stable_only = "    if: ${{ !contains(github.ref_name, '-') }}\n";
    let audit = workflow_job(&release, "brew-audit");
    assert!(
        audit.contains("    uses: ./.github/workflows/brew-audit.yml\n"),
        "brew-audit job calls brew-audit.yml:\n{audit}"
    );
    assert!(
        audit.contains("version: ${{ needs.check-version.outputs.version }}"),
        "brew-audit job passes the release version:\n{audit}"
    );
    assert!(
        audit.contains("needs: [check-version, release, homebrew-token]"),
        "brew-audit runs after the GitHub Release exists:\n{audit}"
    );
    assert!(
        audit.contains(
            "    if: ${{ !contains(github.ref_name, '-') && needs.homebrew-token.outputs.present == 'true' }}\n"
        ),
        "brew-audit skips pre-releases, which the tap does not track, and a missing tap token:\n{audit}"
    );

    let tap = workflow_job(&release, "homebrew");
    let needs = tap
        .lines()
        .find(|l| l.trim_start().starts_with("needs:"))
        .expect("homebrew job has needs");
    assert!(
        needs.contains("brew-audit"),
        "homebrew job waits for brew-audit: {needs}"
    );
    // A job-level `if` with always()/failure()/cancelled() would push after a
    // failed or skipped audit; the plain stable-tag condition keeps success().
    let job_ifs: Vec<&str> = tap.lines().filter(|l| l.starts_with("    if:")).collect();
    assert_eq!(
        job_ifs,
        [stable_only.trim_end_matches('\n')],
        "homebrew job's only job-level `if` is the stable-tag check"
    );
    for status_fn in ["always()", "failure()", "cancelled()"] {
        assert!(
            !tap.contains(status_fn),
            "homebrew job must not override the needs check with {status_fn}"
        );
    }
    assert!(
        tap.contains("sh packaging/homebrew/publish-tap.sh \"$VERSION\""),
        "homebrew job renders and pushes the formula with publish-tap.sh:\n{tap}"
    );
}

/// yonk-kj9: the homebrew job is safe to ship before the tap token exists.
/// With `HOMEBREW_TAP_TOKEN` unset the step exits 0 with an annotation, and it
/// does so before it downloads anything or touches the tap, so a release
/// without the secret stays green.
#[test]
fn homebrew_job_skips_cleanly_without_the_tap_token() {
    let root = repo_root();
    let release = std::fs::read_to_string(root.join(".github/workflows/release.yml"))
        .expect("read release.yml");
    let tap = workflow_job(&release, "homebrew");

    assert!(
        tap.contains("HOMEBREW_TAP_TOKEN: ${{ secrets.HOMEBREW_TAP_TOKEN }}"),
        "homebrew job reads the token from the repository secret:\n{tap}"
    );
    let guard = tap
        .find("if [ -z \"${HOMEBREW_TAP_TOKEN}\" ]; then")
        .expect("homebrew job checks for an empty HOMEBREW_TAP_TOKEN");
    let after_guard = &tap[guard..];
    let fi = after_guard
        .find("\n")
        .and_then(|first| after_guard[first..].find("fi\n").map(|end| first + end));
    let block = &after_guard[..fi.expect("the token guard has a closing fi")];
    assert!(
        block.contains("::warning::") || block.contains("::notice::"),
        "a missing token is reported as an annotation, not an error:\n{block}"
    );
    assert!(
        block.contains("exit 0"),
        "a missing token ends the step successfully:\n{block}"
    );
    assert!(
        !block.contains("exit 1"),
        "a missing token must not fail the release:\n{block}"
    );
    for side_effect in [
        "gh release download",
        "git clone",
        "packaging/homebrew/publish-tap.sh",
    ] {
        let at = tap
            .find(side_effect)
            .unwrap_or_else(|| panic!("homebrew job runs {side_effect}:\n{tap}"));
        assert!(
            at > guard,
            "{side_effect} must come after the token guard, so nothing runs without the secret"
        );
    }
}

/// The `needs:` list of a job, e.g. `needs: [check-version, build]`.
fn job_needs(job: &str) -> Vec<String> {
    let line = job
        .lines()
        .find(|l| l.starts_with("    needs:"))
        .unwrap_or_else(|| panic!("job has no needs:\n{job}"));
    line.trim_start()
        .trim_start_matches("needs:")
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect()
}

/// Asserts that job `name` of release.yml needs the `release` job and that
/// no job-level `if` overrides that with a status function, which would run
/// it after a failed release.
fn assert_waits_for_github_release(release: &str, name: &str) {
    let job = workflow_job(release, name);
    let needs = job_needs(job);
    assert!(
        needs.iter().any(|n| n == "release"),
        "{name} job must need the release job, got {needs:?}"
    );
    for job_if in job.lines().filter(|l| l.starts_with("    if:")) {
        for status_fn in ["always()", "failure()", "cancelled()"] {
            assert!(
                !job_if.contains(status_fn),
                "{name} job must not override the needs check with {status_fn}: {job_if}"
            );
        }
    }
}

/// yonk-0zi: crates.io versions are permanent, so the `crates` job waits for
/// the GitHub Release job. When `release` fails, nothing reaches crates.io and
/// the tag can still be moved.
#[test]
fn crates_publish_waits_for_the_github_release() {
    let release = read(".github/workflows/release.yml");
    assert_waits_for_github_release(&release, "crates");
}

/// yonk-owph: npm versions are permanent too, so the `npm` job also waits for
/// the GitHub Release job; a failed release publishes nothing to npm.
#[test]
fn npm_publish_waits_for_the_github_release() {
    let release = read(".github/workflows/release.yml");
    assert_waits_for_github_release(&release, "npm");
    // Every job that publishes outside GitHub is gated the same way.
    for job in ["crates", "brew-audit", "homebrew", "runner-image"] {
        assert_waits_for_github_release(&release, job);
    }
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

/// Write in a child so another test's fork cannot inherit a writable
/// descriptor and cause ETXTBSY when we immediately execute the script.
fn write_fake(bin: &std::path::Path, name: &str, body: &str) {
    let out = Command::new("sh")
        .args(["-c", r#"printf "%s" "$2" > "$1" && chmod 755 "$1""#, "sh"])
        .arg(bin.join(name))
        .arg(format!("#!/bin/sh\n{body}"))
        .output()
        .expect("run sh to write fake");
    assert!(
        out.status.success(),
        "write fake {name}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// How often [`run_retrying_etxtbsy`] runs a command that hit ETXTBSY
/// before it gives up and returns the failure.
const ETXTBSY_ATTEMPTS: u32 = 20;

/// Whether running a process failed with ETXTBSY ("Text file busy"):
/// either the spawn itself (errno 26 on Linux and macOS) or, for a shell
/// that execs the binary, the shell's error message.
fn text_file_busy(res: &std::io::Result<Output>) -> bool {
    match res {
        Err(e) => e.raw_os_error() == Some(26),
        Ok(out) => {
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("Text file busy")
        }
    }
}

/// Retry only replayable commands and return the last failure on exhaustion.
fn run_retrying_etxtbsy(mut make: impl FnMut() -> Command) -> (std::io::Result<Output>, u32) {
    let mut attempt = 1;
    loop {
        let res = make().output();
        if attempt >= ETXTBSY_ATTEMPTS || !text_file_busy(&res) {
            return (res, attempt);
        }
        std::thread::sleep(std::time::Duration::from_millis(10 * u64::from(attempt)));
        attempt += 1;
    }
}

#[test]
fn fake_scripts_run_while_other_threads_spawn() {
    let dir = test_support::TempDir::new("fake-spawn");
    std::thread::scope(|scope| {
        for worker in 0..4 {
            let bin = dir.path();
            scope.spawn(move || {
                for i in 0..25 {
                    let name = format!("fake-{worker}-{i}");
                    write_fake(bin, &name, "echo ok\n");
                    let out = Command::new(bin.join(name)).output().unwrap();
                    assert!(out.status.success(), "{out:?}");
                    assert_eq!(out.stdout, b"ok\n");
                }
            });
        }
    });
}

#[cfg(target_os = "linux")]
#[test]
fn retry_outlasts_a_busy_script() {
    let dir = test_support::TempDir::new("busy-script");
    write_fake(&dir, "busy", "echo ok\n");
    let path = dir.join("busy");
    let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    let busy = Command::new(&path).output();
    assert!(text_file_busy(&busy), "{busy:?}");
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(150));
        drop(file);
    });
    let (res, attempts) = run_retrying_etxtbsy(|| {
        let mut cmd = Command::new("bash");
        cmd.args(["-c", r#""$1""#, "bash"]).arg(&path);
        cmd
    });
    release.join().unwrap();
    let out = res.unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"ok\n");
    assert!(attempts > 1);

    let (res, attempts) = run_retrying_etxtbsy(|| Command::new("false"));
    assert!(!res.unwrap().status.success());
    assert_eq!(attempts, 1);
}

/// Runs a workflow step `script` under bash in a scratch directory, with each
/// `(name, body)` in `fakes` as an executable on PATH (`$FAKE_LOG` is the log
/// file they can append to) and `envs` set. Returns the log lines and what the
/// step wrote to `$GITHUB_OUTPUT`. `setup` prepares the scratch directory.
fn run_step(
    label: &str,
    script: &str,
    fakes: &[(&str, &str)],
    envs: &[(&str, &str)],
    setup: impl FnOnce(&std::path::Path),
) -> (Vec<String>, String) {
    let dir = std::env::temp_dir().join(format!(
        "yonk-step-{}-{}",
        std::process::id(),
        label.replace(|c: char| !c.is_ascii_alphanumeric(), "_")
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let bin = dir.join("bin");
    let work = dir.join("work");
    std::fs::create_dir_all(&bin).expect("mkdir bin");
    std::fs::create_dir_all(&work).expect("mkdir work");
    setup(&work);
    let log = dir.join("fake.log");
    let outputs = dir.join("github_output");
    for (name, body) in fakes {
        write_fake(&bin, name, body);
    }
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = Command::new("bash")
        .arg("-c")
        .arg(script)
        .current_dir(&work)
        .env("PATH", path)
        .env("FAKE_LOG", &log)
        .env("GITHUB_OUTPUT", &outputs)
        .env("RUNNER_TEMP", &dir)
        .envs(envs.iter().copied())
        .output()
        .expect("run bash");
    assert!(
        out.status.success(),
        "step failed for {label}:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let lines = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect();
    let written = std::fs::read_to_string(&outputs).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&dir);
    (lines, written)
}

/// Runs the crates job's publish script for `tag` with fake `cargo` and
/// `rustup` on PATH and a token set; returns every cargo command line.
fn crates_commands_for_tag(tag: &str) -> Vec<String> {
    let release = read(".github/workflows/release.yml");
    let script = step_script(
        workflow_job(&release, "crates"),
        "Publish yonk-core, then yonk",
    );
    let dir = std::env::temp_dir().join(format!(
        "yonk-crates-{}-{}",
        std::process::id(),
        tag.replace(['.', '-'], "_")
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("mkdir");
    let log = dir.join("cargo.log");
    for (name, body) in [
        ("cargo", "echo \"$*\" >> \"$FAKE_LOG\"\n"),
        ("rustup", "exit 0\n"),
        // Neither crate is in the index yet.
        ("curl", "exit 22\n"),
    ] {
        write_fake(&bin, name, body);
    }
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let (out, _) = run_retrying_etxtbsy(|| {
        // Fake cargo appends, so discard any commands from a partial run.
        if let Err(err) = std::fs::remove_file(&log) {
            assert_eq!(
                err.kind(),
                std::io::ErrorKind::NotFound,
                "remove cargo log: {err}"
            );
        }
        let mut cmd = Command::new("bash");
        cmd.arg("-c")
            .arg(&script)
            .env("PATH", &path)
            .env("FAKE_LOG", &log)
            .env("TAG", tag)
            .env("CARGO_REGISTRY_TOKEN", "fake-token");
        cmd
    });
    let out = out.expect("run bash");
    assert!(
        out.status.success(),
        "crates script failed for {tag}:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let commands = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect();
    let _ = std::fs::remove_dir_all(&dir);
    commands
}

/// yonk-ciz: a release candidate never publishes to crates.io (versions there
/// are permanent), even with the token set; it only packages the crates. Any
/// other tag publishes yonk-core, then yonk.
#[test]
fn crates_job_never_publishes_a_release_candidate() {
    for tag in ["v0.0.1-rc.1", "v1.2.3-rc.2"] {
        let cmds = crates_commands_for_tag(tag);
        assert!(
            !cmds.iter().any(|c| c.starts_with("publish")),
            "{tag} must not run cargo publish, ran {cmds:?}"
        );
        assert_eq!(cmds, ["package --workspace --locked"], "{tag}");
    }
    for tag in ["v0.1.0", "v1.2.3", "v1.2.3-beta.2", "v1.0.0-alpha"] {
        assert_eq!(
            crates_commands_for_tag(tag),
            ["publish --locked -p yonk-core", "publish --locked -p yonk"],
            "{tag} publishes yonk-core, then yonk"
        );
    }
}

/// The npm publishing jobs of release.yml: (job, publish step, staged-dirs
/// file, staging directory, last package).
const NPM_JOBS: [(&str, &str, &str, &str, &str); 2] = [
    (
        "npm",
        "Publish (platform packages first, then yonk-cli)",
        "npm-dirs.txt",
        "npm-dist",
        "yonk-cli",
    ),
    (
        "node-npm",
        "Publish (platform packages first, then yonk-node)",
        "npm-node-dirs.txt",
        "npm-node-dist",
        "yonk-node",
    ),
];

/// An npm job's mode for `tag` (the `Decide how to publish` step's outputs)
/// and every `npm publish` command its publish step then runs.
fn npm_publish_for_tag(
    (job_name, publish_step, dirs_file, dist_dir, last): (&str, &str, &str, &str, &str),
    tag: &str,
) -> (String, Vec<String>) {
    let release = read(".github/workflows/release.yml");
    let job = workflow_job(&release, job_name);
    let (_, mode) = run_step(
        &format!("{job_name}-mode-{tag}"),
        &step_script(job, "Decide how to publish"),
        &[],
        &[("TAG", tag), ("NPM_TOKEN", "fake-token")],
        |_| {},
    );
    let get = |key: &str| {
        mode.lines()
            .find_map(|l| l.strip_prefix(&format!("{key}=")))
            .unwrap_or_else(|| panic!("no {key} in the mode outputs for {tag}:\n{mode}"))
            .to_string()
    };
    let (dry_run, dist_tag, version) = (get("dry_run"), get("dist_tag"), get("version"));
    let fakes = [
        // node -p 'require(...).name' <dir>/package.json: the directory name.
        ("node", "basename \"$(dirname \"$3\")\"\n"),
        // `npm view` finds nothing; `npm publish` is logged.
        (
            "npm",
            "if [ \"$1\" = view ]; then exit 1; fi\necho \"$*\" >> \"$FAKE_LOG\"\n",
        ),
    ];
    let envs = [
        ("TAG", tag),
        ("NODE_AUTH_TOKEN", "fake-token"),
        ("VERSION", version.as_str()),
        ("DRY_RUN", dry_run.as_str()),
        ("DIST_TAG", dist_tag.as_str()),
    ];
    let (publishes, _) = run_step(
        &format!("{job_name}-publish-{tag}"),
        &step_script(job, publish_step),
        &fakes,
        &envs,
        |work| {
            let mut dirs = String::new();
            for name in ["linux-x64", "darwin-arm64", last] {
                let d = work.join(dist_dir).join(name);
                std::fs::create_dir_all(&d).expect("mkdir package");
                dirs.push_str(&format!("{}\n", d.display()));
            }
            std::fs::write(work.join(dirs_file), dirs).expect("write the staged-dirs file");
        },
    );
    (dist_tag, publishes)
}

/// yonk-e9m: npm 11 refuses to publish a pre-release version without
/// `--tag`, and without one an rc would become `latest`. Every `npm publish`
/// of a pre-release (the rc dry run included) passes `--tag next`; a stable
/// tag passes `--tag latest`. Both npm jobs (yonk-cli and yonk-node).
#[test]
fn npm_publish_passes_a_dist_tag_for_every_version() {
    for (job, tag, want_tag, dry) in NPM_JOBS.into_iter().flat_map(|job| {
        [
            ("v0.0.1-rc.1", "next", true),
            ("v0.2.0-rc.1", "next", true),
            ("v1.2.3-beta.1", "next", false),
            ("v1.2.3-alpha", "next", false),
            ("v1.2.3", "latest", false),
            ("v0.2.0", "latest", false),
        ]
        .map(|(tag, want, dry)| (job, tag, want, dry))
    }) {
        let (dist_tag, publishes) = npm_publish_for_tag(job, tag);
        let tag = &format!("{} {tag}", job.0);
        assert_eq!(dist_tag, want_tag, "dist-tag for {tag}");
        assert_eq!(
            publishes.len(),
            3,
            "{tag}: one publish per package: {publishes:?}"
        );
        for cmd in &publishes {
            let args: Vec<&str> = cmd.split_whitespace().collect();
            assert_eq!(args.first(), Some(&"publish"), "{tag}: {cmd}");
            let at = args
                .iter()
                .position(|a| *a == "--tag")
                .unwrap_or_else(|| panic!("{tag}: npm publish without --tag: {cmd}"));
            assert_eq!(args.get(at + 1), Some(&want_tag), "{tag}: {cmd}");
            assert_eq!(args.contains(&"--dry-run"), dry, "{tag}: {cmd}");
        }
    }
}

/// yonk-4jcj: docs/RELEASING.md describes the npm job as it is in
/// release.yml: live, a dry run for release candidates, skipped without
/// NPM_TOKEN, and gated on the GitHub Release. Not as disabled.
#[test]
fn releasing_doc_describes_the_live_npm_job() {
    let doc = read("docs/RELEASING.md");
    let release = read(".github/workflows/release.yml");
    let npm = workflow_job(&release, "npm");
    assert!(
        !npm.lines().any(|l| l.trim() == "if: false"),
        "the npm job is live"
    );
    for stale in ["if: false", "yonk-6bp", "publish to npm` is skipped"] {
        assert!(
            !doc.contains(stale),
            "docs/RELEASING.md still describes the npm job as disabled: `{stale}`"
        );
    }
    let section = &doc[doc
        .find("## 4. What the release workflow does")
        .expect("section 4")
        ..doc.find("## 5. Verify the release").expect("section 5")];
    // Each mode of the job's first step, as documented in section 4.
    for (in_workflow, in_doc) in [
        ("NPM_TOKEN is not set", "`NPM_TOKEN` not set"),
        ("*-rc*) dry_run=true", "npm publish --dry-run"),
        ("dist_tag=next", "dist-tag `next`"),
        ("dist_tag=latest", "dist-tag `latest`"),
        (
            "is already on npm; skipping it",
            "already on npm is skipped",
        ),
    ] {
        assert!(
            npm.contains(in_workflow),
            "npm job no longer has `{in_workflow}`"
        );
        assert!(
            section.contains(in_doc),
            "docs/RELEASING.md section 4 does not say `{in_doc}`"
        );
    }
    assert!(job_needs(npm).iter().any(|n| n == "release"));
    assert!(
        section.contains("nothing reaches npm"),
        "section 4 says a failed GitHub Release publishes nothing to npm"
    );
}

/// Runs the runner-image job's tag script for `tag` with a temp
/// GITHUB_OUTPUT; returns the `tags=` value it wrote.
fn runner_image_tags_for(tag: &str) -> String {
    let release = read(".github/workflows/release.yml");
    let job = workflow_job(&release, "runner-image");
    let script = step_script(job, "Decide the image tags");
    let out = std::env::temp_dir().join(format!(
        "yonk-runner-tags-{}-{}",
        std::process::id(),
        tag.replace(['.', '-'], "_")
    ));
    let _ = std::fs::remove_file(&out);
    let status = std::process::Command::new("bash")
        .arg("-c")
        .arg(&script)
        .env("TAG", tag)
        .env("IMAGE", "ghcr.io/kaiserarg/yonk-runner")
        .env("GITHUB_OUTPUT", &out)
        .status()
        .expect("run bash");
    assert!(status.success(), "tag script failed for {tag}");
    let written = std::fs::read_to_string(&out).expect("GITHUB_OUTPUT");
    let _ = std::fs::remove_file(&out);
    written
        .lines()
        .find_map(|l| l.strip_prefix("tags="))
        .expect("tags= output")
        .to_string()
}

/// yonk-ghqv: release.yml publishes the self-hosted runner image from the
/// release's own Linux binaries, for amd64 and arm64, after the GitHub Release
/// step; `latest` moves only on stable tags.
#[test]
fn release_publishes_the_runner_image() {
    let release = read(".github/workflows/release.yml");
    let job = workflow_job(&release, "runner-image");
    assert_waits_for_github_release(&release, "runner-image");
    assert!(
        job_needs(job).iter().any(|n| n == "build"),
        "runner-image job downloads the build artifacts"
    );
    for want in [
        "IMAGE: ghcr.io/kaiserarg/yonk-runner",
        "packages: write",
        "pattern: dist-*-unknown-linux-gnu",
        "sha256sum -c",
        "file: packaging/runner/Dockerfile",
        "target: release",
        "platforms: linux/amd64,linux/arm64",
        "push: ${{ steps.tags.outputs.push == 'true' }}",
        "--network none",
    ] {
        assert!(
            job.contains(want),
            "runner-image job lacks `{want}`:\n{job}"
        );
    }
    // The staging step puts each binary where the Dockerfile's `release`
    // stage reads it: packaging/runner/dist/linux-${TARGETARCH}/yonk.
    let dockerfile = read("packaging/runner/Dockerfile");
    assert!(dockerfile.contains("FROM base AS release"));
    assert!(dockerfile.contains(
        "COPY --chmod=0755 packaging/runner/dist/linux-${TARGETARCH}/yonk /usr/local/bin/yonk"
    ));
    let stage = step_script(job, "Stage the Linux binaries");
    assert!(stage.contains("x86_64:amd64") && stage.contains("aarch64:arm64"));
    assert!(stage.contains(r#"dir="packaging/runner/dist/linux-${pair##*:}""#));
    // Both Linux targets are in the build matrix the artifacts come from.
    let targets = release_targets(&release);
    for t in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        assert!(targets.iter().any(|x| x == t), "build matrix lacks {t}");
    }

    let img = "ghcr.io/kaiserarg/yonk-runner";
    for (tag, want) in [
        ("v1.2.3", format!("{img}:1.2.3,{img}:latest")),
        ("v0.1.0", format!("{img}:0.1.0,{img}:latest")),
        ("v1.2.3-rc.1", format!("{img}:1.2.3-rc.1")),
        ("v0.0.1-beta.2", format!("{img}:0.0.1-beta.2")),
    ] {
        assert_eq!(runner_image_tags_for(tag), want, "tags for {tag}");
    }
}
