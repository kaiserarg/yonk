//! The lines `var (` and `)` of a Go declaration group are not definitions:
//! two groups in one package only clash over the names inside them (bead
//! yonk-1lp83.409). Every case runs in both side orders.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const HEAD: &str = "package a\n";

/// The findings when one side adds `a` to the file `paths[0]` and the other
/// adds `b` to `paths[1]`, for each side order.
fn across(name: &str, paths: [&str; 2], a: &str, b: &str) -> [Vec<Finding>; 2] {
    let (a, b) = (format!("{HEAD}\n{a}"), format!("{HEAD}\n{b}"));
    for text in [&a, &b] {
        let parsed = parse_entities(Language::Go, text);
        assert!(parsed.is_ok(), "{name}: {parsed:?}\n{text}");
    }
    let file = |path, ours, theirs, merged| FileVersions {
        path,
        base: HEAD,
        ours,
        theirs,
        merged,
    };
    [
        check_merge(&[file(paths[0], &a, HEAD, &a), file(paths[1], HEAD, &b, &b)]),
        check_merge(&[file(paths[0], HEAD, &a, &a), file(paths[1], &b, HEAD, &b)]),
    ]
    .map(|found| no_bracket(name, found))
}

const ONE_PACKAGE: [&str; 2] = ["a/a.go", "a/b.go"];

/// The findings when each side adds its text at another place of one file,
/// merged as git does it, for each side order.
fn within(name: &str, a: &str, b: &str) -> [Vec<Finding>; 2] {
    let text = |a: &str, b: &str| {
        format!("{HEAD}\nfunc f() {{\n\tg()\n}}\n{a}\nfunc g() {{\n\tf()\n}}\n{b}\nfunc h() {{\n\tg()\n}}\n")
    };
    let base = text("", "");
    let (a, b) = (text(&format!("\n{a}"), ""), text("", &format!("\n{b}")));
    [(&a, &b), (&b, &a)].map(|(ours, theirs)| {
        let merged = merge_lines(&base, ours, theirs, &Labels::default());
        assert!(merged.is_clean(), "{name}: {}", merged.text);
        for text in [&base, ours, theirs, &merged.text] {
            let parsed = parse_entities(Language::Go, text);
            assert!(parsed.is_ok(), "{name}: {parsed:?}\n{text}");
        }
        let found = check_merge(&[FileVersions {
            path: "a/a.go",
            base: &base,
            ours,
            theirs,
            merged: &merged.text,
        }]);
        no_bracket(name, found)
    })
}

/// No finding, of any kind, is about a group's own lines.
fn no_bracket(name: &str, found: Vec<Finding>) -> Vec<Finding> {
    for f in &found {
        for word in ["var", "const", "type"] {
            for bracket in [format!("{word} ("), format!("{word} )")] {
                let named = f.symbol.contains(&bracket) || f.message.contains(&bracket);
                assert!(!named, "{name}: {f:?}");
            }
        }
    }
    found
}

fn assert_clean(name: &str, orders: [Vec<Finding>; 2]) {
    for found in orders {
        assert!(found.is_empty(), "{name}: {found:?}");
    }
}

fn assert_x1(name: &str, orders: [Vec<Finding>; 2]) {
    for found in orders {
        assert_eq!(found.len(), 1, "{name}: {found:?}");
        assert_eq!(found[0].kind, FindingKind::DuplicateDefinition, "{name}");
        assert_eq!(found[0].symbol, "x1", "{name}");
        assert!(found[0].message.contains("`x1`"), "{name}: {found:?}");
    }
}

/// Groups that declare different names.
const DIFFERENT: [(&str, &str, &str); 7] = [
    ("the bead's example", "var (\n\ty1 = 1\n\ty2 = 2\n)\n", "var (\n\tx1 = 1\n\tx2 = 2\n)\n"),
    ("const", "const (\n\ty1 = iota\n\ty2\n)\n", "const (\n\tx1 = iota\n\tx2\n)\n"),
    ("type", "type (\n\ty1 int\n\ty2 = int\n)\n", "type (\n\tx1 int\n\tx2 struct{ y1 int }\n)\n"),
    ("several names in a spec", "var (\n\ta, b = 1, 2\n)\n", "var (\n\tc, d = 1, 2\n)\n"),
    (
        "doc comments",
        "// Ours.\nvar (\n\t// y1 is one.\n\ty1 = 1 // like x1\n)\n",
        "// Theirs.\nvar (\n\t// x1 is one.\n\tx1 = 1\n)\n",
    ),
    ("blank names", "var (\n\t_ = 1\n)\n", "var (\n\t_ = 2\n)\n"),
    ("blank second names", "var (\n\ty1, _ = 1, 2\n)\n", "var (\n\tx1, _ = 1, 2\n)\n"),
];

/// Groups that both declare `x1`, as a spec's first name or a later one.
const SAME: [(&str, &str, &str); 7] = [
    ("var", "var (\n\ty1 = 1\n\tx1 = 1\n)\n", "var (\n\tx1 = 2\n\tx2 = 2\n)\n"),
    ("const", "const (\n\tx1 = 1\n)\n", "const (\n\tx1 = 2\n)\n"),
    ("type", "type (\n\tx1 int\n)\n", "type (\n\tx1 string\n)\n"),
    ("type alias", "type (\n\tx1 = int\n)\n", "type (\n\tx1 string\n)\n"),
    ("a later name", "var (\n\ta, x1 = 1, 2\n)\n", "var (\n\tx1 = 3\n)\n"),
    ("two later names", "const (\n\ta, x1 = 1, 2\n)\n", "const (\n\tb, x1 = 3, 4\n)\n"),
    (
        "a later name and a function",
        "var (\n\ta, x1 = 1, 2\n)\n",
        "var (\n\tb = 3\n)\n\nfunc x1() {}\n",
    ),
];

#[test]
fn groups_with_different_names_in_two_files_are_clean() {
    for (name, a, b) in DIFFERENT {
        assert_clean(name, across(name, ONE_PACKAGE, a, b));
    }
}

#[test]
fn import_groups_in_two_files_are_clean() {
    let a = "import (\n\t\"fmt\"\n\t\"os\"\n)\n\nfunc y1() { fmt.Println(os.Args) }\n";
    let b = "import (\n\t\"fmt\"\n\t\"io\"\n)\n\nfunc x1() { fmt.Println(io.EOF) }\n";
    assert_clean("import", across("import", ONE_PACKAGE, a, b));
}

#[test]
fn groups_with_different_names_in_one_file_are_clean() {
    for (name, a, b) in DIFFERENT {
        assert_clean(name, within(name, a, b));
    }
}

#[test]
fn a_name_both_groups_declare_in_two_files_is_reported_once() {
    for (name, a, b) in SAME {
        assert_x1(name, across(name, ONE_PACKAGE, a, b));
    }
}

#[test]
fn a_name_both_groups_declare_in_one_file_is_reported_once() {
    for (name, a, b) in SAME {
        assert_x1(name, within(name, a, b));
    }
}

#[test]
fn the_same_names_in_two_directories_are_clean() {
    for (name, a, b) in SAME {
        assert_clean(name, across(name, ["a/a.go", "b/b.go"], a, b));
    }
}
