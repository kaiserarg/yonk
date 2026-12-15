//! Launch GIFs (`docs/assets/`, bead yonk-xpq.2).
//!
//! - `required_tapes_exist`: the demo, radar-hook and conflict-fix tapes exist.
//! - `every_tape_has_its_gif`: each tape in `docs/assets/tapes/` writes
//!   `docs/assets/<name>.gif`, and that GIF is committed, is a GIF, and is
//!   under 2 MB.
//! - `tape_setup_scripts_exist`: every script a tape sources exists.
//! - `readme_embeds_demo_above_the_fold`: the README shows the demo GIF before
//!   its first `##` section.
//! - `readme_asset_links_resolve`: every README link or image into
//!   `docs/assets/` points at a file that exists.
//! - `render_sh_explains_missing_tools`: with no vhs on PATH, render.sh exits
//!   1 and prints how to install it (rendering itself needs vhs, ttyd, ffmpeg
//!   and a browser, so it is run by hand: `bash docs/assets/render.sh`).
//!
//! No network access.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};
use std::process::Command;

const MAX_GIF_BYTES: u64 = 2 * 1024 * 1024;
const REQUIRED: &[&str] = &["demo", "radar-hook", "conflict-fix"];

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("reading {rel}: {e}"))
}

/// (name, contents) of every `docs/assets/tapes/*.tape`, sorted by name.
fn tapes() -> Vec<(String, String)> {
    let dir = repo_root().join("docs/assets/tapes");
    let mut out: Vec<(String, String)> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("reading {}: {e}", dir.display()))
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if path.extension()? != "tape" {
                return None;
            }
            let name = path.file_stem()?.to_string_lossy().into_owned();
            let body = std::fs::read_to_string(&path).ok()?;
            Some((name, body))
        })
        .collect();
    out.sort();
    out
}

#[test]
fn required_tapes_exist() {
    let names: Vec<String> = tapes().into_iter().map(|(n, _)| n).collect();
    for want in REQUIRED {
        assert!(
            names.iter().any(|n| n == want),
            "docs/assets/tapes/{want}.tape is missing (have {names:?})"
        );
    }
}

#[test]
fn every_tape_has_its_gif() {
    for (name, body) in tapes() {
        let outputs: Vec<&str> = body
            .lines()
            .filter_map(|l| l.trim().strip_prefix("Output "))
            .map(str::trim)
            .collect();
        let want = format!("docs/assets/{name}.gif");
        assert_eq!(
            outputs,
            vec![want.as_str()],
            "{name}.tape must have exactly one `Output {want}`"
        );
        let path = repo_root().join(&want);
        let bytes = std::fs::read(&path).unwrap_or_else(|e| {
            panic!("{want} is not committed ({e}); run `bash docs/assets/render.sh {name}`")
        });
        assert!(
            bytes.starts_with(b"GIF89a") || bytes.starts_with(b"GIF87a"),
            "{want} is not a GIF"
        );
        let size = bytes.len() as u64;
        assert!(
            size < MAX_GIF_BYTES,
            "{want} is {size} bytes; keep each GIF under 2 MB"
        );
    }
}

#[test]
fn tape_setup_scripts_exist() {
    for (name, body) in tapes() {
        for line in body.lines() {
            let Some(rest) = line.split("source ").nth(1) else {
                continue;
            };
            let script = rest.split_whitespace().next().unwrap_or("");
            assert!(
                repo_root().join(script).is_file(),
                "{name}.tape sources {script}, which does not exist"
            );
        }
    }
}

/// Targets of Markdown links and images (`](target)`), anchors dropped.
fn link_targets(md: &str) -> Vec<String> {
    md.split("](")
        .skip(1)
        .filter_map(|rest| rest.split(')').next())
        .map(|t| t.split('#').next().unwrap_or("").trim().to_string())
        .collect()
}

#[test]
fn readme_embeds_demo_above_the_fold() {
    let readme = read("README.md");
    let top = readme.split("\n## ").next().unwrap_or("");
    assert!(
        top.contains("![") && top.contains("](docs/assets/demo.gif)"),
        "README must show docs/assets/demo.gif as an image before its first `##` section"
    );
}

#[test]
fn readme_asset_links_resolve() {
    let readme = read("README.md");
    let assets: Vec<String> = link_targets(&readme)
        .into_iter()
        .filter(|t| t.starts_with("docs/assets/"))
        .collect();
    for want in REQUIRED {
        let gif = format!("docs/assets/{want}.gif");
        assert!(assets.contains(&gif), "README does not link {gif}");
    }
    for target in assets {
        assert!(
            repo_root().join(&target).is_file(),
            "README links {target}, which does not exist"
        );
    }
}

#[cfg(unix)]
#[test]
fn render_sh_explains_missing_tools() {
    // A PATH with just what render.sh needs to reach its tool check, so the
    // result does not depend on whether this machine has vhs installed.
    let bin = std::env::temp_dir().join(format!("yonk-render-path-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&bin);
    std::fs::create_dir_all(&bin).expect("temp dir");
    let mut bash = None;
    for tool in ["bash", "dirname", "cat"] {
        let found = ["/bin", "/usr/bin", "/usr/local/bin"]
            .iter()
            .map(|d| Path::new(d).join(tool))
            .find(|p| p.is_file());
        let Some(found) = found else {
            eprintln!("skipping: {tool} not found");
            return;
        };
        std::os::unix::fs::symlink(&found, bin.join(tool)).expect("symlink");
        if tool == "bash" {
            bash = Some(found);
        }
    }
    let out = Command::new(bash.expect("bash"))
        .arg(repo_root().join("docs/assets/render.sh"))
        .env("PATH", &bin)
        .output()
        .expect("running render.sh");
    let _ = std::fs::remove_dir_all(&bin);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "stderr: {stderr}");
    assert!(stderr.contains("missing: vhs"), "stderr: {stderr}");
    assert!(
        stderr.contains("brew install vhs")
            && stderr.contains("go install github.com/charmbracelet/vhs"),
        "stderr: {stderr}"
    );
}
