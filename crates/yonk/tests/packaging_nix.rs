//! Static checks on the Nix flake (flake.nix, flake.lock) and its CI job
//! (.github/workflows/nix.yml). The flake itself is built and run by that
//! job; these tests keep it honest without needing Nix or the network.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    let path = repo_root().join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// Nix source with `#` line comments removed, so comments can't satisfy or
/// trip the checks below.
fn nix_code(src: &str) -> String {
    src.lines()
        .map(|l| match l.find('#') {
            Some(i) if !l[..i].contains('"') => &l[..i],
            _ => l,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn workspace_version() -> String {
    let cargo = read("Cargo.toml");
    let mut in_pkg = false;
    for line in cargo.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_pkg = t == "[workspace.package]";
            continue;
        }
        if in_pkg {
            if let Some(rest) = t.strip_prefix("version") {
                let v = rest.trim_start().trim_start_matches('=').trim();
                return v.trim_matches('"').to_string();
            }
        }
    }
    panic!("no version in [workspace.package] of Cargo.toml");
}

#[test]
fn flake_version_matches_cargo() {
    let flake = nix_code(&read("flake.nix"));
    let version = workspace_version();

    // The version is read from Cargo.toml ...
    assert!(
        flake.contains("builtins.fromTOML (builtins.readFile ./Cargo.toml)"),
        "flake.nix must parse Cargo.toml with builtins.fromTOML"
    );
    assert!(
        flake.contains("version = cargoToml.workspace.package.version;"),
        "flake.nix must take its version from [workspace.package] in Cargo.toml"
    );
    assert!(
        flake.contains("inherit version src;"),
        "the yonk package must use the version read from Cargo.toml"
    );

    // ... and never hard-coded, neither the current version nor any other.
    assert!(
        !flake.contains(&format!("\"{version}\"")),
        "flake.nix hard-codes the crate version {version}"
    );
    for line in flake.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("version =") {
            assert!(
                !rest.trim_start().starts_with('"'),
                "flake.nix hard-codes a version: {t}"
            );
        }
    }
}

#[test]
fn flake_has_package_app_and_dev_shell() {
    let flake = nix_code(&read("flake.nix"));
    for needle in [
        "packages = forAllSystems",
        "default = yonk;",
        "apps = forAllSystems",
        "type = \"app\";",
        "/bin/yonk",
        "devShells = forAllSystems",
        "cargoLock.lockFile = ./Cargo.lock;",
        "\"x86_64-linux\"",
    ] {
        assert!(flake.contains(needle), "flake.nix is missing `{needle}`");
    }
}

#[test]
fn flake_lock_pins_nixpkgs() {
    let lock = read("flake.lock");
    let v: serde_json::Value = serde_json::from_str(&lock).expect("flake.lock is JSON");
    let locked = &v["nodes"]["nixpkgs"]["locked"];
    let nar = locked["narHash"].as_str().unwrap_or_default();
    assert!(
        nar.starts_with("sha256-"),
        "nixpkgs must be locked with a narHash, got {locked}"
    );
    assert_eq!(v["nodes"]["root"]["inputs"]["nixpkgs"], "nixpkgs");
}

#[test]
fn nix_workflow_builds_and_runs_version() {
    let wf = read(".github/workflows/nix.yml");
    for needle in [
        "nix-flake:",
        "runs-on: ubuntu-latest",
        "nix build",
        "nix run . -- --version",
        "flake.nix",
        "flake.lock",
    ] {
        assert!(wf.contains(needle), "nix.yml is missing `{needle}`");
    }
}

/// Third-party actions run with the workflow's token, so every `uses:` in the
/// Nix job is pinned to a full commit SHA, with the tag kept as a comment.
#[test]
fn nix_workflow_pins_actions_by_commit() {
    let wf = read(".github/workflows/nix.yml");
    let uses: Vec<&str> = wf
        .lines()
        .filter_map(|l| l.trim().trim_start_matches("- ").strip_prefix("uses:"))
        .map(str::trim)
        .collect();
    assert!(
        uses.iter()
            .any(|u| u.starts_with("cachix/install-nix-action@")),
        "nix.yml no longer uses cachix/install-nix-action"
    );
    for u in uses {
        let (action, rest) = u.split_once('@').unwrap_or_else(|| panic!("unpinned: {u}"));
        let (sha, comment) = rest.split_once(" # ").unwrap_or((rest, ""));
        assert!(
            sha.len() == 40
                && sha
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "{action} must be pinned by a 40-char commit SHA, got `{sha}`"
        );
        assert!(
            comment.trim().starts_with('v'),
            "{action}@{sha} needs a trailing `# vX.Y.Z` tag comment"
        );
    }
}
