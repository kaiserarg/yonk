//! Install channels: the PyPI package (packaging/pypi), the cargo-binstall
//! metadata (crates/yonk/Cargo.toml), the README install table, and the
//! install smoke test (packaging/tests/smoke-install.sh), which installs from
//! local artifacts and runs `yonk --version`. .github/workflows/install-smoke.yml
//! runs it for every channel; here (and so in every CI run) it runs the channels that need no extra tools (curl
//! script, npm when node is present).
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

fn workspace_version() -> String {
    let cargo = read("Cargo.toml");
    let section = cargo
        .split("[workspace.package]")
        .nth(1)
        .expect("[workspace.package] in Cargo.toml");
    section
        .lines()
        .take_while(|l| !l.starts_with('['))
        .find_map(|l| {
            l.trim()
                .strip_prefix("version")
                .map(|r| r.trim_start())
                .and_then(|r| r.strip_prefix('='))
                .map(|v| v.trim().trim_matches('"').to_string())
        })
        .expect("version in [workspace.package]")
}

/// The body of `[name]` in a TOML file (up to the next table header).
fn toml_table<'a>(text: &'a str, name: &str) -> &'a str {
    let header = format!("[{name}]");
    let start = text
        .lines()
        .position(|l| l.trim() == header)
        .unwrap_or_else(|| panic!("no {header}"));
    let offset: usize = text.lines().take(start + 1).map(|l| l.len() + 1).sum();
    let body = &text[offset.min(text.len())..];
    let end = body
        .lines()
        .position(|l| l.trim_start().starts_with('['))
        .map(|n| body.lines().take(n).map(|l| l.len() + 1).sum())
        .unwrap_or(body.len());
    &body[..end]
}

/// The string value of `key = "..."` in a TOML table body.
fn toml_str(table: &str, key: &str) -> Option<String> {
    table.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"').to_string())
    })
}

// ---------------------------------------------------------------------------
// PyPI: packaging/pypi/pyproject.toml
// ---------------------------------------------------------------------------

#[test]
fn pypi_package_ships_the_binary_with_the_workspace_version() {
    let py = read("packaging/pypi/pyproject.toml");

    let build = toml_table(&py, "build-system");
    assert_eq!(toml_str(build, "build-backend").as_deref(), Some("maturin"));

    let project = toml_table(&py, "project");
    // `yonk` on PyPI is an unrelated project; `yonk-cli` matches npm.
    assert_eq!(toml_str(project, "name").as_deref(), Some("yonk-cli"));
    // The upload step refuses files that don't carry this name and version.
    let release = read(".github/workflows/release.yml");
    assert!(release.contains(r#""yonk_cli-${VERSION}-"*.whl | "yonk_cli-${VERSION}.tar.gz") ;;"#));
    // The version comes from Cargo.toml (maturin), never a second copy here.
    assert!(
        project.contains(r#"dynamic = ["version"]"#),
        "[project] must declare dynamic = [\"version\"]"
    );
    assert_eq!(
        toml_str(project, "version"),
        None,
        "pyproject.toml must not pin a version; maturin reads Cargo.toml"
    );
    let readme = toml_str(project, "readme").expect("[project] readme");
    assert!(repo_root().join("packaging/pypi").join(readme).is_file());

    let maturin = toml_table(&py, "tool.maturin");
    assert_eq!(toml_str(maturin, "bindings").as_deref(), Some("bin"));
    // Ships the `yonk-cli` launcher too, which is what `uvx yonk-cli` runs.
    assert!(maturin.contains(r#"features = ["pypi-alias"]"#));
    let manifest = toml_str(maturin, "manifest-path").expect("tool.maturin manifest-path");
    let manifest = repo_root().join("packaging/pypi").join(manifest);
    let crate_toml = std::fs::read_to_string(&manifest)
        .unwrap_or_else(|e| panic!("manifest-path {}: {e}", manifest.display()));
    assert_eq!(
        toml_str(toml_table(&crate_toml, "package"), "name").as_deref(),
        Some("yonk"),
        "manifest-path must point at the yonk CLI crate"
    );
    assert!(
        crate_toml.contains("version.workspace = true"),
        "the yonk crate must inherit the workspace version, so the wheel matches it"
    );
}

// ---------------------------------------------------------------------------
// cargo-binstall: [package.metadata.binstall] must resolve to the assets that
// release.yml uploads, under the tag install.sh and the formula use.
// ---------------------------------------------------------------------------

/// The `- target: <triple>` entries of the release.yml matrices.
fn release_targets(release: &str) -> Vec<String> {
    release
        .lines()
        .filter_map(|l| l.trim().strip_prefix("- target:"))
        .map(|t| t.trim().to_string())
        .collect()
}

/// The text of one job (`  <name>:` up to the next top-level job) in a workflow.
fn job(workflow: &str, name: &str) -> String {
    let head = format!("  {name}:");
    let mut lines = workflow.lines().skip_while(|l| *l != head);
    let first = lines
        .next()
        .unwrap_or_else(|| panic!("job `{name}` not found"));
    let is_job_key =
        |l: &str| l.starts_with("  ") && !l.starts_with("   ") && !l.trim_start().starts_with('#');
    std::iter::once(first)
        .chain(lines.take_while(|l| !is_job_key(l)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Renders a binstall template the way cargo-binstall does for these keys.
fn render(template: &str, target: &str, version: &str) -> String {
    let ext = if target.contains("windows") {
        ".exe"
    } else {
        ""
    };
    template
        .replace("{ repo }", "https://github.com/kaiserarg/yonk")
        .replace("{ version }", version)
        .replace("{ target }", target)
        .replace("{ binary-ext }", ext)
}

#[test]
fn binstall_metadata_resolves_to_release_assets() {
    let cargo = read("crates/yonk/Cargo.toml");
    let release = read(".github/workflows/release.yml");
    let version = "1.2.3";

    let meta = toml_table(&cargo, "package.metadata.binstall");
    let pkg_url = toml_str(meta, "pkg-url").expect("binstall pkg-url");
    assert_eq!(toml_str(meta, "pkg-fmt").as_deref(), Some("tgz"));
    // release.yml puts the binary at the archive root.
    assert_eq!(
        toml_str(meta, "bin-dir").as_deref(),
        Some("{ bin }{ binary-ext }")
    );
    assert!(
        release.contains(r#"tar -C stage -czf "dist/${asset}" yonk"#)
            && release.contains(r#"7z a -tzip "../dist/${asset}" yonk.exe"#),
        "release.yml archive layout changed; update bin-dir in crates/yonk/Cargo.toml"
    );

    // Same tag scheme as install.sh (releases/download/v<version>).
    assert!(read("install.sh").contains(r#"releases/download/v$version""#));

    // The release.yml build and pypi-wheels matrices list the same six
    // targets (Windows x64 and ARM64 included), so every channel covers the
    // same platforms.
    let build = release_targets(&job(&release, "build"));
    let targets: BTreeSet<String> = build.iter().cloned().collect();
    assert_eq!(targets.len(), 6, "release targets: {targets:?}");
    assert_eq!(build.len(), 6, "duplicate release targets: {build:?}");
    let wheels: BTreeSet<String> = release_targets(&job(&release, "pypi-wheels"))
        .into_iter()
        .collect();
    assert_eq!(
        wheels, targets,
        "the pypi-wheels matrix must list exactly the release.yml build targets"
    );
    let mut urls = BTreeSet::new();
    for t in &targets {
        let (tpl, fmt) = if t.contains("windows") {
            let o = toml_table(&cargo, &format!("package.metadata.binstall.overrides.{t}"));
            (
                toml_str(o, "pkg-url").unwrap_or_else(|| pkg_url.clone()),
                toml_str(o, "pkg-fmt").expect("windows pkg-fmt override"),
            )
        } else {
            (pkg_url.clone(), "tgz".to_string())
        };
        let url = render(&tpl, t, version);
        let asset = if t.contains("windows") {
            assert_eq!(fmt, "zip");
            format!("yonk-{t}.zip")
        } else {
            format!("yonk-{t}.tar.gz")
        };
        assert_eq!(
            url,
            format!("https://github.com/kaiserarg/yonk/releases/download/v{version}/{asset}"),
            "binstall URL for {t}"
        );
        assert!(!url.contains('{'), "unrendered placeholder in {url}");
        urls.insert(url);
    }
    assert_eq!(urls.len(), targets.len());

    // Those are exactly the names release.yml builds.
    assert!(release.contains(r#"asset="yonk-${TARGET}.tar.gz""#));
    assert!(release.contains(r#"asset="yonk-${TARGET}.zip""#));
}

// ---------------------------------------------------------------------------
// README: one install table with every channel users can install from.
// ---------------------------------------------------------------------------

#[test]
fn readme_install_table_lists_every_channel() {
    let readme = read("README.md");
    let table: Vec<&str> = readme
        .split("## Install")
        .nth(1)
        .expect("README.md has an `## Install` section")
        .lines()
        .skip_while(|l| !l.starts_with('|'))
        .take_while(|l| l.starts_with('|'))
        .collect();
    // `\|` is a literal pipe inside a Markdown table cell.
    let table = table.join("\n").replace("\\|", "|");
    for cmd in [
        "npm install -g yonk-cli",
        "npx yonk-cli",
        "curl -fsSL https://raw.githubusercontent.com/kaiserarg/yonk/main/install.sh | ",
        "cargo install yonk",
        "cargo binstall yonk",
        "irm https://raw.githubusercontent.com/kaiserarg/yonk/main/install.ps1 | iex",
    ] {
        assert!(
            table.contains(cmd),
            "README install table lacks `{cmd}`:\n{table}"
        );
    }
    // No tap yet.
    assert!(!readme.contains("brew install"));
    // The PyPI name `yonk` belongs to an unrelated project, so these commands
    // would install someone else's package.
    for cmd in ["uvx yonk", "pipx install yonk", "uv tool install yonk"] {
        assert!(
            !readme.contains(cmd),
            "README must not suggest `{cmd}`: that PyPI package is not ours"
        );
    }
}

// ---------------------------------------------------------------------------
// The smoke test itself.
// ---------------------------------------------------------------------------

fn smoke(bin: &Path, channels: &str) -> std::process::Output {
    Command::new("bash")
        .arg(repo_root().join("packaging/tests/smoke-install.sh"))
        .env("YONK_BIN", bin)
        .env("YONK_SMOKE_CHANNELS", channels)
        .env_remove("YONK_SMOKE_REQUIRE")
        .env_remove("YONK_WHEEL_DIR")
        .output()
        .expect("run bash")
}

#[test]
fn smoke_installs_from_local_artifacts() {
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_yonk"));
    let out = smoke(&bin, "curl npm");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "smoke-install.sh failed\nstdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let want = format!("ok - curl installs yonk {} ", workspace_version());
    assert!(stdout.contains(&want), "no `{want}` in:\n{stdout}");
}

#[test]
fn smoke_fails_when_a_channel_reports_another_version() {
    let dir = std::env::temp_dir().join(format!("yonk-smoke-wrong-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let bin = dir.join("yonk");
    std::fs::write(&bin, "#!/bin/sh\necho 'yonk 999.0.0'\n").expect("write fake yonk");
    let status = Command::new("chmod")
        .arg("755")
        .arg(&bin)
        .status()
        .expect("chmod");
    assert!(status.success());
    let out = smoke(&bin, "curl");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        !out.status.success(),
        "a wrong version passed the smoke test"
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("want 'yonk "),
        "no version mismatch message: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn smoke_require_fails_on_a_missing_tool() {
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_yonk"));
    let out = Command::new("bash")
        .arg(repo_root().join("packaging/tests/smoke-install.sh"))
        .env("YONK_BIN", &bin)
        .env("YONK_SMOKE_CHANNELS", "binstall")
        .env("YONK_SMOKE_REQUIRE", "1")
        .env("CARGO_BINSTALL", "/nonexistent/cargo-binstall")
        .output()
        .expect("run bash");
    assert!(
        !out.status.success(),
        "YONK_SMOKE_REQUIRE=1 must fail when a channel's tool is missing"
    );
}

#[test]
fn shellcheck_smoke_script() {
    let Ok(out) = Command::new("shellcheck")
        .arg(repo_root().join("packaging/tests/smoke-install.sh"))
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
