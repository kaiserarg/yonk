//! yonk-dkrh: the release workflow runs packaging/aur/update.sh and
//! packaging/homebrew-core/update.sh once the release assets, SHA256SUMS and
//! the crates.io crate exist, uploads the results as an artifact and opens a
//! PR with them. Static checks on the `packaging-update` job of
//! `.github/workflows/release.yml`, plus a run of its update step against a
//! copy of the packaging files with stand-in `gh` and `curl` (no network).

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

/// The body of the top-level job `name`: the lines after `  name:` up to the
/// next two-space-indented key.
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

const JOB: &str = "packaging-update";
const UPDATE_STEP: &str = "Run the packaging update scripts";

#[test]
fn packaging_update_job_runs_after_the_release_and_crates() {
    let release = read(".github/workflows/release.yml");
    let job = workflow_job(&release, JOB);
    let needs_line = job
        .lines()
        .find(|l| l.starts_with("    needs:"))
        .expect("packaging-update has needs:");
    for need in ["check-version", "release", "crates"] {
        assert!(
            needs_line.contains(need),
            "packaging-update must need {need}: {needs_line}"
        );
    }
    // Stable tags only, and no status function that runs it after a failure.
    assert!(job.contains("    if: ${{ !contains(github.ref_name, '-') }}\n"));
    for status_fn in ["always()", "failure()", "cancelled()"] {
        assert!(
            !job.contains(status_fn),
            "packaging-update must not use {status_fn}"
        );
    }
    let update = step_script(job, UPDATE_STEP);
    for needle in [
        "gh release download \"$TAG\" --pattern SHA256SUMS",
        "sh packaging/aur/update.sh \"$VERSION\" \"$RUNNER_TEMP/SHA256SUMS\" \"$crate\"",
        "sh packaging/homebrew-core/update.sh \"$VERSION\"",
    ] {
        assert!(
            update.contains(needle),
            "update step lacks `{needle}`:\n{update}"
        );
    }
    let summary = step_script(job, "Write the patch and the job summary");
    assert!(
        summary.contains("git diff -- packaging/aur packaging/homebrew-core > \"$patch\""),
        "summary step must write the patch:\n{summary}"
    );
    assert!(summary.contains(">> \"$GITHUB_STEP_SUMMARY\""));
    assert!(
        job.contains("name: packaging-v${{ needs.check-version.outputs.version }}")
            && job.contains("packaging-v${{ needs.check-version.outputs.version }}.patch"),
        "packaging-update must upload the patch and files as an artifact"
    );
    assert!(job.contains("ref: ${{ github.event.repository.default_branch }}"));
    // Read-only: it hands over an artifact and never pushes or opens a PR.
    assert!(
        job.contains("permissions:\n      contents: read\n"),
        "{job}"
    );
    for bad in ["contents: write", "git push", "gh pr create"] {
        assert!(!job.contains(bad), "packaging-update must not `{bad}`");
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let dest = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &dest);
            } else {
                std::fs::copy(entry.path(), &dest).unwrap();
            }
        }
    }

    fn exe(path: &Path, body: &str) {
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    const SHA_X86: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const SHA_ARM: &str = "2222222222222222222222222222222222222222222222222222222222222222";

    /// Runs the update step in a scratch repo holding copies of Cargo.toml and
    /// the packaging dirs, with `gh` and `curl` stand-ins on PATH. The crates.io
    /// download fails when `crate_missing`. Returns (dir, stdout, success).
    fn run_update(name: &str, crate_missing: bool) -> (PathBuf, String, bool) {
        let dir = std::env::temp_dir().join(format!("yonk-dkrh-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let work = dir.join("repo");
        let bin = dir.join("bin");
        let tmp = dir.join("tmp");
        for d in [&work, &bin, &tmp] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::copy(repo_root().join("Cargo.toml"), work.join("Cargo.toml")).unwrap();
        for p in ["packaging/aur", "packaging/homebrew-core"] {
            copy_dir(&repo_root().join(p), &work.join(p));
        }
        let sums = format!(
            "{SHA_X86}  yonk-x86_64-unknown-linux-gnu.tar.gz\n{SHA_ARM}  yonk-aarch64-unknown-linux-gnu.tar.gz\n"
        );
        std::fs::write(dir.join("SHA256SUMS"), sums).unwrap();
        // gh release download TAG --pattern SHA256SUMS --output FILE --clobber
        exe(
            &bin.join("gh"),
            &format!(
                "#!/bin/sh\nwhile [ $# -gt 0 ]; do [ \"$1\" = --output ] && cp '{}' \"$2\"; shift; done\n",
                dir.join("SHA256SUMS").display()
            ),
        );
        // curl ... -o FILE URL: writes the URL as the file's bytes.
        exe(
            &bin.join("curl"),
            &format!(
                "#!/bin/sh\nout=; url=\nwhile [ $# -gt 0 ]; do case \"$1\" in -o) out=$2; shift ;; -*) ;; *) url=$1 ;; esac; shift; done\n\
                 echo \"$url\" >> '{log}'\n\
                 case \"$url\" in *static.crates.io*) [ '{missing}' = 1 ] && exit 22 ;; esac\n\
                 printf '%s' \"$url\" > \"$out\"\n",
                log = dir.join("curl.log").display(),
                missing = u8::from(crate_missing),
            ),
        );
        let release = read(".github/workflows/release.yml");
        let script = step_script(workflow_job(&release, JOB), UPDATE_STEP);
        // A repository with main's files committed, for the patch step's diff.
        let git = |args: &[&str]| {
            Command::new("git")
                .args(args)
                .current_dir(&work)
                .output()
                .expect("run git")
        };
        for args in [
            &["init", "-q"][..],
            &["add", "-A"],
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "base",
            ],
        ] {
            let out = git(args);
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let out = Command::new("bash")
            .args(["-c", &script])
            .current_dir(&work)
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    bin.display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .env("RUNNER_TEMP", &tmp)
            .env("TAG", "v9.8.7")
            .env("VERSION", "9.8.7")
            .output()
            .expect("run the update step");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (dir, text, out.status.success())
    }

    #[test]
    fn update_step_bumps_aur_and_homebrew_core() {
        let (dir, out, ok) = run_update("ok", false);
        assert!(ok, "update step failed:\n{out}");
        let work = dir.join("repo");
        let bin = std::fs::read_to_string(work.join("packaging/aur/yonk-bin/PKGBUILD")).unwrap();
        assert!(bin.contains("pkgver=9.8.7\n"), "{bin}");
        assert!(
            bin.contains(&format!("sha256sums_x86_64=('{SHA_X86}')")),
            "{bin}"
        );
        assert!(
            bin.contains(&format!("sha256sums_aarch64=('{SHA_ARM}')")),
            "{bin}"
        );
        let src = std::fs::read_to_string(work.join("packaging/aur/yonk/PKGBUILD")).unwrap();
        assert!(src.contains("pkgver=9.8.7\n"), "{src}");
        assert!(!src.contains("FILLED_BY_UPDATE_SH"), "{src}");
        let formula =
            std::fs::read_to_string(work.join("packaging/homebrew-core/yonk.rb")).unwrap();
        assert!(
            formula.contains(
                "  url \"https://github.com/kaiserarg/yonk/archive/refs/tags/v9.8.7.tar.gz\"\n"
            ),
            "{formula}"
        );
        assert!(
            !formula.contains(&"0".repeat(64)),
            "sha256 still the placeholder"
        );
        // The summary step writes a patch that brings main's files to the
        // updated ones.
        let release = read(".github/workflows/release.yml");
        let script = step_script(
            workflow_job(&release, JOB),
            "Write the patch and the job summary",
        );
        let summary_file = dir.join("summary.md");
        let out = Command::new("bash")
            .args(["-c", &script])
            .current_dir(&work)
            .env("TAG", "v9.8.7")
            .env("VERSION", "9.8.7")
            .env("GITHUB_STEP_SUMMARY", &summary_file)
            .output()
            .expect("run the summary step");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let patch = std::fs::read_to_string(work.join("packaging-v9.8.7.patch")).unwrap();
        for file in [
            "packaging/aur/yonk/PKGBUILD",
            "packaging/aur/yonk-bin/.SRCINFO",
            "packaging/homebrew-core/yonk.rb",
        ] {
            assert!(
                patch.contains(&format!("+++ b/{file}\n")),
                "patch lacks {file}:\n{patch}"
            );
        }
        let summary = std::fs::read_to_string(&summary_file).unwrap();
        assert!(
            summary.contains("git apply packaging-v9.8.7.patch"),
            "{summary}"
        );
        assert!(summary.contains("+pkgver=9.8.7"), "{summary}");
        let log = std::fs::read_to_string(dir.join("curl.log")).unwrap();
        assert!(log.contains("https://static.crates.io/crates/yonk/yonk-9.8.7.crate"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_step_skips_aur_without_the_crate() {
        let (dir, out, ok) = run_update("nocrate", true);
        assert!(ok, "a missing crate must not fail the release:\n{out}");
        assert!(
            out.contains("::warning::yonk 9.8.7 is not on crates.io"),
            "{out}"
        );
        let work = dir.join("repo");
        for pkg in ["yonk", "yonk-bin"] {
            let rel = format!("packaging/aur/{pkg}/PKGBUILD");
            assert_eq!(
                std::fs::read_to_string(work.join(&rel)).unwrap(),
                read(&rel),
                "{rel} changed without the crate"
            );
        }
        let formula =
            std::fs::read_to_string(work.join("packaging/homebrew-core/yonk.rb")).unwrap();
        assert!(
            formula.contains("/v9.8.7.tar.gz\""),
            "homebrew-core not updated:\n{formula}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
