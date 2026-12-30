//! Contract checks for the container image `ghcr.io/kaiserarg/yonk`
//! (packaging/docker/Dockerfile and .github/workflows/docker.yml).
//!
//! The image is built from release assets, so the Dockerfile must only ask
//! for asset names that packaging/README.md lists (and release.yml builds),
//! and the workflow's PR job must build the image and run `yonk --version`.
//!
//! `docker_image_builds_from_local_asset` really builds the image when
//! `YONK_DOCKER_TEST=1` and a Docker daemon is reachable; it needs the base
//! image and Debian mirrors, so it is opt-in (CI covers it in docker.yml).
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Copies the yonk binary that cargo built to `to`, to run it from there.
///
/// Not `std::fs::copy`: that holds a writable fd on `to` in this
/// multi-threaded test process, and a child that another test forks
/// meanwhile inherits it until its own exec, so running `to` can fail with
/// ETXTBSY ("Text file busy"). `cp` writes from its own short-lived process.
/// Same fix as `copy_exe` in packaging_aur.rs.
fn copy_exe(to: &Path) {
    let out = Command::new("cp")
        .arg(env!("CARGO_BIN_EXE_yonk"))
        .arg(to)
        .output()
        .expect("run cp");
    assert!(
        out.status.success(),
        "cp yonk {}: {}",
        to.display(),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

/// Every `yonk-<target>.tar.gz` literal (with a concrete target) in `text`.
fn tarball_names(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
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

/// The `<arch>) target=<triple> ;;` arms of the Dockerfile's TARGETARCH case.
fn dockerfile_targets(dockerfile: &str) -> Vec<(String, String)> {
    dockerfile
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            let (arch, rest) = l.split_once(") target=")?;
            let triple = rest.split_whitespace().next()?.trim_end_matches(";;");
            Some((arch.to_string(), triple.to_string()))
        })
        .collect()
}

/// The text of one job of a workflow: from `  <name>:` up to the next line
/// indented by exactly two spaces (the next job), or the end.
fn job<'a>(workflow: &'a str, name: &str) -> &'a str {
    let header = format!("\n  {name}:\n");
    let start = workflow
        .find(&header)
        .unwrap_or_else(|| panic!("workflow lacks job `{name}`"))
        + header.len();
    let body = &workflow[start..];
    let mut end = body.len();
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        let is_key =
            line.starts_with("  ") && !line.starts_with("   ") && line.trim().ends_with(':');
        if is_key {
            end = offset;
            break;
        }
        offset += line.len();
    }
    &body[..end]
}

#[test]
fn dockerfile_matches_release_assets() {
    let dockerfile = read("packaging/docker/Dockerfile");
    let readme = read("packaging/README.md");

    // The asset table of the README (the release asset contract).
    let table: BTreeSet<String> = readme
        .lines()
        .filter(|l| l.starts_with("| `yonk-"))
        .flat_map(tarball_names)
        .collect();
    assert!(
        !table.is_empty(),
        "packaging/README.md lost its asset table"
    );

    // The Dockerfile builds the name from the target, like release.yml.
    assert!(
        dockerfile.contains(r#"asset="yonk-${target}.tar.gz""#),
        "Dockerfile no longer names the asset yonk-<target>.tar.gz"
    );
    let targets = dockerfile_targets(&dockerfile);
    let arches: BTreeSet<&str> = targets.iter().map(|(a, _)| a.as_str()).collect();
    assert_eq!(
        arches,
        BTreeSet::from(["amd64", "arm64"]),
        "the image must map exactly the two published platforms"
    );
    for (arch, triple) in &targets {
        let asset = format!("yonk-{triple}.tar.gz");
        assert!(
            triple.contains("linux"),
            "{arch} maps to a non-Linux target {triple}"
        );
        assert!(
            table.contains(&asset),
            "Dockerfile downloads {asset} for {arch}, which packaging/README.md does not list ({table:?})"
        );
    }
    // Any literal asset name in the Dockerfile must be listed too.
    for asset in tarball_names(&dockerfile) {
        assert!(table.contains(&asset), "Dockerfile names unlisted {asset}");
    }

    // Downloads from the releases, verified against SHA256SUMS, plus git.
    for needle in [
        "https://github.com/kaiserarg/yonk/releases/latest/download",
        "https://github.com/kaiserarg/yonk/releases/download/v${YONK_VERSION#v}",
        r#""$base/$asset""#,
        r#""$base/SHA256SUMS""#,
        "sha256sum -c",
        "git",
        r#"ENTRYPOINT ["yonk"]"#,
        "WORKDIR /repo",
    ] {
        assert!(dockerfile.contains(needle), "Dockerfile lacks `{needle}`");
    }
    assert!(readme.contains("docker run --rm -v \"$PWD:/repo\" ghcr.io/kaiserarg/yonk"));
}

#[test]
fn docker_image_runs_version() {
    let wf = read(".github/workflows/docker.yml");
    for trigger in [
        "pull_request:",
        "workflow_run:",
        "release:",
        "workflow_dispatch:",
    ] {
        assert!(
            wf.contains(&format!("\n  {trigger}")),
            "docker.yml lacks trigger {trigger}"
        );
    }
    assert!(wf.contains("workflows: [Release]"));

    // PR job: builds the image from the Dockerfile and runs yonk --version,
    // pushing nothing.
    let pr = job(&wf, "pr-build");
    assert!(pr.contains("if: github.event_name == 'pull_request'"));
    assert!(pr.contains("docker build"));
    assert!(pr.contains("-f packaging/docker/Dockerfile"));
    assert!(pr.contains("YONK_DOWNLOAD_URL=file:///ctx"));
    // Staged under the release asset name, so the Dockerfile's real code path runs.
    assert!(pr.contains("dist/yonk-x86_64-unknown-linux-gnu.tar.gz"));
    assert!(pr.contains("sha256sum yonk-*.tar.gz > SHA256SUMS"));
    assert!(pr.contains("docker run --rm yonk:pr --version"));
    assert!(
        pr.contains(r#""yonk $want""#),
        "PR job must compare the version"
    );
    assert!(!pr.contains("push"), "PR job must not push");
    // Same glibc as the release's linux build.
    assert!(pr.contains("runs-on: ubuntu-22.04"));

    // Release job: both platforms, version and latest tags, GHCR.
    let publish = job(&wf, "publish");
    assert!(!publish.contains("'pull_request'"));
    assert!(publish.contains("github.event.workflow_run.conclusion == 'success'"));
    assert!(publish.contains("packages: write"));
    assert!(publish.contains("platforms: linux/amd64,linux/arm64"));
    assert!(publish.contains("push: ${{ steps.version.outputs.push == 'true' }}"));
    assert!(publish.contains("registry: ghcr.io"));
    assert!(wf.contains("IMAGE: ghcr.io/kaiserarg/yonk"));
    assert!(publish.contains(r#"tags="${IMAGE}:${version}""#));
    assert!(publish.contains(r#"tags="${tags},${IMAGE}:latest""#));
    assert!(publish.contains("YONK_VERSION=${{ steps.version.outputs.version }}"));
    assert!(publish.contains("--version"));

    // Third-party actions are pinned by commit, as in the other workflows.
    for line in wf.lines().filter(|l| l.contains("uses: ")) {
        let r = line.split("uses: ").nth(1).unwrap_or_default().trim();
        let sha = r.split('@').nth(1).unwrap_or_default();
        assert!(
            sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit()),
            "action not pinned by commit: {r}"
        );
    }
}

#[test]
fn docker_image_builds_from_local_asset() {
    if std::env::var("YONK_DOCKER_TEST").as_deref() != Ok("1") {
        eprintln!("YONK_DOCKER_TEST!=1; skipping the real image build (docker.yml runs it)");
        return;
    }
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        other => {
            eprintln!("no image for {other}; skipping");
            return;
        }
    };
    let dir = std::env::temp_dir().join(format!("yonk-docker-test-{}", std::process::id()));
    let stage = dir.join("stage");
    std::fs::create_dir_all(&stage).expect("mkdir");
    copy_exe(&stage.join("yonk"));
    let asset = format!("yonk-{arch}-unknown-linux-gnu.tar.gz");
    for file in ["LICENSE", "THIRD_PARTY_LICENSES.txt"] {
        std::fs::write(stage.join(file), "licences\n").expect("write a licence");
    }
    let sh = |script: &str| {
        let out = Command::new("sh")
            .args(["-c", script])
            .current_dir(&dir)
            .output()
            .expect("run sh");
        assert!(
            out.status.success(),
            "`{script}` failed:\n{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    sh(&format!(
        "tar -C stage -czf {asset} yonk LICENSE THIRD_PARTY_LICENSES.txt && sha256sum {asset} > SHA256SUMS && rm -r stage"
    ));
    let tag = format!("yonk-test:{}", std::process::id());
    let base = std::env::var("YONK_DOCKER_BASE").unwrap_or_else(|_| "debian:bookworm-slim".into());
    let dockerfile = repo_root().join("packaging/docker/Dockerfile");
    sh(&format!(
        "docker build -q --build-arg BASE_IMAGE={base} --build-arg YONK_DOWNLOAD_URL=file:///ctx -f {} -t {tag} .",
        dockerfile.display()
    ));
    let version = sh(&format!("docker run --rm {tag} --version"));
    let git = sh(&format!("docker run --rm --entrypoint git {tag} --version"));
    sh(&format!(
        "docker run --rm --entrypoint sh {tag} -c 'test -s /usr/share/doc/yonk/LICENSE && test -s /usr/share/doc/yonk/THIRD_PARTY_LICENSES.txt'"
    ));
    let _ = Command::new("docker").args(["rmi", "-f", &tag]).output();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        version.trim(),
        format!("yonk {}", env!("CARGO_PKG_VERSION"))
    );
    assert!(git.starts_with("git version"), "{git}");
}
