//! yonk-ccmsd.2: release assets carry signed build provenance and an SBOM.
//! Static checks on the `release` job of `.github/workflows/release.yml`, and
//! a run of `.github/scripts/sbom.py` on this repository's lockfile.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;

fn root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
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

#[test]
fn release_job_attests_every_asset_before_publishing_it() {
    let wf = read(".github/workflows/release.yml");
    let release = job(&wf, "release");
    let mut last = 0;
    for step in [
        "uses: actions/checkout@",
        "uses: actions/download-artifact@",
        "SHA256SUMS",
        "run: python3 .github/scripts/sbom.py --out dist/yonk.cdx.json",
        "uses: actions/attest-build-provenance@",
        "- name: Create the release and attach the assets",
    ] {
        let at = release
            .find(step)
            .unwrap_or_else(|| panic!("release job lacks `{step}`:\n{release}"));
        assert!(at >= last, "`{step}` is out of order");
        last = at;
    }
    for asset in [
        "dist/yonk-*.tar.gz",
        "dist/yonk-*.zip",
        "dist/yonk.cdx.json",
    ] {
        assert!(
            release.contains(&format!("            {asset}\n")),
            "{asset}"
        );
    }
    // Pinned by full commit id.
    let pin = release
        .split("attest-build-provenance@")
        .nth(1)
        .and_then(|s| s.split_whitespace().next())
        .unwrap();
    assert!(
        pin.len() == 40 && pin.bytes().all(|b| b.is_ascii_hexdigit()),
        "{pin}"
    );
}

#[test]
fn only_the_release_job_can_attest() {
    let wf = read(".github/workflows/release.yml");
    let release = job(&wf, "release");
    for grant in ["contents: write", "id-token: write", "attestations: write"] {
        assert!(release.contains(&format!("      {grant}\n")), "{grant}");
    }
    assert_eq!(wf.matches("attestations: write").count(), 1);
}

#[test]
fn security_policy_says_how_to_verify_a_download() {
    let doc = read("SECURITY.md");
    assert!(doc.contains("## Verify a download"));
    assert!(doc.contains(
        "gh attestation verify yonk-x86_64-unknown-linux-gnu.tar.gz --repo kaiserarg/yonk"
    ));
    assert!(doc.contains("yonk.cdx.json"));
}

#[cfg(unix)]
#[test]
fn sbom_lists_the_shipped_crates_from_the_lockfile() {
    let dir = test_support::TempDir::new("sbom");
    let out = dir.path().join("yonk.cdx.json");
    let run = std::process::Command::new("python3")
        .arg(root().join(".github/scripts/sbom.py"))
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    let bom: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();

    assert_eq!(bom["bomFormat"], "CycloneDX");
    assert_eq!(bom["specVersion"], "1.5");
    assert_eq!(bom["metadata"]["component"]["name"], "yonk");
    assert_eq!(
        bom["metadata"]["component"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    let components = bom["components"].as_array().unwrap();
    let find = |name: &str| components.iter().find(|c| c["name"] == name);
    for name in ["yonk-core", "tree-sitter", "tree-sitter-python"] {
        assert!(find(name).is_some(), "SBOM lacks {name}");
    }
    // The version and checksum are the lockfile's.
    let ts = find("tree-sitter").unwrap();
    assert!(read("Cargo.lock").contains(&format!(
        "name = \"tree-sitter\"\nversion = {}\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = {}\n",
        ts["version"], ts["hashes"][0]["content"]
    )));
    // The browser build is not part of the binary.
    assert!(find("yonk-wasm").is_none());
    // Every dependency edge points at a listed component.
    let refs: Vec<&serde_json::Value> = components.iter().map(|c| &c["bom-ref"]).collect();
    for dep in bom["dependencies"].as_array().unwrap() {
        for to in dep["dependsOn"].as_array().unwrap() {
            assert!(refs.contains(&to), "{to} is not listed");
        }
    }
}
