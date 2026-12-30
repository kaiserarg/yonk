//! The try-in-browser Codespace (bead yonk-xpq.28): `.devcontainer/devcontainer.json`
//! parses, installs Yonk with `install.sh` (building from source as a
//! fallback), puts the install directory on `PATH`, and greets the user with
//! `yonk demo`. `.devcontainer/README.md` carries the "Open in Codespaces"
//! badge for the README and the site.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;

use serde_json::Value;

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("reading {rel}: {e}"))
}

fn devcontainer() -> Value {
    // Kept as strict JSON (no comments, no trailing commas) so it parses here.
    serde_json::from_str(&read(".devcontainer/devcontainer.json"))
        .expect(".devcontainer/devcontainer.json is not valid JSON")
}

/// A lifecycle command as one string. The spec allows a string, an array
/// (argv) or an object of named commands; all strings inside are joined.
fn command_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().map(command_text).collect::<Vec<_>>().join(" "),
        Value::Object(map) => map
            .values()
            .map(command_text)
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn command(dc: &Value, key: &str) -> String {
    let v = dc
        .get(key)
        .unwrap_or_else(|| panic!("devcontainer.json has no {key}"));
    command_text(v)
}

#[test]
fn devcontainer_parses_and_names_an_image() {
    let dc = devcontainer();
    let image = dc["image"].as_str().expect("image is a string");
    assert!(
        image.contains("rust") || image.contains("debian") || image.contains("bookworm"),
        "expected a small Rust or Debian image, got {image}"
    );
    assert!(dc["name"].as_str().is_some_and(|n| !n.is_empty()));
}

#[test]
fn create_command_installs_with_install_sh_and_falls_back_to_source() {
    let dc = devcontainer();
    let create = command(&dc, "postCreateCommand");
    let install = create
        .find("install.sh")
        .expect("postCreateCommand runs install.sh");
    let fallback = create
        .find("cargo install")
        .expect("postCreateCommand builds from source as a fallback");
    assert!(
        install < fallback,
        "install.sh must be tried first: {create}"
    );
    assert!(
        create.contains("--path crates/yonk"),
        "fallback builds this checkout: {create}"
    );
    assert!(
        repo_root().join("install.sh").is_file(),
        "install.sh is missing"
    );
}

#[test]
fn install_dir_is_on_path() {
    // install.sh and the cargo fallback (`--root $HOME/.local`) both write to
    // ~/.local/bin, which the image does not put on PATH by itself.
    let dc = devcontainer();
    let path = dc["remoteEnv"]["PATH"]
        .as_str()
        .expect("remoteEnv.PATH is set");
    assert!(
        path.contains("/.local/bin"),
        "PATH lacks ~/.local/bin: {path}"
    );
    assert!(
        path.contains("${containerEnv:PATH}"),
        "PATH must keep the image's PATH: {path}"
    );
    let create = command(&dc, "postCreateCommand");
    assert!(create.contains("--root \"$HOME/.local\""), "{create}");
}

#[test]
fn attach_command_points_at_yonk_demo() {
    let dc = devcontainer();
    let attach = command(&dc, "postAttachCommand");
    assert!(attach.contains("yonk demo"), "postAttachCommand: {attach}");
}

#[test]
fn readme_has_the_codespaces_badge() {
    let readme = read(".devcontainer/README.md");
    assert!(
        readme.contains("https://github.com/codespaces/badge.svg"),
        "badge image missing"
    );
    assert!(
        readme.contains("](https://codespaces.new/kaiserarg/yonk"),
        "badge link to codespaces.new missing"
    );
    assert!(readme.contains("yonk demo"));
}

/// The badge snippet `.devcontainer/README.md` documents: the line inside its
/// ```` ```markdown ```` block.
fn badge_snippet() -> String {
    let doc = read(".devcontainer/README.md");
    let block = doc
        .split("```markdown\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .expect(".devcontainer/README.md has a ```markdown block with the badge");
    let line = block.trim();
    assert!(line.starts_with("[![Open in GitHub Codespaces]"), "{line}");
    line.to_owned()
}

/// The badge link's target, e.g. `https://codespaces.new/kaiserarg/yonk?quickstart=1`.
fn codespaces_url(snippet: &str) -> &str {
    let at = snippet
        .find("](https://codespaces.new/")
        .expect("badge links to codespaces.new")
        + 2;
    snippet[at..].trim_end_matches(')')
}

/// Bead yonk-n4tb: the top-level README shows the documented badge,
/// verbatim, above its first `##` section.
#[test]
fn top_readme_shows_the_codespaces_badge() {
    let snippet = badge_snippet();
    let readme = read("README.md");
    let top = readme.split("\n## ").next().unwrap_or_default();
    assert!(
        top.contains(&snippet),
        "README.md must show {snippet} before its first `##` section"
    );
}

/// Bead yonk-n4tb: the site links to the same Codespace. It loads nothing
/// from a third party (`site/test_site.py`), so it uses a text link, not the
/// badge image.
#[test]
fn site_links_to_the_codespace() {
    let snippet = badge_snippet();
    let url = codespaces_url(&snippet);
    let page = read("site/src/pages/home.html");
    assert!(
        page.contains(&format!("href=\"{url}\"")),
        "site/src/pages/home.html must link to {url}"
    );
    assert!(
        !page.contains("codespaces/badge.svg"),
        "the site loads nothing from a third party: no badge image"
    );
}
