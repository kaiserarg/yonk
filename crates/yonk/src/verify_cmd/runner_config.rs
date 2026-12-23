//! The parts of runner config that a test run can execute, for the original
//! dev-tooling needles (bead `yonk-prwr`): a `pretest` hook running `nox`, a
//! Makefile `test` target running `benchmarks/run.py`, `testpaths` listing
//! `docs`. Package metadata, dependency lists and scripts or targets that no
//! test entry point reaches (a `docs` script, `.PHONY: docs bench`) are left
//! out, so that a docs or benchmark change in a repo whose config merely
//! mentions them still runs nothing. Anything this can't read (bad JSON) is
//! kept whole: more text can only select more tests.

use std::collections::{BTreeMap, BTreeSet};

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

/// Prefixes `concurrently` takes for a script: `npm:build`, `yarn:lint:*`.
const SCRIPT_RUNNERS: &[&str] = &["npm", "yarn", "pnpm", "bun", "node", "deno"];

/// Whether script glob `glob` (`lint:*`, `build:**`, `build:*:js`) can match
/// `name`: `name` has the text around the first and last `*`, and contains
/// the text between any two. That matches a little more than the real
/// globs do, which only keeps more scripts, but a file glob (`**/*.test.js`)
/// still matches no ordinary script.
fn glob_may_match(glob: &str, name: &str) -> bool {
    let (prefix, rest) = glob.split_once('*').unwrap_or((glob, ""));
    let (middle, suffix) = rest.rsplit_once('*').unwrap_or(("", rest));
    name.starts_with(prefix)
        && name.ends_with(suffix)
        && middle.split('*').all(|part| name.contains(part))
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
            // `concurrently "npm:build"` runs the script `build`.
            let script = word
                .split_once(':')
                .filter(|(runner, _)| SCRIPT_RUNNERS.contains(runner))
                .map(|(_, script)| script);
            for word in std::iter::once(word).chain(script) {
                if word.contains('*') {
                    next.extend(names.iter().copied().filter(|n| glob_may_match(word, n)));
                } else {
                    next.extend(names.get(word).copied());
                }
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

/// INI/TOML config without linter sections and without metadata sections
/// ([`META_SECTIONS`]). A linter or metadata section stays if it is a tox
/// environment that runs tests (`[testenv:coverage]`), or if kept text refers
/// to it (`{[flake8]deps}`).
fn ini_like(text: &str) -> String {
    struct Section<'a> {
        /// The lowercase name, if the section may be dropped.
        droppable: Option<String>,
        lines: Vec<&'a str>,
    }
    let mut sections = vec![Section {
        droppable: None,
        lines: Vec::new(),
    }];
    for line in text.lines() {
        if line.trim_start().starts_with('[') {
            sections.push(Section {
                droppable: section_name(line).filter(|name| {
                    super::LINT_SECTIONS.iter().any(|s| name.contains(s)) || meta_section(name)
                }),
                lines: Vec::new(),
            });
        }
        if let Some(section) = sections.last_mut() {
            section.lines.push(line);
        }
    }
    for section in &mut sections {
        let tox_env = section
            .droppable
            .as_ref()
            .is_some_and(|n| n.starts_with("testenv:") || n.starts_with("tool.tox.env"));
        let runs_tests = |l: &&str| names_word(l, "pytest") || names_word(l, "unittest");
        if tox_env && section.lines.iter().skip(1).any(runs_tests) {
            section.droppable = None;
        }
    }
    let mut todo: Vec<usize> = (0..sections.len())
        .filter(|&i| sections[i].droppable.is_none())
        .collect();
    while let Some(i) = todo.pop() {
        let refs: Vec<String> = sections[i]
            .lines
            .iter()
            .filter(|l| l.contains("{["))
            .map(|l| l.to_ascii_lowercase())
            .collect();
        if refs.is_empty() {
            continue;
        }
        for (j, section) in sections.iter_mut().enumerate() {
            let used = section.droppable.as_ref().is_some_and(|name| {
                let reference = format!("{{[{name}]");
                refs.iter().any(|l| l.contains(&reference))
            });
            if used {
                section.droppable = None;
                todo.push(j);
            }
        }
    }
    let mut out = String::new();
    for section in &sections {
        for line in &section.lines {
            if section.droppable.is_none() || KEEP_MARKERS.iter().any(|m| line.contains(m)) {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out
}

/// The lowercase name in section header `line`, without its comment, or
/// `None` if `line` may be something else: an array element
/// (`["coverage", "run"],`) also starts with `[`.
fn section_name(line: &str) -> Option<String> {
    let header = line.split(['#', ';']).next().unwrap_or("").trim();
    if !header.ends_with(']') || header.contains(',') {
        return None;
    }
    let name = header.trim_start_matches('[').trim_end_matches(']').trim();
    (!name.starts_with(['"', '\''])).then(|| name.to_ascii_lowercase())
}

/// Whether lowercase section name `header`, with or without its brackets
/// (`[project.urls]`, `[[tool.x]]`, `tool.poetry.group.docs.dependencies`),
/// is a metadata section's.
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
/// uses, with the rules those name in turn (`RUN = $(MAKE) docs`). Rules
/// nothing reaches (`docs:`, `.PHONY: docs bench`) are dropped.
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
    let mut by_target: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, rule) in rules.iter().enumerate() {
        for target in &rule.targets {
            by_target.entry(target).or_default().push(i);
        }
    }
    let vars: Vec<Option<&str>> = globals.iter().map(|l| droppable_var(l)).collect();
    let mut kept_rules: Vec<bool> = rules
        .iter()
        .map(|r| r.targets.iter().any(|t| test_entry(t)))
        .collect();
    let mut kept_globals: Vec<bool> = vars.iter().map(Option::is_none).collect();
    // Kept lines whose targets and variables aren't looked up yet.
    let mut todo: Vec<&str> = Vec::new();
    for (rule, _) in rules.iter().zip(&kept_rules).filter(|(_, kept)| **kept) {
        todo.extend(&rule.lines);
    }
    for (line, _) in globals.iter().zip(&kept_globals).filter(|(_, kept)| **kept) {
        todo.push(line);
    }
    while let Some(line) = todo.pop() {
        for (i, var) in vars.iter().enumerate() {
            if !kept_globals[i] && var.is_some_and(|var| names_word(line, var)) {
                kept_globals[i] = true;
                todo.push(globals[i]);
            }
        }
        // Lines of rules never start with `#`.
        if line.starts_with('#') {
            continue;
        }
        // Make and just target names never hold `:`.
        for word in words(line).flat_map(|w| w.split(':')) {
            for &i in by_target.get(word).into_iter().flatten() {
                if !kept_rules[i] {
                    kept_rules[i] = true;
                    todo.extend(&rules[i].lines);
                }
            }
        }
    }
    let rule_lines = rules
        .iter()
        .zip(kept_rules)
        .filter(|(_, kept)| *kept)
        .flat_map(|(rule, _)| rule.lines.iter().copied());
    let global_lines = globals
        .iter()
        .zip(kept_globals)
        .filter(|(_, kept)| *kept)
        .map(|(line, _)| *line);
    let mut out = String::new();
    for line in rule_lines.chain(global_lines) {
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// The variable global line `line` assigns, if the line matters only where
/// that variable is named. `None` for anything else, and for:
/// - an indented line: it goes on with a recipe after a blank line, a
///   comment or a conditional (`\tX=1 pytest`);
/// - an exported variable, which every recipe has in its environment;
/// - the variables Make itself reads to run recipes.
fn droppable_var(line: &str) -> Option<&str> {
    if line.starts_with([' ', '\t']) || line.starts_with("export ") {
        return None;
    }
    assigned_var(line).filter(|var| !["SHELL", ".SHELLFLAGS", "MAKEFLAGS"].contains(var))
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

/// Generated config with one edit, checked against a model of what the test
/// entry points use. The model never calls the code under test.
#[cfg(test)]
mod property {
    use std::cell::Cell;

    use proptest::{
        prelude::*,
        sample::Index,
        test_runner::{Config, RngSeed, TestRunner},
    };

    use super::*;

    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: env.cases.max(256),
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    /// What the edit touched, according to the model.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Touched {
        /// A part tests use, this many references from an entry point.
        Used(usize),
        Unused,
        Description,
        DependencyOrder,
    }

    /// A config file before and after one edit. An edit of a used part
    /// replaces the text `OLD` with `NEW`.
    #[derive(Clone, Debug)]
    struct Case {
        name: &'static str,
        before: String,
        after: String,
        touched: Touched,
    }

    const OLD: &str = "tokv0";
    const NEW: &str = "tokv1";

    /// Every part has its own token, and the edited one gets [`OLD`] or [`NEW`].
    fn token(part: usize, edited: usize, new: bool) -> String {
        match (part == edited, new) {
            (false, _) => format!("tok{part}"),
            (true, false) => OLD.into(),
            (true, true) => NEW.into(),
        }
    }

    /// How many references each part is from a root (breadth first).
    fn touched(roots: &[usize], edges: &[Vec<usize>], edited: usize) -> Touched {
        let mut depth = vec![None; edges.len()];
        let mut level = roots.to_vec();
        let mut d = 0;
        while !level.is_empty() {
            let mut next = Vec::new();
            for part in level {
                if depth[part].is_none() {
                    depth[part] = Some(d);
                    next.extend(&edges[part]);
                }
            }
            level = next;
            d += 1;
        }
        depth[edited].map_or(Touched::Unused, Touched::Used)
    }

    /// References per part: a syntax and a target. Cycles are allowed.
    type Refs = Vec<Vec<(usize, usize)>>;

    fn refs(parts: usize, syntaxes: usize) -> impl Strategy<Value = Refs> {
        let some = prop::collection::vec((0..syntaxes, 0..parts), 1..3);
        let one = prop_oneof![1 => Just(Vec::new()), 2 => some];
        prop::collection::vec(one, parts)
    }

    const SCRIPTS: [&str; 13] = [
        "test",
        "test:unit",
        "pretest",
        "build",
        "prebuild",
        "postgen",
        "lint:js",
        "lint:css",
        "lint:css:fix",
        "gen",
        "docs",
        "bench",
        "release",
    ];

    #[derive(Clone, Copy, Debug)]
    enum JsonEdit {
        Script(usize),
        Jest,
        Description,
        DependencyOrder,
    }

    fn package_json_case() -> impl Strategy<Value = Case> {
        let n = SCRIPTS.len();
        let edit = prop_oneof![
            14 => (0..n).prop_map(JsonEdit::Script),
            1 => Just(JsonEdit::Jest),
            2 => Just(JsonEdit::Description),
            2 => Just(JsonEdit::DependencyOrder),
        ];
        let present = prop::collection::vec(prop::bool::weighted(0.85), n);
        (refs(n, 6), present, edit).prop_map(move |(refs, mut present, edit)| {
            // Past the scripts: an index no script has.
            let edited = match edit {
                JsonEdit::Script(i) => i,
                _ => n,
            };
            if let Some(p) = present.get_mut(edited) {
                *p = true;
            }
            let find = |name: String| (0..n).filter(move |&i| SCRIPTS[i] == name);
            let lint = |end: &'static str| {
                (0..n)
                    .filter(move |&i| SCRIPTS[i].starts_with("lint:") && SCRIPTS[i].ends_with(end))
            };
            let mut edges: Vec<Vec<usize>> = vec![Vec::new(); n];
            let mut calls = vec![String::new(); n];
            for (i, refs) in refs.iter().enumerate() {
                edges[i].extend(find(format!("pre{}", SCRIPTS[i])));
                edges[i].extend(find(format!("post{}", SCRIPTS[i])));
                for &(syntax, to) in refs {
                    let name = SCRIPTS[to];
                    let call = match syntax {
                        0 => format!("npm run {name}"),
                        1 => format!("yarn {name}"),
                        2 => format!("concurrently \"npm:{name}\""),
                        3 => "run-s lint:*".into(),
                        4 => "run-s lint:**".into(),
                        _ => "run-p lint:*:fix".into(),
                    };
                    calls[i].push_str(&format!(" && {call}"));
                    match syntax {
                        0..=2 => edges[i].push(to),
                        // `*` stops at a `:` for npm-run-all, but not here:
                        // too much text only selects more tests.
                        3 | 4 => edges[i].extend(lint("")),
                        _ => edges[i].extend(lint(":fix")),
                    }
                }
            }
            for list in &mut edges {
                list.retain(|&to| present[to]);
            }
            let roots: Vec<usize> = (0..3).filter(|&i| present[i]).collect();
            let touched = match edit {
                JsonEdit::Script(i) => touched(&roots, &edges, i),
                JsonEdit::Jest => Touched::Used(0),
                JsonEdit::Description => Touched::Description,
                JsonEdit::DependencyOrder => Touched::DependencyOrder,
            };
            // By hand, since the order of keys matters here.
            let render = |new: bool| {
                let version = if new { NEW } else { OLD };
                let or = |on: bool| if on { version } else { "tok" };
                let scripts: Vec<String> = (0..n)
                    .filter(|&i| present[i])
                    .map(|i| {
                        let body = format!("node {}{}", token(i, edited, new), calls[i]);
                        format!("    {}: {}", Value::from(SCRIPTS[i]), Value::from(body))
                    })
                    .collect();
                let mut deps = [r#""jest": "29""#, r#""docs": "1""#, r#""bench": "2""#];
                if new && matches!(edit, JsonEdit::DependencyOrder) {
                    deps.swap(0, 2);
                }
                format!(
                    "{{\n  \"name\": \"app\",\n  \"description\": \"runs docs {}\",\n  \
                     \"devDependencies\": {{{}}},\n  \"scripts\": {{\n{}\n  }},\n  \
                     \"jest\": {{\"globalSetup\": \"./{}.js\"}}\n}}",
                    or(matches!(edit, JsonEdit::Description)),
                    deps.join(", "),
                    scripts.join(",\n"),
                    or(matches!(edit, JsonEdit::Jest)),
                )
            };
            Case {
                name: "package.json",
                before: render(false),
                after: render(true),
                touched,
            }
        })
    }

    /// Targets, then variables (from [`FIRST_VAR`]).
    const MAKE: [&str; 13] = [
        "test",
        "test-unit",
        "build",
        "gen",
        "docs",
        "bench",
        "release",
        "RUN",
        "DEPS",
        "FLAGS",
        "TOOL",
        "OUT",
        "EXTRA",
    ];
    const FIRST_VAR: usize = 7;

    fn makefile_case() -> impl Strategy<Value = Case> {
        let n = MAKE.len();
        // How a test recipe is broken up, and which variables are exported.
        let gaps = prop::collection::vec(0usize..4, 2);
        let exported = prop::collection::vec(prop::bool::weighted(0.05), n);
        let order = Just((0..n).collect::<Vec<_>>()).prop_shuffle();
        (refs(n, 2), gaps, exported, order, 0..n).prop_map(
            |(refs, gaps, exported, order, edited)| {
                let edges: Vec<Vec<usize>> = refs
                    .iter()
                    .map(|r| r.iter().map(|&(_, to)| to).collect())
                    .collect();
                let mut roots = vec![0, 1];
                roots.extend((FIRST_VAR..MAKE.len()).filter(|&i| exported[i]));
                let block = |i: usize, new: bool| {
                    let (name, tok) = (MAKE[i], token(i, edited, new));
                    let (mut plain, mut calls) = (String::new(), Vec::new());
                    for &(syntax, to) in &refs[i] {
                        let is_var = to >= FIRST_VAR;
                        let (as_dep, as_call) = if is_var {
                            (format!("$({})", MAKE[to]), format!("$({})", MAKE[to]))
                        } else {
                            (MAKE[to].to_string(), format!("$(MAKE) {}", MAKE[to]))
                        };
                        if syntax == 0 {
                            plain.push_str(&format!(" {as_dep}"));
                        } else {
                            calls.push(as_call);
                        }
                    }
                    if i >= FIRST_VAR {
                        let export = if exported[i] { "export " } else { "" };
                        let op = ["=", ":=", "?="][i % 3];
                        return format!("{export}{name} {op} {tok}{plain} {}\n", calls.join(" "));
                    }
                    let gap = match gaps.get(i) {
                        Some(1) => "\n",
                        Some(2) => "# then\n",
                        _ => "",
                    };
                    let calls: String = calls.iter().map(|c| format!("\t{c}\n")).collect();
                    format!("{name}:{plain}\n\techo start\n{gap}{calls}\tX={tok} pytest\n")
                };
                let render = |new: bool| {
                    let blocks: String = order.iter().map(|&i| block(i, new)).collect();
                    format!(".PHONY: test build docs bench\n{blocks}")
                };
                Case {
                    name: "Makefile",
                    before: render(false),
                    after: render(true),
                    touched: touched(&roots, &edges, edited),
                }
            },
        )
    }

    /// The first three are always kept; `testenv:coverage` if it names pytest.
    const SECTIONS: [&str; 10] = [
        "testenv",
        "tool:pytest",
        "base",
        "testenv:coverage",
        "metadata",
        "flake8",
        "options.extras_require",
        "coverage:run",
        "isort",
        "bdist_wheel",
    ];

    fn ini_case() -> impl Strategy<Value = Case> {
        let n = SECTIONS.len();
        let comments = prop::collection::vec(0usize..6, n);
        let order = Just((0..n).collect::<Vec<_>>()).prop_shuffle();
        let name = prop::sample::select(vec!["setup.cfg", "tox.ini"]);
        (refs(n, 1), comments, any::<bool>(), order, 0..n, name).prop_map(
            |(refs, comments, runs_pytest, order, edited, name)| {
                let edges: Vec<Vec<usize>> = refs
                    .iter()
                    .map(|r| r.iter().map(|&(_, to)| to).collect())
                    .collect();
                let mut roots = vec![0, 1, 2];
                // A reference to `[tool:pytest]` names pytest too.
                if runs_pytest || edges[3].contains(&1) {
                    roots.push(3);
                }
                let render = |new: bool| {
                    let mut out = String::from("# generated\n");
                    for &i in &order {
                        let comment = match comments[i] {
                            0 => "  # not black",
                            1 => " ; was [mypy]",
                            _ => "",
                        };
                        let tool = match i {
                            3 if runs_pytest => "coverage run -m pytest",
                            _ => "run",
                        };
                        let tok = token(i, edited, new);
                        out.push_str(&format!("[{}]{comment}\ncmd = {tool} {tok}\n", SECTIONS[i]));
                        for &to in &edges[i] {
                            out.push_str(&format!("    {{[{}]cmd}}\n", SECTIONS[to]));
                        }
                    }
                    out
                };
                Case {
                    name,
                    before: render(false),
                    after: render(true),
                    touched: touched(&roots, &edges, edited),
                }
            },
        )
    }

    fn check(case: &Case) -> Result<(), TestCaseError> {
        let before = test_text(case.name, &case.before);
        let after = test_text(case.name, &case.after);
        prop_assert_ne!(&case.before, &case.after);
        if let Touched::Used(_) = case.touched {
            prop_assert!(
                before.contains(OLD),
                "lost:\n{}\nkept:\n{before}",
                case.before
            );
            prop_assert!(after.contains(NEW), "lost:\n{}\nkept:\n{after}", case.after);
            prop_assert_ne!(before, after);
        } else {
            prop_assert_eq!(before, after, "from:\n{}", case.before);
        }
        Ok(())
    }

    #[derive(Clone, Debug)]
    enum Damage {
        Truncate(Index),
        Insert(Index, String),
        Repeat(Index),
    }

    fn damage() -> impl Strategy<Value = Vec<Damage>> {
        let garbage = "[\\[\\]{}:=*$#\"\\\\\t\r\né✓]{1,6}";
        let one = prop_oneof![
            1 => any::<Index>().prop_map(Damage::Truncate),
            3 => (any::<Index>(), garbage).prop_map(|(at, s)| Damage::Insert(at, s)),
            1 => any::<Index>().prop_map(Damage::Repeat),
        ];
        prop::collection::vec(one, 1..5)
    }

    /// A char boundary of `text`, its end included.
    fn boundary(text: &str, at: &Index) -> usize {
        let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        ends.get(at.index(ends.len() + 1))
            .copied()
            .unwrap_or(text.len())
    }

    fn apply(mut text: String, damage: &[Damage]) -> String {
        for d in damage {
            match d {
                Damage::Truncate(at) => text.truncate(boundary(&text, at)),
                Damage::Insert(at, s) => text.insert_str(boundary(&text, at), s),
                Damage::Repeat(at) => {
                    let mut lines: Vec<&str> = text.split('\n').collect();
                    let i = at.index(lines.len());
                    lines.insert(i, lines[i]);
                    text = lines.join("\n");
                }
            }
        }
        text
    }

    const NAMES: [&str; 7] = [
        "package.json",
        "pyproject.toml",
        "setup.cfg",
        "tox.ini",
        "Makefile",
        "justfile",
        "pytest.ini",
    ];

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn package_json_edit_shows_iff_tests_use_it(case in package_json_case()) {
            check(&case)?;
        }

        #[test]
        fn makefile_edit_shows_iff_tests_use_it(case in makefile_case()) {
            check(&case)?;
        }

        #[test]
        fn ini_edit_shows_iff_tests_use_it(case in ini_case()) {
            check(&case)?;
        }

        #[test]
        fn damaged_config_never_panics(
            case in prop_oneof![package_json_case(), makefile_case(), ini_case()],
            damage in damage(),
        ) {
            let text = apply(case.before, &damage);
            for name in NAMES {
                let kept = test_text(name, &text);
                if name != "package.json" {
                    // Whole lines of the input, and nothing else.
                    let bare = |l| str::trim_end_matches(l, '\r');
                    let lines: BTreeSet<&str> = text.lines().map(bare).collect();
                    prop_assert!(kept.lines().all(|l| lines.contains(bare(l))), "{name}:\n{kept}");
                } else if !matches!(serde_json::from_str(&text), Ok(Value::Object(_))) {
                    prop_assert_eq!(&kept, &text);
                }
            }
        }

        #[test]
        fn unreadable_package_json_is_kept_whole(case in package_json_case(), cut in any::<Index>()) {
            // No proper prefix of an object is JSON.
            let text = &case.before[..cut.index(case.before.len())];
            prop_assert_eq!(test_text("package.json", text), text);
            for text in ["", "[]", "1", "null", "\"docs\""] {
                prop_assert_eq!(test_text("package.json", text), text);
            }
        }
    }

    /// The generators make every kind of edit, so the properties above can't
    /// pass without testing anything.
    #[test]
    fn generators_reach_every_kind_of_edit() {
        fn count(format: &str, strategy: impl Strategy<Value = Case>, metadata: bool) {
            let config = config();
            let least = config.cases / 20;
            let [used, deep, unused, description, order] = [const { Cell::new(0) }; 5];
            let add = |c: &Cell<u32>| c.set(c.get() + 1);
            TestRunner::new(config)
                .run(&strategy, |case| {
                    match case.touched {
                        Touched::Used(depth) => {
                            add(&used);
                            if depth >= 2 {
                                add(&deep);
                            }
                        }
                        Touched::Unused => add(&unused),
                        Touched::Description => add(&description),
                        Touched::DependencyOrder => add(&order),
                    }
                    Ok(())
                })
                .unwrap();
            let mut counts = vec![("used", used), ("deep", deep), ("unused", unused)];
            if metadata {
                counts.extend([("description", description), ("order", order)]);
            }
            println!("{format}: {counts:?}");
            for (kind, n) in counts {
                assert!(
                    n.get() >= least,
                    "{format}: {} {kind} edits < {least}",
                    n.get()
                );
            }
        }
        count("package.json", package_json_case(), true);
        count("Makefile", makefile_case(), false);
        count("ini", ini_case(), false);
    }

    /// Shrunk from failures of the properties above, or found by reading:
    /// `(file, text, what must be kept, what must not)`.
    #[test]
    fn regressions() {
        for (name, text, want, gone) in [
            // Targets a variable names, in a recipe or as a prerequisite.
            ("Makefile", "RUN = $(MAKE) build\ntest:\n\t$(RUN)\nbuild:\n\tkept\n", "kept", "-"),
            ("Makefile", "DEPS = build\ntest: $(DEPS)\nbuild:\n\tkept\n", "kept", "-"),
            // A recipe goes on after a blank line, a comment or a conditional.
            ("Makefile", "test:\n\techo\n\n\tX=kept pytest\n", "kept", "-"),
            ("Makefile", "test:\n\techo\n# c\n\tX=kept pytest\n", "kept", "-"),
            ("Makefile", "test:\nifdef CI\n\tX=kept pytest\nendif\n", "kept", "-"),
            ("Makefile", "test:\n\n\tmake build\nbuild:\n\tkept\n", "kept", "-"),
            // Variables every recipe gets.
            ("Makefile", "export OPTS = kept\ntest:\n\tpytest\n", "kept", "-"),
            ("Makefile", "SHELL := kept\ntest:\n\tpytest\n", "kept", "-"),
            ("Makefile", ".SHELLFLAGS = kept\ntest:\n\tpytest\n", "kept", "-"),
            ("Makefile", "MAKEFLAGS += kept\ntest:\n\tpytest\n", "kept", "-"),
            // A comment reaches no target.
            ("Makefile", "# docs\ntest:\n\tkept\ndocs:\n\tgone\n", "kept", "gone"),
            // Script globs, and concurrently's `npm:` prefix.
            ("package.json", r#"{"scripts":{"test":"run-s b:**","b:x:y":"kept","c":"gone"}}"#, "kept", "gone"),
            ("package.json", r#"{"scripts":{"test":"run-s b:*:js","b:x:js":"kept","b:x:ts":"gone"}}"#, "kept", "gone"),
            ("package.json", r#"{"scripts":{"test":"run-s b:**:js","b:js":"kept"}}"#, "kept", "-"),
            ("package.json", r#"{"scripts":{"test":"conc 'npm:b'","b":"kept","c":"gone"}}"#, "kept", "gone"),
            ("package.json", r#"{"scripts":{"test":"conc yarn:b:*","b:x":"kept","c":"gone"}}"#, "kept", "gone"),
            ("package.json", r#"{"scripts":{"test":"kept **/*.test.js","docs":"gone"}}"#, "kept", "gone"),
            ("package.json", r#"{"scripts":{"test":"kept **/*","docs":"gone"}}"#, "kept", "gone"),
            // A comment doesn't make a section a linter's.
            ("setup.cfg", "[tool:pytest] # not black\naddopts = kept\n", "kept", "-"),
            ("tox.ini", "[testenv] ; no ruff\ncommands = kept\n", "kept", "-"),
            ("tox.ini", "[flake8] ; tests\nx = gone\n[testenv]\nx = kept\n", "kept", "gone"),
            // An array line is no header.
            (
                "pyproject.toml",
                "[tool.tox.env_run_base]\ncommands = [\n  [\"coverage\", \"run\"],\n  [\"kept\"],\n]\n",
                "kept",
                "-",
            ),
            // A linter-named environment that runs tests.
            ("tox.ini", "[testenv:coverage]\ncommands = coverage run -m pytest kept\n", "kept", "-"),
            ("tox.ini", "[testenv:mypy]\ncommands = mypy gone\n[pytest]\nx = kept\n", "kept", "gone"),
            ("pyproject.toml", "[tool.tox.env.coverage]\ncommands = 'python -m unittest kept'\n", "kept", "-"),
            // A section that a kept one refers to, directly or not.
            ("tox.ini", "[testenv]\nx = {[flake8]x}\n[flake8]\nx = kept\n[isort]\nx = gone\n", "kept", "gone"),
            ("tox.ini", "[metadata]\nx = kept\n[flake8]\nx = {[metadata]x}\n[testenv]\nx = {[flake8]x}\n", "kept", "-"),
        ] {
            let kept = test_text(name, text);
            assert!(kept.contains(want), "{name} {text}\nkept: {kept}");
            assert!(!kept.contains(gone) || gone == "-", "{name} {text}\nkept: {kept}");
        }
    }
}
