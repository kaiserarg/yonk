//! Checks the `setup-yonk` GitHub Action (setup-action/): every input in
//! action.yml is documented in its README, the CI workflow covers the three
//! runner OSes, and setup-yonk.sh installs from a fake release, refusing a
//! bad checksum. The real runs on Ubuntu, macOS and Windows happen in
//! .github/workflows/setup-action-test.yml. It also checks the release
//! workflow's `setup-action-tag` job and setup-action/move-major-tag.sh, which
//! keep the moving `v0` tag on the newest stable release (yonk-1fkt).

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

/// Names of the keys directly under the top-level `inputs:` map of action.yml
/// (two-space indented), without a YAML dependency.
fn action_inputs(yml: &str) -> Vec<String> {
    let mut inputs = Vec::new();
    let mut in_inputs = false;
    for line in yml.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if !line.starts_with(' ') {
            in_inputs = line.trim_end() == "inputs:";
            continue;
        }
        if in_inputs && line.starts_with("  ") && !line.starts_with("   ") {
            if let Some(key) = line.trim().strip_suffix(':') {
                inputs.push(key.to_string());
            }
        }
    }
    inputs
}

#[test]
fn action_inputs_parser_reads_top_level_keys_only() {
    let yml = "name: x\ninputs:\n  version:\n    description: v\n    default: latest\n\n  # note\n  setup-driver:\n    default: \"false\"\noutputs:\n  path:\n    value: p\n";
    assert_eq!(action_inputs(yml), ["version", "setup-driver"]);
}

#[test]
fn setup_action_inputs_documented() {
    let yml = read("setup-action/action.yml");
    let readme = read("setup-action/README.md");
    let inputs = action_inputs(&yml);
    for required in ["version", "setup-driver"] {
        assert!(
            inputs.iter().any(|i| i == required),
            "action.yml lacks input `{required}`: {inputs:?}"
        );
    }
    for input in &inputs {
        assert!(
            readme.contains(&format!("| `{input}` |")),
            "input `{input}` of setup-action/action.yml has no row in the README's Inputs table"
        );
    }
    assert!(
        yml.contains("default: latest"),
        "version must default to latest"
    );
}

#[test]
fn setup_action_test_workflow_covers_three_oses() {
    let wf = read(".github/workflows/setup-action-test.yml");
    for os in ["ubuntu-latest", "macos-latest", "windows-latest"] {
        assert!(
            wf.contains(os),
            "setup-action-test.yml does not run on {os}"
        );
    }
    assert!(wf.contains("uses: ./setup-action"));
    assert!(wf.contains("yonk --version"));
    // Asset names must match the release workflow's contract.
    let release = read(".github/workflows/release.yml");
    let script = read("setup-action/setup-yonk.sh");
    assert!(release.contains("asset=\"yonk-${TARGET}.zip\""));
    assert!(release.contains("asset=\"yonk-${TARGET}.tar.gz\""));
    assert!(script.contains("asset=\"yonk-${target}.${ext}\""));
    assert!(script.contains("x86_64-pc-windows-msvc"));
}

#[test]
fn release_workflow_builds_and_requires_the_windows_arm64_zip() {
    let release = read(".github/workflows/release.yml");
    let build = job_block(&release, "build");
    assert!(
        build.contains("- target: aarch64-pc-windows-msvc"),
        "the build matrix has no Windows ARM64 leg"
    );
    // The Windows legs are zipped (the Archive step keys on RUNNER_OS).
    let leg = build
        .split("- target: aarch64-pc-windows-msvc")
        .nth(1)
        .unwrap();
    assert!(
        leg.lines()
            .nth(1)
            .unwrap_or_default()
            .contains("os: windows-"),
        "the Windows ARM64 leg must run on a Windows runner: {leg}"
    );
    assert!(
        job_block(&release, "release")
            .contains("grep -q \"  yonk-aarch64-pc-windows-msvc.zip\\$\" SHA256SUMS"),
        "the release job must refuse a release without the Windows ARM64 zip"
    );
    // setup-yonk maps Windows ARM64 runners to that asset.
    let script = read("setup-action/setup-yonk.sh");
    assert!(script.contains("Windows) echo \"${arch}-pc-windows-msvc\""));
}

#[cfg(unix)]
mod script {
    use super::*;
    use std::process::{Command, Output};

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tmpdir(tag: &str) -> Tmp {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "yonk-setup-action-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }

    fn sh(cmd: &str, dir: &Path) {
        let ok = Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .current_dir(dir)
            .status()
            .unwrap()
            .success();
        assert!(ok, "failed: {cmd}");
    }

    /// A fake release dir with yonk-<target>.tar.gz and SHA256SUMS; `sums`
    /// overrides the SHA256SUMS content.
    fn fake_release(root: &Path, target: &str, sums: Option<&str>) -> PathBuf {
        let stage = root.join("stage");
        let rel = root.join("rel");
        std::fs::create_dir_all(&stage).unwrap();
        std::fs::create_dir_all(&rel).unwrap();
        std::fs::write(stage.join("yonk"), "#!/bin/sh\necho 'yonk 9.8.7'\n").unwrap();
        let asset = format!("yonk-{target}.tar.gz");
        sh(
            &format!("chmod +x stage/yonk && tar -C stage -czf rel/{asset} yonk"),
            root,
        );
        match sums {
            Some(s) => std::fs::write(rel.join("SHA256SUMS"), s).unwrap(),
            None => sh(
                &format!(
                    "cd rel && (sha256sum {asset} 2>/dev/null || shasum -a 256 {asset}) > SHA256SUMS"
                ),
                root,
            ),
        }
        rel
    }

    /// Runs `resolve` then `install` like the action does, returning the
    /// install output and the GITHUB_OUTPUT/GITHUB_PATH files' text.
    fn run_action(
        root: &Path,
        os: &str,
        arch: &str,
        url: &str,
        version: &str,
    ) -> (Output, String, String) {
        let script = repo_root().join("setup-action/setup-yonk.sh");
        let gh_out = root.join("gh_output");
        let gh_path = root.join("gh_path");
        let _ = std::fs::write(&gh_out, "");
        let _ = std::fs::write(&gh_path, "");
        let base_env = |c: &mut Command| {
            c.env("RUNNER_OS", os)
                .env("RUNNER_ARCH", arch)
                .env("RUNNER_TEMP", root.join("runner_temp"))
                .env("RUNNER_TOOL_CACHE", root.join("toolcache"))
                .env("GITHUB_OUTPUT", &gh_out)
                .env("GITHUB_PATH", &gh_path)
                .env("YONK_RELEASES_URL", "https://invalid.example/releases");
        };
        let mut resolve = Command::new("bash");
        resolve
            .arg(&script)
            .arg("resolve")
            .env("INPUT_VERSION", version)
            .env("INPUT_DOWNLOAD_URL", url)
            .env("INPUT_CACHE", "true");
        base_env(&mut resolve);
        let r = resolve.output().unwrap();
        if !r.status.success() {
            return (r, String::new(), String::new());
        }
        let outputs = std::fs::read_to_string(&gh_out).unwrap();
        let get = |k: &str| {
            outputs
                .lines()
                .find_map(|l| l.strip_prefix(&format!("{k}=")))
                .unwrap_or_default()
                .to_string()
        };
        let mut install = Command::new("bash");
        install
            .arg(&script)
            .arg("install")
            .env("YONK_ASSET", get("asset"))
            .env("YONK_BASE", get("base"))
            .env("YONK_DIR", get("dir"))
            .env("YONK_VERSION_RESOLVED", get("version"));
        base_env(&mut install);
        let i = install.output().unwrap();
        (
            i,
            std::fs::read_to_string(&gh_out).unwrap(),
            std::fs::read_to_string(&gh_path).unwrap(),
        )
    }

    fn text(o: &Output) -> String {
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    }

    #[test]
    fn installs_verified_binary_and_adds_it_to_path() {
        for (os, arch, target) in [
            ("Linux", "X64", "x86_64-unknown-linux-gnu"),
            ("Linux", "ARM64", "aarch64-unknown-linux-gnu"),
            ("macOS", "ARM64", "aarch64-apple-darwin"),
            ("macOS", "X64", "x86_64-apple-darwin"),
        ] {
            let t = tmpdir("ok");
            let rel = fake_release(&t.0, target, None);
            let (o, outputs, path) = run_action(&t.0, os, arch, rel.to_str().unwrap(), "latest");
            assert!(o.status.success(), "{os}/{arch}: {}", text(&o));
            assert!(text(&o).contains("checksum verified"), "{}", text(&o));
            assert!(outputs.contains(&format!("asset=yonk-{target}.tar.gz")));
            assert!(
                outputs.contains("cache=false"),
                "download-url disables cache"
            );
            assert!(outputs.contains("yonk-version=9.8.7"), "{outputs}");
            let dir = path.trim();
            assert!(Path::new(dir).join("yonk").is_file(), "PATH dir {dir}");
        }
    }

    /// A fake release dir with yonk-<target>.zip (yonk.exe at the root) for
    /// each target, plus SHA256SUMS. None when `zip` is not installed.
    fn fake_windows_release(root: &Path, targets: &[&str]) -> Option<PathBuf> {
        let have = |tool: &str| {
            Command::new("sh")
                .arg("-c")
                .arg(format!("command -v {tool}"))
                .status()
                .is_ok_and(|s| s.success())
        };
        if !have("zip") || !have("unzip") {
            eprintln!("skipping: zip/unzip not installed");
            return None;
        }
        let rel = root.join("rel");
        std::fs::create_dir_all(&rel).unwrap();
        let mut assets = Vec::new();
        for target in targets {
            let stage = root.join(format!("stage-{target}"));
            std::fs::create_dir_all(&stage).unwrap();
            std::fs::write(
                stage.join("yonk.exe"),
                format!("#!/bin/sh\necho 'yonk 9.8.7 {target}'\n"),
            )
            .unwrap();
            let asset = format!("yonk-{target}.zip");
            sh(
                &format!(
                    "chmod +x stage-{target}/yonk.exe && (cd stage-{target} && zip -q ../rel/{asset} yonk.exe)"
                ),
                root,
            );
            assets.push(asset);
        }
        let list = assets.join(" ");
        sh(
            &format!(
                "cd rel && (sha256sum {list} 2>/dev/null || shasum -a 256 {list}) > SHA256SUMS"
            ),
            root,
        );
        Some(rel)
    }

    #[test]
    fn windows_arm64_installs_the_arm64_zip() {
        let t = tmpdir("winarm");
        let Some(rel) =
            fake_windows_release(&t.0, &["x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc"])
        else {
            return;
        };
        let (o, outputs, path) =
            run_action(&t.0, "Windows", "ARM64", rel.to_str().unwrap(), "latest");
        assert!(o.status.success(), "{}", text(&o));
        assert!(
            outputs.contains("asset=yonk-aarch64-pc-windows-msvc.zip"),
            "{outputs}"
        );
        assert!(outputs.contains("target=aarch64-pc-windows-msvc"));
        assert!(
            text(&o).contains("yonk 9.8.7 aarch64-pc-windows-msvc"),
            "{}",
            text(&o)
        );
        assert!(!text(&o).contains("::warning"), "{}", text(&o));
        assert!(Path::new(path.trim()).join("yonk.exe").is_file());

        // Windows X64 still gets the x64 zip from the same release.
        let t = tmpdir("winx64");
        let rel =
            fake_windows_release(&t.0, &["x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc"])
                .unwrap();
        let (o, outputs, _) = run_action(&t.0, "Windows", "X64", rel.to_str().unwrap(), "latest");
        assert!(o.status.success(), "{}", text(&o));
        assert!(outputs.contains("asset=yonk-x86_64-pc-windows-msvc.zip"));
        assert!(text(&o).contains("yonk 9.8.7 x86_64-pc-windows-msvc"));
    }

    #[test]
    fn windows_arm64_falls_back_to_x64_on_an_older_release() {
        let t = tmpdir("winarm-old");
        let Some(rel) = fake_windows_release(&t.0, &["x86_64-pc-windows-msvc"]) else {
            return;
        };
        let (o, _, path) = run_action(&t.0, "Windows", "ARM64", rel.to_str().unwrap(), "latest");
        assert!(o.status.success(), "{}", text(&o));
        assert!(
            text(&o).contains("no Windows ARM64 build; installing the x64 one"),
            "{}",
            text(&o)
        );
        assert!(text(&o).contains("yonk 9.8.7 x86_64-pc-windows-msvc"));
        assert!(Path::new(path.trim()).join("yonk.exe").is_file());

        // A release with neither zip is still refused.
        let t = tmpdir("winarm-none");
        let rel = fake_release(&t.0, "x86_64-unknown-linux-gnu", None);
        let (o, _, path) = run_action(&t.0, "Windows", "ARM64", rel.to_str().unwrap(), "latest");
        assert!(!o.status.success(), "{}", text(&o));
        assert!(
            text(&o).contains("no checksum for yonk-x86_64-pc-windows-msvc.zip"),
            "{}",
            text(&o)
        );
        assert!(path.trim().is_empty());
    }

    #[test]
    fn refuses_checksum_mismatch_and_missing_entry() {
        let target = "x86_64-unknown-linux-gnu";
        let bad = format!("{}  yonk-{target}.tar.gz\n", "0".repeat(64));
        let other = format!("{}  yonk-other.tar.gz\n", "0".repeat(64));
        for (sums, want) in [
            (bad.as_str(), "checksum mismatch"),
            (other.as_str(), "no checksum for"),
        ] {
            let t = tmpdir("bad");
            let rel = fake_release(&t.0, target, Some(sums));
            let (o, _, path) = run_action(&t.0, "Linux", "X64", rel.to_str().unwrap(), "latest");
            assert!(!o.status.success(), "must refuse: {}", text(&o));
            assert!(text(&o).contains(want), "{}", text(&o));
            assert!(path.trim().is_empty(), "nothing added to PATH");
            let installed = std::fs::read_dir(t.0.join("runner_temp/setup-yonk"))
                .map(|d| d.flatten().any(|e| e.path().join("yonk").exists()))
                .unwrap_or(false);
            assert!(!installed, "no binary left installed");
        }
    }

    #[test]
    fn rejects_unsupported_runner_and_bad_version() {
        let t = tmpdir("reject");
        for (os, arch, version, want) in [
            ("Linux", "X86", "latest", "unsupported runner architecture"),
            ("FreeBSD", "X64", "latest", "unsupported runner OS"),
            ("Linux", "X64", "1.0; rm -rf /", "input 'version'"),
            ("Linux", "X64", "main", "input 'version'"),
        ] {
            let (o, _, _) = run_action(&t.0, os, arch, "", version);
            assert!(!o.status.success(), "{os}/{arch}/{version}");
            assert!(
                text(&o).contains(want),
                "{os}/{arch}/{version}: {}",
                text(&o)
            );
        }
    }

    #[test]
    fn pinned_version_resolves_to_release_url_and_tool_cache() {
        let t = tmpdir("pin");
        let script = repo_root().join("setup-action/setup-yonk.sh");
        for (version, tag) in [("0.1.0", "v0.1.0"), ("v0.2.0-rc.1", "v0.2.0-rc.1")] {
            let o = Command::new("bash")
                .arg(&script)
                .arg("resolve")
                .env("INPUT_VERSION", version)
                .env("INPUT_DOWNLOAD_URL", "")
                .env("INPUT_CACHE", "true")
                .env("RUNNER_OS", "Windows")
                .env("RUNNER_ARCH", "X64")
                .env("RUNNER_TOOL_CACHE", &t.0)
                .env_remove("GITHUB_OUTPUT")
                .output()
                .unwrap();
            let s = text(&o);
            assert!(o.status.success(), "{s}");
            assert!(s.contains(&format!(
                "base=https://github.com/kaiserarg/yonk/releases/download/{tag}"
            )));
            assert!(s.contains("asset=yonk-x86_64-pc-windows-msvc.zip"), "{s}");
            assert!(s.contains("cache=true"));
            assert!(s.contains(&format!(
                "cache-key=setup-yonk-{tag}-x86_64-pc-windows-msvc"
            )));
            let dir = format!(
                "dir={}/yonk/{}/",
                t.0.display(),
                tag.trim_start_matches('v')
            );
            assert!(s.contains(&dir), "{s}");
        }
    }

    #[test]
    fn shellcheck_setup_script() {
        let Ok(out) = Command::new("shellcheck")
            .arg(repo_root().join("setup-action/setup-yonk.sh"))
            .arg(repo_root().join("setup-action/move-major-tag.sh"))
            .output()
        else {
            eprintln!("shellcheck not found on PATH; skipping (CI runs it)");
            return;
        };
        assert!(
            out.status.success(),
            "shellcheck:\n{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
}

/// Whether `line` is at job-key depth (exactly two spaces of indent).
fn job_depth(line: &str) -> bool {
    line.starts_with("  ") && !line.starts_with("   ")
}

/// The block of job `name` in a workflow: its key line up to the next line
/// at job depth (the next job, or the comment banner before it).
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

/// The job ids under `jobs:`.
fn job_ids(wf: &str) -> Vec<&str> {
    let jobs = &wf[wf.find("\njobs:\n").expect("jobs:")..];
    jobs.lines()
        .filter(|l| job_depth(l) && !l.trim_start().starts_with('#'))
        .filter_map(|l| l.trim().strip_suffix(':'))
        .collect()
}

/// yonk-1fkt: release.yml moves `v0` only on stable tags, after the GitHub
/// Release, with write access in that job alone.
#[test]
fn release_workflow_moves_setup_action_major_tag() {
    let wf = read(".github/workflows/release.yml");
    let job = job_block(&wf, "setup-action-tag");
    for needle in [
        "needs: [check-version, release]",
        "if: ${{ !contains(github.ref_name, '-') }}",
        "permissions:\n      contents: write\n",
        "TAG: ${{ github.ref_name }}",
        "run: sh setup-action/move-major-tag.sh \"$TAG\" \"$GITHUB_SHA\" origin",
    ] {
        assert!(
            job.contains(needle),
            "setup-action-tag lacks `{needle}`:\n{job}"
        );
    }
    assert!(!job.contains("always()") && !job.contains("!failure()"));
    // Least privilege: the workflow default is read-only, and only the
    // release job and this one can write contents.
    assert!(wf.contains("\npermissions:\n  contents: read\n"));
    let ids = job_ids(&wf);
    assert!(ids.contains(&"npm") && ids.contains(&"setup-action-tag"));
    let writers: Vec<&str> = ids
        .into_iter()
        .filter(|j| job_block(&wf, j).contains("contents: write"))
        .collect();
    assert_eq!(writers, ["release", "setup-action-tag"]);
    // The README no longer tells users the tag does not exist yet.
    let readme = read("setup-action/README.md");
    assert!(readme.contains("move-major-tag.sh"));
    assert!(!readme.contains("Until that tag exists"));
}

#[cfg(unix)]
mod major_tag {
    use super::*;
    use std::process::{Command, Output};

    struct Repo {
        root: PathBuf,
    }
    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    impl Repo {
        /// A work clone (`w`) with an `origin` bare remote holding the tags.
        fn new(name: &str) -> Repo {
            let root =
                std::env::temp_dir().join(format!("yonk-major-tag-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("w")).unwrap();
            git(&root, &["init", "-q", "--bare", "remote.git"]);
            let w = root.join("w");
            git(&w, &["init", "-q"]);
            git(&w, &["remote", "add", "origin", "../remote.git"]);
            Repo { root }
        }
        fn w(&self) -> PathBuf {
            self.root.join("w")
        }
        /// Commits and pushes a release tag; returns its commit.
        fn release(&self, tag: &str) -> String {
            git(&self.w(), &["commit", "-q", "--allow-empty", "-m", tag]);
            git(&self.w(), &["tag", "-a", tag, "-m", tag]);
            git(&self.w(), &["push", "-q", "origin", tag]);
            git(&self.w(), &["rev-parse", "HEAD"])
        }
        fn run(&self, tag: &str, commit: &str) -> Output {
            Command::new("sh")
                .arg(repo_root().join("setup-action/move-major-tag.sh"))
                .args([tag, commit, "origin"])
                .current_dir(self.w())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .unwrap()
        }
        fn ok(&self, tag: &str, commit: &str) -> String {
            let out = self.run(tag, commit);
            assert!(
                out.status.success(),
                "{tag}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap()
        }
        /// What refs/tags/<name> points at on the remote, if anything.
        fn remote_tag(&self, name: &str) -> Option<String> {
            let refs = git(
                &self.root.join("remote.git"),
                &[
                    "for-each-ref",
                    "--format=%(objectname)",
                    &format!("refs/tags/{name}"),
                ],
            );
            (!refs.is_empty()).then_some(refs)
        }
    }

    #[test]
    fn stable_release_creates_then_moves_v0() {
        let r = Repo::new("stable");
        let a = r.release("v0.1.0");
        r.ok("v0.1.0", &a);
        assert_eq!(r.remote_tag("v0"), Some(a.clone()), "v0 created");

        let b = r.release("v0.2.0");
        r.ok("v0.2.0", &b);
        assert_eq!(r.remote_tag("v0"), Some(b.clone()), "v0 force-moved");

        // Numeric, not lexical: v0.10.0 is newer than v0.9.0.
        let c = r.release("v0.9.0");
        r.ok("v0.9.0", &c);
        let d = r.release("v0.10.0");
        r.ok("v0.10.0", &d);
        assert_eq!(r.remote_tag("v0"), Some(d));
    }

    #[test]
    fn rerun_is_idempotent_and_never_moves_backwards() {
        let r = Repo::new("rerun");
        let a = r.release("v0.1.0");
        let b = r.release("v0.2.0");
        let out = r.ok("v0.2.0", &b);
        assert!(out.contains("now points at"), "{out}");
        let out = r.ok("v0.2.0", &b);
        assert!(
            out.contains("already points at"),
            "re-run pushed again: {out}"
        );
        assert_eq!(r.remote_tag("v0"), Some(b.clone()));
        // A re-run of the older release leaves v0 on the newer one.
        let out = r.ok("v0.1.0", &a);
        assert!(out.contains("v0.2.0 is newer"), "{out}");
        assert_eq!(r.remote_tag("v0"), Some(b));
    }

    #[test]
    fn prereleases_never_move_the_tag() {
        let r = Repo::new("pre");
        let a = r.release("v0.1.0");
        r.ok("v0.1.0", &a);
        for tag in ["v0.2.0-rc.1", "v0.2.0-beta.2", "v0.2", "0.2.0", "v0.2.0.1"] {
            let c = r.release(tag);
            let out = r.ok(tag, &c);
            assert!(out.contains("not a stable release tag"), "{tag}: {out}");
            assert_eq!(r.remote_tag("v0"), Some(a.clone()), "{tag} moved v0");
        }
    }

    #[test]
    fn a_new_major_gets_its_own_tag() {
        let r = Repo::new("major");
        let a = r.release("v0.9.0");
        r.ok("v0.9.0", &a);
        let b = r.release("v1.0.0");
        r.ok("v1.0.0", &b);
        assert_eq!(r.remote_tag("v1"), Some(b));
        assert_eq!(r.remote_tag("v0"), Some(a), "v1.0.0 must not move v0");
    }

    #[test]
    fn bad_input_is_refused_without_pushing() {
        let r = Repo::new("bad");
        r.release("v0.1.0");
        let out = r.run("v0.1.0", "0123456789abcdef0123456789abcdef01234567");
        assert!(!out.status.success(), "accepted an unknown commit");
        let out = Command::new("sh")
            .arg(repo_root().join("setup-action/move-major-tag.sh"))
            .arg("v0.1.0")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "usage error");
        assert_eq!(r.remote_tag("v0"), None);
    }
}
