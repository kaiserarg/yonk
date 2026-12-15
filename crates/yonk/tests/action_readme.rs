//! The `yonk check` Action's Marketplace README (bead yonk-xpq.31):
//! every input and output declared in `action/action.yml` is documented in
//! `action/README.md` (as a backticked name in a table row), the README has
//! a copy-paste workflow that uses the Action, and its relative links
//! resolve. No YAML dependency: the inputs and outputs are read with a small
//! line-based parser that understands the shape of `action.yml`.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("reading {rel}: {e}"))
}

/// The keys directly under the top-level `section:` mapping of an
/// `action.yml` (the lines indented by exactly two spaces, ending in `:`).
fn section_keys(yaml: &str, section: &str) -> Vec<String> {
    let header = format!("{section}:");
    let mut keys = Vec::new();
    let mut inside = false;
    for line in yaml.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if !line.starts_with(' ') {
            inside = line.trim_end() == header;
            continue;
        }
        if !inside {
            continue;
        }
        if let Some(rest) = line.strip_prefix("  ") {
            if !rest.starts_with(' ') {
                if let Some(key) = rest.trim_end().strip_suffix(':') {
                    keys.push(key.to_string());
                }
            }
        }
    }
    keys
}

/// Whether the README has a table row whose first cell is `` `name` ``.
fn documented_in_table(readme: &str, name: &str) -> bool {
    let cell = format!("| `{name}` |");
    readme.lines().any(|l| l.trim_start().starts_with(&cell))
}

#[test]
fn section_keys_parses_action_shape() {
    let yaml = "name: x\ninputs:\n  a:\n    description: d\n    default: \"\"\n  b-c:\n    required: false\n\noutputs:\n  n:\n    value: ${{ x }}\nruns:\n  using: composite\n";
    assert_eq!(section_keys(yaml, "inputs"), ["a", "b-c"]);
    assert_eq!(section_keys(yaml, "outputs"), ["n"]);
    assert!(section_keys(yaml, "missing").is_empty());
}

#[test]
fn every_action_input_and_output_is_documented() {
    let action = read("action/action.yml");
    let readme = read("action/README.md");
    let inputs = section_keys(&action, "inputs");
    let outputs = section_keys(&action, "outputs");
    assert!(
        !inputs.is_empty(),
        "no inputs parsed from action/action.yml"
    );
    assert!(
        !outputs.is_empty(),
        "no outputs parsed from action/action.yml"
    );
    let missing: Vec<&String> = inputs
        .iter()
        .chain(&outputs)
        .filter(|name| !documented_in_table(&readme, name))
        .collect();
    assert!(
        missing.is_empty(),
        "action/README.md does not document these action.yml inputs/outputs \
         (add a `| `name` | ... |` table row): {missing:?}"
    );
}

#[test]
fn readme_has_a_copy_paste_workflow() {
    let readme = read("action/README.md");
    for needle in [
        "```yaml",
        "on:\n  pull_request:",
        "actions/checkout@v4",
        "fetch-depth: 0",
        "uses: kaiserarg/yonk/action@main",
    ] {
        assert!(readme.contains(needle), "action/README.md lacks {needle:?}");
    }
}

#[test]
fn readme_relative_links_resolve() {
    let readme = read("action/README.md");
    let dir = repo_root().join("action");
    for (i, _) in readme.match_indices("](") {
        let target = &readme[i + 2..];
        let Some(end) = target.find(')') else {
            continue;
        };
        let target = &target[..end];
        if target.contains("://") || target.starts_with('#') || target.starts_with("mailto:") {
            continue;
        }
        let path = target.split('#').next().unwrap_or(target);
        assert!(
            dir.join(path).exists(),
            "action/README.md links to missing {target}"
        );
    }
}
