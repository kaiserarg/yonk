//! Validates `.github/ISSUE_TEMPLATE/*.yml` as part of `cargo test`, so CI and
//! swarm/verify.sh catch an issue form GitHub would silently drop from the
//! "New issue" page. The checker is `.github/scripts/check_issue_templates.py`
//! (Python + PyYAML). These tests skip when python3 or PyYAML is missing; the
//! `Issue templates` workflow (.github/workflows/issue-templates.yml) installs
//! PyYAML and runs the checker unconditionally, so CI always covers it.
//!
//! The launch forms (bead yonk-xpq.32) are also checked here without Python:
//! each form has `name`, `description` and `body`, the two merge forms ask for
//! the `yonk report` bundle, `yonk --version` and the language, and
//! `config.yml` points vulnerability reports at SECURITY.md.

#[path = "../src/test_support.rs"]
mod test_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

/// Runs the checker on `dir`. `None` means the checker can't run here
/// (no python3 or no PyYAML).
fn check(dir: &Path) -> Option<Output> {
    let script = repo_root().join(".github/scripts/check_issue_templates.py");
    let out = match Command::new("python3").arg(&script).arg(dir).output() {
        Ok(out) => out,
        Err(e) => {
            eprintln!("python3 not runnable ({e}); skipping (issue-templates.yml runs it)");
            return None;
        }
    };
    let stderr = String::from_utf8_lossy(&out.stderr);
    if out.status.code() == Some(2) && stderr.contains("PyYAML is not installed") {
        eprintln!("PyYAML not installed; skipping (issue-templates.yml runs it)");
        return None;
    }
    Some(out)
}

fn describe(out: &Output) -> String {
    format!(
        "exit {:?}\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn repo_issue_templates_are_valid() {
    let dir = repo_root().join(".github/ISSUE_TEMPLATE");
    let forms = fs::read_dir(&dir)
        .expect("read .github/ISSUE_TEMPLATE")
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".yml"))
        .count();
    assert!(forms >= 2, "expected issue forms in {}", dir.display());
    let Some(out) = check(&dir) else { return };
    assert!(
        out.status.success(),
        "issue templates invalid\n{}",
        describe(&out)
    );
}

const VALID_FORM: &str = "\
name: Bug
description: Something broke.
labels: [bug]
body:
  - type: markdown
    attributes:
      value: Thanks.
  - type: textarea
    id: what
    attributes:
      label: What happened
      render: text
    validations:
      required: true
  - type: dropdown
    id: kind
    attributes:
      label: Kind
      options: [a, b]
";

const VALID_CONFIG: &str = "\
blank_issues_enabled: false
contact_links:
  - name: Docs
    url: https://example.com
    about: Read first.
";

fn write_case(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("issue_templates")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create case dir");
    for (file, text) in files {
        fs::write(dir.join(file), text).expect("write case file");
    }
    dir
}

#[test]
fn valid_fixtures_pass() {
    let dir = write_case(
        "valid",
        &[
            ("bug.yml", VALID_FORM),
            ("other.yaml", VALID_FORM),
            ("config.yml", VALID_CONFIG),
        ],
    );
    let Some(out) = check(&dir) else { return };
    assert!(out.status.success(), "{}", describe(&out));
    assert!(String::from_utf8_lossy(&out.stdout).contains("3 file(s) OK"));
}

#[test]
fn invalid_templates_are_rejected() {
    // (case name, file name, contents, expected message fragment)
    let cases: &[(&str, &str, String, &str)] = &[
        ("syntax", "bug.yml", "name: [unclosed\n".into(), "cannot parse"),
        ("tab_indent", "bug.yml", format!("{VALID_FORM}\tbad: 1\n"), "cannot parse"),
        (
            "duplicate_key",
            "bug.yml",
            VALID_FORM.replace("labels: [bug]", "name: Again"),
            "duplicate key 'name'",
        ),
        (
            "missing_name",
            "bug.yml",
            VALID_FORM.replace("name: Bug\n", ""),
            "name is required",
        ),
        (
            "missing_description",
            "bug.yml",
            VALID_FORM.replace("description: Something broke.\n", ""),
            "description is required",
        ),
        (
            "unknown_top_key",
            "bug.yml",
            VALID_FORM.replace("labels:", "lables:"),
            "unknown top-level key 'lables'",
        ),
        ("no_body", "bug.yml", "name: Bug\ndescription: x\n".into(), "body is required"),
        (
            "bad_element_type",
            "bug.yml",
            VALID_FORM.replace("type: textarea", "type: text"),
            "type must be one of",
        ),
        (
            "missing_label",
            "bug.yml",
            VALID_FORM.replace("label: What happened\n", ""),
            "attributes.label is required",
        ),
        (
            "duplicate_id",
            "bug.yml",
            VALID_FORM.replace("id: kind", "id: what"),
            "'what' is used twice",
        ),
        (
            "duplicate_label",
            "bug.yml",
            VALID_FORM.replace("label: Kind", "label: What happened"),
            "is used twice",
        ),
        (
            "bad_id_chars",
            "bug.yml",
            VALID_FORM.replace("id: kind", "id: \"the kind\""),
            "id must contain only",
        ),
        (
            "markdown_without_value",
            "bug.yml",
            VALID_FORM.replace("value: Thanks.", "label: Thanks."),
            "attributes.value is required",
        ),
        (
            "dropdown_without_options",
            "bug.yml",
            VALID_FORM.replace("      options: [a, b]\n", ""),
            "options must be a non-empty list",
        ),
        (
            "required_not_bool",
            "bug.yml",
            VALID_FORM.replace("required: true", "required: \"yes please\""),
            "required must be true or false",
        ),
        (
            "render_on_input",
            "bug.yml",
            VALID_FORM.replace("type: textarea", "type: input"),
            "render is only valid for textarea",
        ),
        (
            "only_markdown",
            "bug.yml",
            "name: B\ndescription: d\nbody:\n  - type: markdown\n    attributes:\n      value: hi\n"
                .into(),
            "at least one non-markdown field",
        ),
        (
            "config_link_missing_about",
            "config.yml",
            VALID_CONFIG.replace("    about: Read first.\n", ""),
            "contact_links[0].about is required",
        ),
        (
            "config_blank_not_bool",
            "config.yml",
            VALID_CONFIG.replace("false", "\"no\""),
            "blank_issues_enabled must be true or false",
        ),
    ];
    for (name, file, text, expected) in cases {
        let dir = write_case(name, &[(file, text)]);
        let Some(out) = check(&dir) else { return };
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_eq!(
            out.status.code(),
            Some(1),
            "case {name}\n{}",
            describe(&out)
        );
        assert!(
            stdout.contains(expected),
            "case {name}: expected {expected:?}\n{}",
            describe(&out)
        );
    }
}

/// The launch issue forms: (file, asks for a `yonk report` bundle).
const LAUNCH_FORMS: &[(&str, bool)] = &[
    ("bad-merge.yml", true),
    ("false-clean-merge.yml", true),
    ("harness-request.yml", false),
];

fn read_template(file: &str) -> String {
    let path = repo_root().join(".github/ISSUE_TEMPLATE").join(file);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

/// Whether `yaml` has `key` as a top-level mapping key with a value (inline,
/// or a block that starts on the next line).
fn has_top_key(yaml: &str, key: &str) -> bool {
    let prefix = format!("{key}:");
    let mut lines = yaml.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(rest) = line.strip_prefix(&prefix) {
            if !rest.trim().is_empty() {
                return true;
            }
            return lines
                .peek()
                .is_some_and(|next| next.starts_with(' ') && !next.trim().is_empty());
        }
    }
    false
}

#[test]
fn every_form_has_name_description_and_body() {
    let dir = repo_root().join(".github/ISSUE_TEMPLATE");
    let mut forms: Vec<String> = fs::read_dir(&dir)
        .expect("read .github/ISSUE_TEMPLATE")
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| (n.ends_with(".yml") || n.ends_with(".yaml")) && !n.starts_with("config."))
        .collect();
    forms.sort();
    for (file, _) in LAUNCH_FORMS {
        assert!(forms.iter().any(|f| f == file), "{file} is missing");
    }
    for file in &forms {
        let text = read_template(file);
        for key in ["name", "description", "body"] {
            assert!(has_top_key(&text, key), "{file}: no top-level {key}");
        }
    }
}

#[test]
fn merge_forms_ask_for_report_bundle_version_and_language() {
    for (file, merge) in LAUNCH_FORMS {
        let text = read_template(file);
        assert_eq!(
            text.contains("yonk report"),
            *merge,
            "{file}: `yonk report` mention should be {merge}"
        );
        if *merge {
            assert!(
                text.contains("yonk --version"),
                "{file}: asks for no version"
            );
            assert!(
                text.contains("id: language"),
                "{file}: asks for no language"
            );
            assert!(text.contains("id: bundle"), "{file}: has no bundle field");
        }
    }
}

#[test]
fn config_links_security_policy() {
    let config = read_template("config.yml");
    assert!(
        config.contains("https://github.com/kaiserarg/yonk/blob/main/SECURITY.md"),
        "config.yml does not link SECURITY.md"
    );
    assert!(repo_root().join("SECURITY.md").is_file());
}

#[test]
fn has_top_key_cases() {
    let cases: &[(&str, &str, bool)] = &[
        ("name: Bug\n", "name", true),
        ("body:\n  - type: markdown\n", "body", true),
        ("body:\n", "body", false),
        ("body:\nname: x\n", "body", false),
        ("  name: nested\n", "name", false),
        ("names: x\n", "name", false),
    ];
    for (yaml, key, want) in cases {
        assert_eq!(has_top_key(yaml, key), *want, "{yaml:?} {key}");
    }
}
