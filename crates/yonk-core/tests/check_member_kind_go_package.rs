//! A Go field one side turns into a method, or a variable into a function,
//! and a use written for the old form that the other side adds in another
//! package (bead yonk-1lp83.141).
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that converts the
/// field or variable and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    shape: String,
    user: String,
}

fn file(path: &'static str, base: &str, shape: &str, user: &str) -> File {
    File {
        path,
        base: base.to_string(),
        shape: shape.to_string(),
        user: user.to_string(),
    }
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

const GO_MOD: &str = "module m\n\ngo 1.21\n";
const FIELD: &str = "package a\n\ntype T struct {\n\tRoot string\n}\n";
const METHOD: &str = "package a\n\ntype T struct {\n\troot string\n}\n\n\
                      func (t T) Root() string {\n\treturn t.root\n}\n";
const VAR: &str = "package a\n\nvar Root = \"x\"\n";
const FUNC: &str = "package a\n\nfunc Root() string { return \"x\" }\n";
const FIELD_USE: &str = "func F(t a.T) string {\n\treturn t.Root + \"x\"\n}";
const VAR_USE: &str = "func F() string {\n\treturn a.Root + \"x\"\n}";
const IMPORT: &str = "import \"m/a\"";

fn go_mod() -> File {
    same("go.mod", GO_MOD)
}

/// The changed file at `path`: the field, or the variable.
fn field(path: &'static str) -> File {
    file(path, FIELD, METHOD, FIELD)
}

fn var(path: &'static str) -> File {
    file(path, VAR, FUNC, VAR)
}

/// A file of package `b`, which gains `import` and `body`.
fn user(path: &'static str, import: &str, body: &str) -> File {
    let text = format!("package b\n\n{import}\n\n{body}\n");
    file(path, "package b\n", "package b\n", &text)
}

fn b(body: &str) -> File {
    user("b/b.go", IMPORT, body)
}

const DID_FIELD: &str = "field";
const DID_VAR: &str = "variable";

/// Both conversions: the changed file, what it was, the use and its text.
fn both() -> [(File, &'static str, &'static str, &'static str); 2] {
    [
        (field("a/a.go"), DID_FIELD, FIELD_USE, "t.Root + \"x\""),
        (var("a/a.go"), DID_VAR, VAR_USE, "a.Root + \"x\""),
    ]
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.shape, &f.user);
    assert_eq!(text, merge(&f.user, &f.shape), "{name}");
    text
}

/// Git's merged texts, after checking that every version of a Go file parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        let Some(lang) = Language::from_path(Path::new(f.path)) else {
            continue;
        };
        for src in [&f.base, &f.shape, &f.user, m] {
            let parsed = parse_entities(lang, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    merged
}

/// Every finding, of any kind, when `side` makes the conversion.
fn findings(
    files: &[File],
    merged: &[String],
    side: MergeSide,
    repo: Option<&dyn RepoFiles>,
) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.shape, &f.user),
                MergeSide::Theirs => (&f.user, &f.shape),
            };
            FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// The one finding, in the file `path`. `yonk check` exits 2 for its kind.
fn want(did: &str, side: MergeSide, path: &str, text: &str) -> Finding {
    let (shape, user) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    let new = if did == DID_FIELD { "method" } else { "function" };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::ArityMismatch,
        symbol: "Root".to_string(),
        side: Some(side),
        message: format!(
            "{shape} made the {did} `Root` a {new}, but {user} reads it without a call: `{text}`"
        ),
    }
}

/// Exactly one finding, in both side orders.
fn found(name: &str, files: &[File], did: &str, path: &str, text: &str) {
    let merged = merged_all(name, files);
    for side in SIDES {
        let all = findings(files, &merged, side, None);
        assert_eq!(all, [want(did, side, path, text)], "{name} ({side:?})");
    }
}

/// No finding, of any kind, in either side order.
fn quiet(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in SIDES {
        let all = findings(files, &merged, side, None);
        assert_eq!(all, [], "{name} ({side:?})");
    }
}

/// No finding of this check. For merges that another check may report.
fn not_ours(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in SIDES {
        let all = findings(files, &merged, side, None);
        let ours = |f: &Finding| f.message.contains("reads it without a call");
        assert!(!all.iter().any(ours), "{name} ({side:?}): {all:?}");
    }
}

/// `f` with `edit` made to each version that has text.
fn edited(f: &File, edit: impl Fn(&str) -> String) -> File {
    let one = |s: &String| match s.is_empty() {
        true => String::new(),
        false => edit(s),
    };
    file(f.path, &one(&f.base), &one(&f.shape), &one(&f.user))
}

fn tagged(f: &File) -> File {
    edited(f, |s| format!("//go:build linux\n\n{s}"))
}

// -------------------------------------------------------------- Reported

#[test]
fn the_beads_case_is_reported_once() {
    let text = "package b\n\nimport \"m/a\"\n\nfunc F(t a.T) string {\n\treturn t.Root + \"x\"\n}\n";
    let files = [
        go_mod(),
        field("a/a.go"),
        file("b/b.go", "package b\n", "package b\n", text),
    ];
    found("bead", &files, DID_FIELD, "b/b.go", "t.Root + \"x\"");
    let merged = merged_all("bead", &files);
    assert_eq!(
        findings(&files, &merged, MergeSide::Theirs, None)[0].message,
        "theirs made the field `Root` a method, but ours reads it without a call: \
         `t.Root + \"x\"`"
    );
}

#[test]
fn a_variable_is_reported() {
    let files = [go_mod(), var("a/a.go"), b(VAR_USE)];
    found("variable", &files, DID_VAR, "b/b.go", "a.Root + \"x\"");
}

#[test]
fn every_variable_with_a_written_type_is_reported() {
    for body in [
        "func F(t *a.T) string { return t.Root + \"x\" }",
        "func F() string {\n\tt := a.T{}\n\treturn t.Root + \"x\"\n}",
        "func F() string {\n\tt := &a.T{}\n\treturn t.Root + \"x\"\n}",
        "func F() string {\n\tt := new(a.T)\n\treturn t.Root + \"x\"\n}",
        "func F() string {\n\tvar t a.T\n\treturn t.Root + \"x\"\n}",
        "func F() (t a.T) {\n\t_ = t.Root + \"x\"\n\treturn\n}",
    ] {
        let files = [go_mod(), field("a/a.go"), b(body)];
        found(body, &files, DID_FIELD, "b/b.go", "t.Root + \"x\"");
    }
    // The parameter hides the package only after its type.
    let files = [
        go_mod(),
        field("a/a.go"),
        b("func F(a a.T) string { return a.Root + \"x\" }"),
    ];
    found("named a", &files, DID_FIELD, "b/b.go", "a.Root + \"x\"");
}

#[test]
fn the_import_decides_the_packages_name() {
    for (def, did, body, text) in both() {
        let alias = body.replace("a.", "z.");
        let files = [
            go_mod(),
            def.clone(),
            user("b/b.go", "import z \"m/a\"", &alias),
        ];
        found("alias", &files, did, "b/b.go", &text.replace("a.", "z."));

        let named = edited(&def, |s| s.replace("package a", "package z"));
        let files = [go_mod(), named, b(&alias)];
        found("package z", &files, did, "b/b.go", &text.replace("a.", "z."));

        let sub = [
            same("srv/go.mod", "module example.com/srv // it\n"),
            File { path: "srv/a/a.go", ..def.clone() },
            user("srv/b/b.go", "import \"example.com/srv/a\"", body),
        ];
        found("module below", &sub, did, "srv/b/b.go", text);

        let at_root = [
            same("go.mod", "module example.com/a\n"),
            File { path: "a.go", ..def.clone() },
            user("b/b.go", "import (\n\t\"fmt\"\n\n\t`example.com/a`\n)", body),
        ];
        found("module's own package", &at_root, did, "b/b.go", text);

        let test = format!("package a_test\n\n{IMPORT}\n\n{body}\n");
        let files = [go_mod(), def, file("a/a_test.go", "", "", &test)];
        found("a_test", &files, did, "a/a_test.go", text);
    }
}

/// The repository's unchanged files.
struct Repo(Vec<(&'static str, &'static str)>);

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| self.0.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

#[test]
fn an_unchanged_go_mod_is_read_from_the_repository() {
    for (def, did, body, text) in both() {
        let files = [def, b(body)];
        let merged = merged_all("repo", &files);
        for side in SIDES {
            let found = |repo: Repo| findings(&files, &merged, side, Some(&repo));
            let root = ("go.mod", GO_MOD);
            assert_eq!(found(Repo(vec![root])), [want(did, side, "b/b.go", text)]);
            for nested in ["a/go.mod", "b/go.mod"] {
                assert_eq!(found(Repo(vec![root, (nested, "module m/x\n")])), []);
            }
            assert_eq!(found(Repo(vec![])), []);
        }
    }
}

#[test]
fn each_file_is_reported_and_a_fixed_use_does_not_hide_a_new_one() {
    let (def, did, body, text) = both()[1].clone();
    let c = user("c/c.go", IMPORT, body);
    let files = [go_mod(), def.clone(), b(body), c];
    let merged = merged_all("two", &files);
    for side in SIDES {
        let want = ["b/b.go", "c/c.go"].map(|path| want(did, side, path, text));
        assert_eq!(findings(&files, &merged, side, None), want);
    }
    let old = body.replace("func F", "func Old");
    let base = format!("package b\n\n{IMPORT}\n\n{old}\n\nfunc pad() {{\n\tone()\n}}\n");
    let beside = file(
        "b/b.go",
        &base,
        &base.replace("a.Root", "a.Root()"),
        &format!("{base}\n{body}\n"),
    );
    found("beside", &[go_mod(), def, beside], did, "b/b.go", text);
}

// ----------------------------------------------------------------- Quiet

#[test]
fn a_shadowed_name_is_quiet() {
    let s = "type S struct{ Root string }\n\n";
    for body in [
        "func F(a S) string { return a.Root + \"x\" }",
        "func F() string {\n\ta := S{}\n\treturn a.Root + \"x\"\n}",
        "func F() string {\n\tvar a S\n\treturn a.Root + \"x\"\n}",
        "func F(all []S) {\n\tfor _, a := range all {\n\t\t_ = a.Root + \"x\"\n\t}\n}",
        "func (a S) F() string { return a.Root + \"x\" }",
    ] {
        let body = format!("{s}var _ = a.Root()\n\n{body}");
        not_ours(&body, &[go_mod(), var("a/a.go"), b(&body)]);
    }
    for body in [
        "func F(t a.T) {\n\t{\n\t\tt := S{}\n\t\t_ = t.Root + \"x\"\n\t}\n}",
        "func F(t a.T) {\n\t{\n\t\tt := get()\n\t\t_ = t.Root + \"x\"\n\t}\n}",
        "func F(t a.T) { _ = func(t S) string { return t.Root + \"x\" } }",
        // Go 1.26: `new` of a value.
        "func F(_ a.T, a struct{ T S }) {\n\tt := new(a.T)\n\t_ = t.Root + \"x\"\n}",
    ] {
        let body = format!("{s}{body}");
        not_ours(&body, &[go_mod(), field("a/a.go"), b(&body)]);
    }
}

#[test]
fn a_build_constraint_is_quiet() {
    for (def, _, body, _) in both() {
        let using = b(body);
        quiet("tagged definition", &[go_mod(), tagged(&def), using.clone()]);
        let linux = File { path: "a/a_linux.go", ..def.clone() };
        quiet("definition for linux", &[go_mod(), linux, using.clone()]);
        quiet("tagged use", &[go_mod(), def.clone(), tagged(&using)]);
        let linux = File { path: "b/b_linux.go", ..using.clone() };
        quiet("use for linux", &[go_mod(), def.clone(), linux]);
        for sibling in [
            same("a/c_linux.go", "package a\n"),
            tagged(&same("a/c.go", "package a\n")),
        ] {
            quiet("sibling", &[go_mod(), def.clone(), sibling, using.clone()]);
        }
        let cgo = user("b/b.go", "import \"C\"\nimport \"m/a\"", body);
        quiet("cgo", &[go_mod(), def, cgo]);
    }
}

#[test]
fn a_file_that_cannot_be_read_is_quiet() {
    for (def, _, body, _) in both() {
        let files = [go_mod(), def.clone(), same("a/c.go", "package a\n"), b(body)];
        let texts = merged_all("unparsable", &files);
        for i in [1, 2, 3] {
            let mut texts = texts.clone();
            texts[i].push_str("func (\n");
            for side in SIDES {
                assert_eq!(findings(&files, &texts, side, None), [], "{i} {side:?}");
            }
        }
        // Another file that may have had such a use before the merge.
        let files = [go_mod(), def, b(body), user("c/c.go", IMPORT, body)];
        let mut texts = merged_all("other user", &files);
        texts[3].push_str("func (\n");
        for side in SIDES {
            assert_eq!(findings(&files, &texts, side, None), [], "{side:?}");
        }
    }
}

#[test]
fn an_unsure_import_path_is_quiet() {
    for (def, _, body, _) in both() {
        let using = b(body);
        quiet("no go.mod", &[def.clone(), using.clone()]);
        for import in ["import \"x/a\"", "import \"x/m/a\"", "import \"m/a/a\""] {
            let other = user("b/b.go", import, body);
            quiet(import, &[go_mod(), def.clone(), other]);
        }
        for nested in ["a/go.mod", "b/go.mod"] {
            let nested = same(nested, "module m/x\n");
            quiet("nested", &[go_mod(), nested, def.clone(), using.clone()]);
        }
        for renamed in [
            file("go.mod", GO_MOD, "module n\n\ngo 1.21\n", GO_MOD),
            file("go.mod", GO_MOD, GO_MOD, "module n\n\ngo 1.21\n"),
            file("go.mod", "", "", GO_MOD),
        ] {
            not_ours("module path", &[renamed, def.clone(), using.clone()]);
        }
        for path in ["b/testdata/b.go", "vendor/b/b.go", "_b/b.go", ".b/b.go"] {
            let ignored = File { path, ..using.clone() };
            quiet(path, &[go_mod(), def.clone(), ignored]);
        }
        let bare = body.replace("a.", "");
        let dot = user("b/b.go", "import . \"m/a\"", &bare);
        quiet("dot import", &[go_mod(), def.clone(), dot]);
        let blank = user("b/b.go", "import _ \"m/a\"\nimport \"x/a\"", body);
        quiet("blank import", &[go_mod(), def, blank]);
    }
}

#[test]
fn an_unclear_package_is_quiet() {
    for (def, _, body, _) in both() {
        let other = same("a/c.go", "package c\n\nvar Root = 1\n");
        not_ours("two names", &[go_mod(), def.clone(), other, b(body)]);
        let test = File { path: "a/a_test.go", ..def.clone() };
        not_ours("in a test file", &[go_mod(), test, b(body)]);
        let template = "import \"m/a\"\n{{ a.Root }}\n";
        let template = file("t/t.go.tmpl", "", "", template);
        quiet("template", &[go_mod(), def, template, b(body)]);
    }
    let lower = |f: File| edited(&f, |s| s.replace("T struct", "t struct").replace("(t T)", "(x t)").replace("t.root", "x.root"));
    let using = b("func F(t a.t) string { return t.Root + \"x\" }");
    not_ours("unexported type", &[go_mod(), lower(field("a/a.go")), using]);
}

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    for (def, _, body, _) in both() {
        let using = b(body);
        let one_side = file("b/b.go", &using.base, &using.user, &using.base);
        quiet("one side did both", &[go_mod(), def.clone(), one_side]);
        let converted = file(def.path, &def.base, &def.shape, &def.shape);
        quiet("both converted", &[go_mod(), converted, using.clone()]);
        let left = same("c/c.go", &using.user.replace("package b", "package c"));
        quiet("already broken", &[go_mod(), def.clone(), left, using.clone()]);
        let base = format!("{}\nfunc pad() {{\n\tone()\n}}\n", using.user);
        let fixed = base.replace(".Root", ".Root()");
        let more = format!("{base}\nfunc more() {{}}\n");
        let old = file("b/b.go", &base, &fixed, &more);
        quiet("no use added", &[go_mod(), def, old]);
    }
}

#[test]
fn a_value_a_function_allows_is_quiet() {
    for (def, name) in [(field("a/a.go"), "t.Root"), (var("a/a.go"), "a.Root")] {
        for text in ["X()", "f(X)", "X == nil", "a.New().Root + \"x\""] {
            let body = format!("func F(t a.T) {{ _ = {} }}", text.replace('X', name));
            not_ours(&body, &[go_mod(), def.clone(), b(&body)]);
        }
    }
}
