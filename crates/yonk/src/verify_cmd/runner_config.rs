//! The parts of runner config that a test run can execute, for the original
//! dev-tooling needles (bead `yonk-prwr`): a `pretest` hook running `nox`, a
//! Makefile `test` target running `benchmarks/run.py`, `testpaths` listing
//! `docs`. Package metadata, dependency lists and scripts or targets that no
//! test entry point reaches (a `docs` script, `.PHONY: docs bench`) are left
//! out, so that a docs or benchmark change in a repo whose config merely
//! mentions them still runs nothing. Anything this can't read (bad JSON) is
//! kept whole: more text can only select more tests.

use std::collections::BTreeSet;

use serde_json::Value;

/// Whether `text` names `needle` as a whole word: no identifier character
/// (`[A-Za-z0-9_]`) right before or after it. `pytest-benchmark` names
/// `benchmark`, `doctest` doesn't name `doc`. Surrounding spaces in the
/// needle (`"fab "`) are ignored.
pub(super) fn names_word(text: &str, needle: &str) -> bool {
    let needle = needle.trim();
    if needle.is_empty() {
        return false;
    }
    let ident = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    text.match_indices(needle).any(|(i, _)| {
        !ident(text[..i].chars().next_back()) && !ident(text[i + needle.len()..].chars().next())
    })
}

/// The text of runner config `name` that a test run may execute or read.
pub(super) fn test_text(name: &str, text: &str) -> String {
    if name == "package.json" {
        package_json(text)
    } else if [".toml", ".cfg", ".ini"].iter().any(|e| name.ends_with(e)) {
        ini_like(text)
    } else {
        // Makefile, makefile, GNUmakefile, justfile, Justfile.
        make_like(text)
    }
}

/// Top-level `package.json` keys that only describe or publish the package.
const PACKAGE_META: &[&str] = &[
    "name",
    "version",
    "description",
    "keywords",
    "homepage",
    "bugs",
    "repository",
    "author",
    "contributors",
    "maintainers",
    "license",
    "funding",
    "files",
    "directories",
    "publishConfig",
    "engines",
    "os",
    "cpu",
    "private",
    "packageManager",
    "dependencies",
    "devDependencies",
    "peerDependencies",
    "peerDependenciesMeta",
    "optionalDependencies",
    "bundledDependencies",
    "bundleDependencies",
];

/// `package.json` without metadata and dependencies, and with only the
/// scripts a test run reaches (see [`test_scripts`]). Other keys (`jest`,
/// `mocha`, `ava`, `workspaces`, ...) are kept whole.
fn package_json(text: &str) -> String {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(text) else {
        return text.to_string();
    };
    let mut out = String::new();
    for (key, value) in &map {
        if PACKAGE_META.contains(&key.as_str()) {
            continue;
        }
        match (key.as_str(), value) {
            ("scripts", Value::Object(scripts)) => {
                let scripts: Vec<(&str, String)> = scripts
                    .iter()
                    .map(|(k, v)| match v {
                        Value::String(s) => (k.as_str(), s.clone()),
                        other => (k.as_str(), other.to_string()),
                    })
                    .collect();
                for (k, v) in test_scripts(&scripts) {
                    out.push_str(&format!("{k}: {v}\n"));
                }
            }
            _ => out.push_str(&format!("{key}: {value}\n")),
        }
    }
    out
}

/// Whether a script or target name is a test entry point: `test`,
/// `test:unit`, `pretest`, `posttest`, `tests`.
fn test_entry(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ["test", "pretest", "posttest"]
        .iter()
        .any(|p| lower.starts_with(p))
}

/// The words of a command line, split on anything a script or target name
/// can't contain.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| {
        !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.' | '*' | '@' | '/'))
    })
    .filter(|w| !w.is_empty())
}

/// The scripts a test run reaches: the test entry points, then every script
/// one of them names (`npm run build`, `run-s lint:*`), with its `pre`/`post`
/// hooks, until nothing new is added.
fn test_scripts<'a>(scripts: &'a [(&'a str, String)]) -> Vec<(&'a str, &'a str)> {
    let names: BTreeSet<&str> = scripts.iter().map(|(k, _)| *k).collect();
    let mut reached: BTreeSet<&str> = names.iter().copied().filter(|k| test_entry(k)).collect();
    let mut todo: Vec<&str> = reached.iter().copied().collect();
    while let Some(key) = todo.pop() {
        let mut next: Vec<&str> = Vec::new();
        for hook in [format!("pre{key}"), format!("post{key}")] {
            next.extend(names.get(hook.as_str()).copied());
        }
        let body = scripts
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.as_str())
            .unwrap_or("");
        for word in words(body) {
            if let Some(prefix) = word.strip_suffix('*') {
                next.extend(names.iter().copied().filter(|n| n.starts_with(prefix)));
            } else {
                next.extend(names.get(word).copied());
            }
        }
        for n in next {
            if reached.insert(n) {
                todo.push(n);
            }
        }
    }
    scripts
        .iter()
        .filter(|(k, _)| reached.contains(k))
        .map(|(k, v)| (*k, v.as_str()))
        .collect()
}

/// INI/TOML sections that only describe, build or publish the package: the
/// `docs` extra in `[project.optional-dependencies]` loads nothing in a test
/// run. Matched exactly, or as a prefix when the entry ends with `.`, `*`.
const META_SECTIONS: &[&str] = &[
    "project",
    "project.urls",
    "project.optional-dependencies",
    "project.scripts",
    "project.gui-scripts",
    "build-system",
    "dependency-groups",
    "tool.setuptools*",
    "tool.hatch.build*",
    "tool.hatch.version",
    "tool.hatch.metadata*",
    "tool.poetry",
    "tool.poetry.dependencies",
    "tool.poetry.dev-dependencies",
    "tool.poetry.group.*",
    "tool.poetry.urls",
    "tool.poetry.extras",
    "tool.poetry.scripts",
    "tool.flit*",
    "tool.maturin",
    "metadata",
    "options",
    "options.extras_require",
    "options.packages.find",
    "options.package_data",
    "options.exclude_package_data",
    "options.data_files",
    "bdist_wheel",
    "sdist",
    "egg_info",
];

/// Lines kept even inside a metadata section: entry points can register a
/// pytest plugin (`pytest11`).
const KEEP_MARKERS: &[&str] = &["entry-points", "entry_points", "pytest11"];

/// INI/TOML config without linter sections (as `runner_lines`) and without
/// metadata sections ([`META_SECTIONS`]).
fn ini_like(text: &str) -> String {
    let mut out = String::new();
    let mut drop = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            let header = t.to_ascii_lowercase();
            let lint = super::LINT_SECTIONS.iter().any(|s| header.contains(s));
            drop = lint || meta_section(&header);
        }
        if !drop || KEEP_MARKERS.iter().any(|m| t.contains(m)) {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Whether lowercase header line `header` (`[project.urls]`, `[[tool.x]]`,
/// `[tool.poetry.group.docs.dependencies]`) opens a metadata section.
fn meta_section(header: &str) -> bool {
    let header = header.split('#').next().unwrap_or("").trim();
    let name: String = header
        .trim_start_matches('[')
        .trim_end_matches(']')
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '"' && *c != '\'')
        .collect();
    META_SECTIONS.iter().any(|s| match s.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => name == *s,
    })
}

/// Makefile or justfile text a test target runs: every rule whose target is
/// a test entry point (`test`, `test-unit`), the rules those name as
/// prerequisites or in their recipes (`$(MAKE) docs`, `just bench`), the
/// global lines (`include`, conditionals), and the variables the kept text
/// uses. Rules nothing reaches (`docs:`, `.PHONY: docs bench`) are dropped.
fn make_like(text: &str) -> String {
    struct Rule<'a> {
        targets: Vec<&'a str>,
        lines: Vec<&'a str>,
    }
    let mut rules: Vec<Rule> = Vec::new();
    let mut globals: Vec<&str> = Vec::new();
    let mut in_rule = false;
    for line in text.lines() {
        let indented = line.starts_with([' ', '\t']);
        if indented && in_rule {
            if let Some(rule) = rules.last_mut() {
                rule.lines.push(line);
            }
            continue;
        }
        in_rule = false;
        if let Some(targets) = rule_targets(line) {
            rules.push(Rule {
                targets,
                lines: vec![line],
            });
            in_rule = true;
        } else if !line.trim().is_empty() {
            globals.push(line);
        }
    }
    let names: BTreeSet<&str> = rules.iter().flat_map(|r| r.targets.clone()).collect();
    let mut reached: BTreeSet<&str> = names.iter().copied().filter(|t| test_entry(t)).collect();
    loop {
        let mut grew = false;
        for rule in &rules {
            if !rule.targets.iter().any(|t| reached.contains(t)) {
                continue;
            }
            for line in &rule.lines {
                // Make and just target names never hold `:`.
                for word in words(line).flat_map(|w| w.split(':')) {
                    if let Some(name) = names.get(word) {
                        grew |= reached.insert(name);
                    }
                }
            }
        }
        if !grew {
            break;
        }
    }
    let mut out = String::new();
    for rule in &rules {
        if rule.targets.iter().any(|t| reached.contains(t)) {
            for line in &rule.lines {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    // Globals: keep everything but assignments to variables the kept text
    // never uses, adding newly used ones until nothing changes.
    let mut kept = vec![false; globals.len()];
    loop {
        let mut grew = false;
        for (i, line) in globals.iter().enumerate() {
            if kept[i] {
                continue;
            }
            let used = match assigned_var(line) {
                Some(var) => names_word(&out, var),
                None => true,
            };
            if used {
                kept[i] = true;
                out.push_str(line);
                out.push('\n');
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    out
}

/// The targets of a rule header line (`test lint: deps`, `test *ARGS:`),
/// or `None` for anything else: indented or comment lines, and assignments
/// (`X := 1`, `X = a:b`).
fn rule_targets(line: &str) -> Option<Vec<&str>> {
    if line.starts_with([' ', '\t', '#']) {
        return None;
    }
    let colon = line.find(':')?;
    let (head, rest) = line.split_at(colon);
    if head.contains('=') || rest[1..].starts_with('=') || rest[1..].starts_with(":=") {
        return None;
    }
    let targets: Vec<&str> = head.split_whitespace().collect();
    (!targets.is_empty()).then_some(targets)
}

/// The variable a global line assigns (`NOX = nox -s tests`,
/// `export BENCH ?= benchmarks`, `docs_dir := "docs"`), if it is one.
fn assigned_var(line: &str) -> Option<&str> {
    let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
    let end = line
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')))
        .unwrap_or(line.len());
    let (var, rest) = line.split_at(end);
    let rest = rest.trim_start();
    let assigns = ["=", ":=", "::=", "?=", "+=", "!="]
        .iter()
        .any(|op| rest.starts_with(op));
    (!var.is_empty() && assigns).then_some(var)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_word_table() {
        for (text, needle, want) in [
            ("nox -s tests", "nox", true),
            ("python benchmarks/run.py", "benchmarks", true),
            ("pytest-benchmark", "benchmark", true),
            ("docs-build", "docs", true),
            ("--doctest-modules", "doc", false),
            ("benchmarks", "bench", false),
            ("image", "mage", false),
            ("fab deploy", "fab ", true),
            ("prefab", "fab ", false),
            ("anything", "  ", false),
            ("équipe nox", "nox", true),
        ] {
            assert_eq!(names_word(text, needle), want, "{text:?} {needle:?}");
        }
    }

    #[test]
    fn package_json_keeps_only_test_reachable_scripts() {
        let json = r#"{
            "name": "docs-site",
            "description": "benchmarks and docs",
            "files": ["docs"],
            "devDependencies": {"gulp": "4"},
            "scripts": {
                "test": "jest && npm run check",
                "check": "run-s lint:*",
                "lint:types": "tsc",
                "pretest": "node prep.js",
                "docs": "typedoc docs",
                "bench": "node benchmarks/run.js"
            },
            "jest": {"globalSetup": "./setup.js"}
        }"#;
        let kept = test_text("package.json", json);
        for want in [
            "test: jest",
            "check: run-s",
            "lint:types: tsc",
            "pretest:",
            "globalSetup",
        ] {
            assert!(kept.contains(want), "{want}: {kept}");
        }
        for word in ["docs", "benchmarks", "gulp"] {
            assert!(!names_word(&kept, word), "{word}: {kept}");
        }
        // A hook that runs the tooling, directly or through another script.
        for scripts in [
            r#"{"pretest": "nox -s prep"}"#,
            r#"{"test": "npm run prep && jest", "prep": "gulp build"}"#,
            r#"{"test:unit": "jest", "posttest:unit": "node benchmarks/x.js"}"#,
            r#"{"test": "run-p t:*", "t:docs": "make docs"}"#,
        ] {
            let kept = test_text("package.json", &format!(r#"{{"scripts": {scripts}}}"#));
            assert!(
                ["nox", "gulp", "benchmarks", "docs"]
                    .iter()
                    .any(|n| names_word(&kept, n)),
                "{scripts}: {kept}"
            );
        }
        // Unreadable JSON is kept whole.
        assert_eq!(test_text("package.json", "{docs"), "{docs");
    }

    #[test]
    fn ini_like_drops_metadata_but_not_runner_sections() {
        let toml = "[project]\nname = 'docs'\nentry-points.pytest11.x = 'benchmarks.plug'\n\
                    [project.optional-dependencies]\ndocs = ['sphinx']\n\
                    [tool.poetry.group.docs.dependencies]\nmkdocs = '*'\n\
                    [tool.ruff]\nexclude = ['benchmarks']\n\
                    [tool.pytest.ini_options]\ntestpaths = ['tests', 'docs']\n\
                    [tool.setuptools.packages.find]\nexclude = ['bench']\n";
        let kept = test_text("pyproject.toml", toml);
        assert!(kept.contains("testpaths = ['tests', 'docs']"), "{kept}");
        assert!(kept.contains("benchmarks.plug"), "{kept}");
        for gone in ["sphinx", "mkdocs", "name = 'docs'", "exclude"] {
            assert!(!kept.contains(gone), "{gone}: {kept}");
        }
        let cfg = "[metadata]\nname = docs\n[options.extras_require]\ndocs = sphinx\n\
                   [options.entry_points]\npytest11 = b = benchmarks.plugin\n\
                   [testenv]\ncommands = nox -s tests\n";
        let kept = test_text("setup.cfg", cfg);
        assert!(names_word(&kept, "nox"), "{kept}");
        assert!(names_word(&kept, "benchmarks"), "{kept}");
        assert!(!names_word(&kept, "docs"), "{kept}");
        assert!(meta_section(
            "[ tool.poetry.group.\"docs\".dependencies ] # x"
        ));
        assert!(!meta_section("[tool.pytest.ini_options]"));
        assert!(!meta_section("[project.entry-points.pytest11]"));
    }

    #[test]
    fn make_like_keeps_what_test_targets_run() {
        let make = "NOX = nox -s tests\nDOCS_DIR = docs\ninclude common.mk\n\
                    .PHONY: test docs bench\n\
                    test: build\n\tpytest\n\
                    build:\n\t$(NOX)\n\
                    docs:\n\tsphinx-build $(DOCS_DIR)\n\
                    bench:\n\tpython benchmarks/run.py\n";
        let kept = test_text("Makefile", make);
        assert!(kept.contains("NOX = nox -s tests"), "{kept}");
        assert!(kept.contains("include common.mk"), "{kept}");
        assert!(kept.contains("build:"), "{kept}");
        assert!(!names_word(&kept, "docs"), "{kept}");
        assert!(!names_word(&kept, "benchmarks"), "{kept}");
        assert!(!kept.contains("DOCS_DIR"), "{kept}");
        // A recipe that calls another target by name reaches it.
        let make = "test:\n\tpytest\n\t$(MAKE) bench\nbench:\n\tpython benchmarks/run.py\n";
        assert!(names_word(&test_text("GNUmakefile", make), "benchmarks"));
        // justfile: parameters, `:=` assignments, `just` calls.
        let just = "bench_dir := \"benchmarks\"\nset shell := [\"bash\", \"-c\"]\n\
                    test *ARGS: prep\n    pytest {{ARGS}}\n\
                    prep:\n    python {{bench_dir}}/prep.py\n\
                    docs:\n    mkdocs build -f docs/mkdocs.yml\n";
        let kept = test_text("justfile", just);
        assert!(names_word(&kept, "benchmarks"), "{kept}");
        assert!(kept.contains("set shell"), "{kept}");
        assert!(!names_word(&kept, "docs"), "{kept}");
        // No test target: only globals that aren't unused assignments.
        assert_eq!(test_text("Makefile", "X = docs\ndocs:\n\tmake\n"), "");
    }

    #[test]
    fn rule_and_assignment_parsing() {
        assert_eq!(rule_targets("test lint: deps"), Some(vec!["test", "lint"]));
        assert_eq!(rule_targets("test *ARGS:"), Some(vec!["test", "*ARGS"]));
        for line in ["X := 1", "X = a:b", "\ttest:", "# test:", "X ::= 1", ": x"] {
            assert_eq!(rule_targets(line), None, "{line}");
        }
        assert_eq!(assigned_var("export BENCH ?= benchmarks"), Some("BENCH"));
        assert_eq!(assigned_var("docs_dir := \"docs\""), Some("docs_dir"));
        assert_eq!(assigned_var("include x.mk"), None);
    }
}
