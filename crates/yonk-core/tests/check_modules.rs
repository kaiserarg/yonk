//! Every file in `src/checks/` is declared in `checks/mod.rs`, and every one
//! with a `run(files, opaque, out)` function is called in `run` there, or in a
//! `run_*` helper that `run` calls: a check that isn't would never report
//! anything, and nothing else would say so.

/// What is missing in `mod_rs` for `files`, given as (module name, source).
fn problems(mod_rs: &str, files: &[(String, String)]) -> Vec<String> {
    let Some(run) = fn_body(mod_rs, "run") else {
        return vec!["mod.rs has no `fn run(`".to_string()];
    };
    // `run` may group its checks into helpers, such as `run_go`.
    let helpers = run.lines().filter_map(|l| {
        let (name, _) = l.trim().split_once('(')?;
        name.starts_with("run_").then(|| fn_body(mod_rs, name))?
    });
    let bodies: Vec<&str> = std::iter::once(run).chain(helpers).collect();
    let called = |call: &str| {
        let mut lines = bodies.iter().flat_map(|b| b.lines());
        lines.any(|l| l.trim().starts_with(call))
    };
    let mut out = Vec::new();
    for (name, source) in files {
        let declaration = format!("mod {name};");
        if !mod_rs.lines().any(|l| without_pub(l) == declaration) {
            out.push(format!("{name}.rs is not declared: add `{declaration}`"));
        }
        let call = format!("{name}::run(");
        if is_check(source) && !called(&call) {
            out.push(format!("`{call}files, opaque, &mut out)` is not in `run`"));
        }
    }
    out
}

/// The top-level function `name`, from its parameters to the brace that closes it.
fn fn_body<'a>(mod_rs: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = mod_rs.split_once(&format!("\nfn {name}("))?;
    rest.split_once("\n}").map(|(body, _)| body)
}

fn without_pub(line: &str) -> &str {
    let line = line.trim();
    ["pub ", "pub(crate) ", "pub(super) "]
        .iter()
        .find_map(|p| line.strip_prefix(p))
        .unwrap_or(line)
}

/// Whether `source` has a `run` that takes `opaque` and `out`, on one line or
/// several. Modules with another signature are called in their own way.
fn is_check(source: &str) -> bool {
    let start = "pub(super) fn run(";
    let at = if source.starts_with(start) {
        Some(0)
    } else {
        source.find(&format!("\n{start}"))
    };
    let signature = at.and_then(|at| source[at..].split('{').next());
    signature
        .is_some_and(|s| s.contains("opaque: &[&str]") && s.contains("out: &mut Vec<Finding>"))
}

#[test]
fn every_check_is_declared_and_called() {
    let root = std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo test sets it");
    let dir = std::path::Path::new(&root).join("src/checks");
    let read = |path: &std::path::Path| {
        std::fs::read_to_string(path)
            .unwrap()
            .replace("\r\n", "\n")
    };
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        match name.strip_suffix(".rs") {
            Some(stem) if stem != "mod" => files.push((stem.to_string(), read(&path))),
            _ => {}
        }
    }
    files.sort();
    assert!(!files.is_empty(), "no checks in {}", dir.display());
    let found = problems(&read(&dir.join("mod.rs")), &files);
    assert!(
        found.is_empty(),
        "in checks/mod.rs:\n{}",
        found.join("\n")
    );
}

#[test]
fn a_missing_line_is_a_problem() {
    const CHECK: &str = "//! A check.\n\npub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {}\n";
    const LONG: &str = "pub(super) fn run(\n    files: &[FileAnalysis],\n    opaque: &[&str],\n    modules: &Modules,\n    out: &mut Vec<Finding>,\n) {\n}\n";
    const NO_OPAQUE: &str =
        "\npub(super) fn run(files: &[FileAnalysis], out: &mut Vec<Finding>) {}\n";
    const NO_RUN: &str = "pub fn other(opaque: &[&str], out: &mut Vec<Finding>) {}\n";
    const CALLED: &str = "\nfn run(files: F) {\n    a::run(files, opaque, &mut out);\n}\n";
    const EMPTY: &str = "\nfn run(files: F) {\n    out.sort();\n}\n";
    let undeclared = "a.rs is not declared";
    let uncalled = "`a::run(files, opaque, &mut out)` is not in `run`";
    // (case, declarations, the rest of mod.rs, source of `a.rs`, problem)
    let cases = [
        ("all correct", "mod a;", CALLED, CHECK, None),
        ("pub(crate)", "pub(crate) mod a;", CALLED, CHECK, None),
        ("not declared", "mod b;", CALLED, CHECK, Some(undeclared)),
        ("longer name", "mod a_go;", CALLED, CHECK, Some(undeclared)),
        ("in a comment", "// mod a;", CALLED, CHECK, Some(undeclared)),
        ("not called", "mod a;", EMPTY, CHECK, Some(uncalled)),
        (
            "call commented out",
            "mod a;",
            "\nfn run(files: F) {\n    // a::run(files, opaque, &mut out);\n}\n",
            CHECK,
            Some(uncalled),
        ),
        (
            "called in another function",
            "mod a;",
            "\nfn run(files: F) {\n}\n\nfn other() {\n    a::run(files, opaque, &mut out);\n}\n",
            CHECK,
            Some(uncalled),
        ),
        (
            "called in a helper of run",
            "mod a;",
            "\nfn run(files: F) {\n    run_go(files, opaque, &mut out);\n}\n\nfn run_go(files: F) {\n    a::run(files, opaque, out);\n}\n",
            CHECK,
            None,
        ),
        (
            "called in a helper that run never calls",
            "mod a;",
            "\nfn run(files: F) {\n    // run_go(files, opaque, &mut out);\n}\n\nfn run_go(files: F) {\n    a::run(files, opaque, out);\n}\n",
            CHECK,
            Some(uncalled),
        ),
        (
            "call commented out in a helper",
            "mod a;",
            "\nfn run(files: F) {\n    run_go(files, opaque, &mut out);\n}\n\nfn run_go(files: F) {\n    // a::run(files, opaque, out);\n}\n",
            CHECK,
            Some(uncalled),
        ),
        ("long signature", "mod a;", EMPTY, LONG, Some(uncalled)),
        ("run without opaque", "mod a;", EMPTY, NO_OPAQUE, None),
        ("no run", "pub mod a;", EMPTY, NO_RUN, None),
        ("no run in mod.rs", "mod a;", "", CHECK, Some("no `fn run(`")),
    ];
    for (case, declarations, rest, source, expected) in cases {
        let mod_rs = format!("{declarations}\n{rest}");
        let found = problems(&mod_rs, &[("a".to_string(), source.to_string())]);
        match expected {
            None => assert!(found.is_empty(), "{case}: {found:?}"),
            Some(text) => assert!(
                found.len() == 1 && found[0].contains(text),
                "{case}: {found:?}"
            ),
        }
    }
}
