//! A Go local left unused because each side removed a different one of its
//! last uses (bead yonk-43im0). Git merges it clean; Go rejects it.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{merge_files, parse::parse_entities, Language, MergeOptions, MergeOutcome};

/// The bead's case.
const BASE: &str = "package a

func One(k int) int {
	v := k * 2
	if k > 1 {
		println(v)
	}

	for i := 0; i < k; i++ {
		println(i)
	}

	println(v)
	return k
}
";

/// Lines that keep the two edits apart.
const PAD: &str = "\tpad(1)\n\tpad(2)\n\tpad(3)\n\tpad(4)\n";

/// `One` with `decl`, then `a` and `b`, each a line, apart.
fn one(decl: &str, a: &str, b: &str) -> String {
    format!("package a\n\nfunc One(k int) {{\n{decl}\n{PAD}\t{a}\n{PAD}\t{b}\n{PAD}}}\n")
}

/// Base and both sides, where one side changes `a` and the other `b`.
fn sides(decl: &str, a: (&str, &str), b: (&str, &str)) -> [String; 3] {
    [
        one(decl, a.0, b.0),
        one(decl, a.1, b.0),
        one(decl, a.0, b.1),
    ]
}

/// Base and both sides, each side with one text of `base` replaced.
fn edits(base: &str, a: (&str, &str), b: (&str, &str)) -> [String; 3] {
    let replace = |(old, new): (&str, &str)| {
        assert_eq!(base.matches(old).count(), 1, "{old:?} in\n{base}");
        base.replace(old, new)
    };
    [base.to_string(), replace(a), replace(b)]
}

/// `println(v)` against `println(1)`, the change most cases make on each side.
const DROP: (&str, &str) = ("println(v)", "println(1)");

fn bead() -> [String; 3] {
    edits(
        BASE,
        ("\t\tprintln(v)\n", "\t\tprintln(1)\n"),
        ("\n\tprintln(v)\n", "\n\tprintln(2)\n"),
    )
}

/// Git's merged text, which must be clean.
fn git(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    let m = merge_lines(base, ours, theirs, &Labels::default());
    assert!(m.is_clean(), "{name}: conflicts\n{}", m.text);
    m.text
}

/// Every finding that fails `yonk check`, in each side order. All versions
/// must parse if `parses`.
fn findings(name: &str, versions: &[String; 3], parses: bool) -> [Vec<Finding>; 2] {
    findings_at("a/a.go", name, versions, None, parses)
}

/// [`findings`] of the file `path`, merged by hand to `by_hand` if given.
fn findings_at(
    path: &str,
    name: &str,
    [base, a, b]: &[String; 3],
    by_hand: Option<&str>,
    parses: bool,
) -> [Vec<Finding>; 2] {
    [(a, b), (b, a)].map(|(ours, theirs)| {
        let merged = &by_hand.map_or_else(|| git(name, base, ours, theirs), str::to_string);
        let ok = [base, ours, theirs, merged]
            .iter()
            .all(|src| parse_entities(Language::Go, src).is_ok());
        assert_eq!(ok, parses, "{name}: parses\n{merged}");
        let versions = FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        };
        let mut all = check_merge(&[versions]);
        all.retain(|f| f.kind != FindingKind::BothEdited);
        all
    })
}

fn finding(name: &str, function: &str) -> Finding {
    Finding {
        path: Some("a/a.go".to_string()),
        kind: FindingKind::BrokenReference,
        symbol: name.to_string(),
        side: None,
        message: format!(
            "each side removed a use of `{name}` in `{function}`; it is declared and not used, \
             which Go rejects"
        ),
    }
}

fn found(name: &str, versions: &[String; 3], function: &str, symbols: &[&str]) {
    let want: Vec<Finding> = symbols.iter().map(|s| finding(s, function)).collect();
    for got in findings(name, versions, true) {
        assert_eq!(got, want, "{name}");
    }
}

fn quiet(name: &str, versions: &[String; 3]) {
    found(name, versions, "", &[]);
}

#[test]
fn the_beads_case_is_reported_once() {
    found("bead", &bead(), "One", &["v"]);
}

/// The finding makes no conflict git doesn't have: `yonk check` reports it.
#[test]
fn merge_stays_as_clean_as_git() {
    let [base, a, b] = bead();
    for (ours, theirs) in [(&a, &b), (&b, &a)] {
        let path = Path::new("a/a.go");
        let merged = merge_files(path, &base, ours, theirs, &MergeOptions::default()).unwrap();
        let git = git("bead", &base, ours, theirs);
        assert_eq!(merged, MergeOutcome::Clean(git));
    }
}

#[test]
fn every_kind_of_local_is_reported() {
    for (name, decl) in [
        ("var", "\tvar v = k"),
        ("typed var", "\tvar v int"),
        ("var group", "\tvar (\n\t\tv = k\n\t)"),
        ("one of two", "\tv, w := two()\n\tprintln(w)"),
        ("still assigned", "\tv := k\n\tv = 1"),
        (
            "assigned with another",
            "\tv := k\n\tw := 0\n\tv, w = 1, 2\n\tprintln(w)",
        ),
        ("assigned in a closure", "\tv := k\n\tfunc() { v = 1 }()"),
        (
            "an inner one is used",
            "\tv := k\n\tif v := 1; v > 0 {\n\t\tprintln(v)\n\t}",
        ),
        (
            "one of an else if is used",
            "\tv := k\n\tif k > 1 {\n\t\tpad(5)\n\t} else if v := 1; v > 0 {\n\t\tprintln(v)\n\t}",
        ),
        (
            "a parameter of a closure is used",
            "\tv := k\n\tfunc(v int) { println(v) }(1)",
        ),
        ("a field and a label", "\tv := k\n\tx.v = y.v\nv:\n\tpad(5)"),
        ("a comment", "\tv := k // not v\n"),
    ] {
        found(name, &sides(decl, DROP, DROP), "One", &["v"]);
    }
}

#[test]
fn locals_of_inner_scopes_are_reported() {
    let body = format!("{PAD}\tprintln(v)\n{PAD}\tprintln(v, 0)\n{PAD}");
    for (name, open, close) in [
        ("range", "\tfor _, v := range xs {", "\t}"),
        (
            "type switch",
            "\tswitch v := x.(type) {\n\tcase int:",
            "\t}",
        ),
        ("closure", "\tfunc() {\n\tv := k", "\t}()"),
        ("if", "\tif v := k; k > 1 {", "\t}"),
        ("receive", "\tselect {\n\tcase v := <-c:", "\t}"),
        ("case", "\tswitch k {\n\tcase 1:\n\tv := k", "\t}"),
    ] {
        let base = format!("package a\n\nfunc (s *S) One(k int) {{\n{open}\n{body}{close}\n}}\n");
        let versions = edits(
            &base,
            ("println(v)", "println(1)"),
            ("println(v, 0)", "println(2, 0)"),
        );
        found(name, &versions, "S.One", &["v"]);
    }
}

/// A type switch in `One` with `clause` as its first line, `rest` as its body
/// after the two uses of `err`, and `tail` after that.
fn type_switch(head: &str, clause: &str, rest: &str, tail: &str) -> [String; 3] {
    let base = format!(
        "package a\n\nfunc One(x any) error {{\n\tswitch {head} {{\n\t{clause}\n\
         \t\tprintln(err)\n{PAD}\t\tprintln(err, 0)\n{PAD}{rest}\t}}\n{tail}\treturn nil\n}}\n"
    );
    edits(
        &base,
        ("println(err)", "println(1)"),
        ("println(err, 0)", "println(2, 0)"),
    )
}

/// Go declares the alias in each clause's own scope, so this `:=` assigns to it.
#[test]
fn a_type_switch_alias_set_by_short_declaration_in_its_clause_is_quiet() {
    let rest = "\t\tn, err := next()\n\t\tprintln(n)\n\t\treturn err\n";
    for clause in ["case error:", "default:"] {
        quiet(clause, &type_switch("err := x.(type)", clause, rest, ""));
        // The one use left is in another clause.
        for other in ["case error, nil:", "default:"] {
            if clause != other {
                let rest = format!("\t{other}\n{rest}");
                let versions = type_switch("err := x.(type)", clause, &rest, "");
                quiet(&format!("{clause} then {other}"), &versions);
            }
        }
    }
}

#[test]
fn an_unused_type_switch_alias_is_reported() {
    let nested = "\t\tif x != nil {\n\t\t\tn, err := next()\n\t\t\tprintln(n)\n\
                  \t\t\treturn err\n\t\t}\n";
    for clause in ["case error:", "default:"] {
        for (name, head, rest) in [
            ("shadowed in a nested block", "err := x.(type)", nested),
            (
                "only assigned to",
                "err := x.(type)",
                "\t\tn, err := next()\n\t\tprintln(n)\n",
            ),
            (
                "the initializer has the name too",
                "err := next(); err := err.(type)",
                "",
            ),
        ] {
            let versions = type_switch(head, clause, rest, "");
            found(&format!("{clause} {name}"), &versions, "One", &["err"]);
        }
    }
    // The alias ends with the switch.
    let tail = "\tn, err := next()\n\tprintln(n, err)\n";
    let versions = type_switch("err := x.(type)", "case error:", "", tail);
    found("another after the switch", &versions, "One", &["err"]);
}

#[test]
fn two_locals_are_two_findings() {
    let versions = sides(
        "\tw := 1\n\tv := 2",
        ("println(v, w)", "println(1)"),
        ("println(w, v)", "println(2)"),
    );
    found("two", &versions, "One", &["v", "w"]); // sorted by name
}

#[test]
fn blank_is_quiet() {
    let versions = sides("\t_ = k", ("_ = f(1)", "f(1)"), ("_ = f(2)", "f(2)"));
    quiet("blank", &versions);
}

#[test]
fn parameters_and_results_are_quiet() {
    for (name, signature, first) in [
        ("parameter", "func One(v int)", ""),
        ("variadic", "func One(v ...int)", ""),
        ("receiver", "func (v *T) One()", ""),
        ("named result", "func One() (v int)", ""),
        (
            "result set by :=",
            "func One() (v error)",
            "\ta, v := g()\n\tprintln(a)\n",
        ),
        (
            "result of a closure set by :=",
            "func Two()",
            "\tfunc() (v error) {\n\ta, v := g()\n\tprintln(a)\n",
        ),
    ] {
        let close = if name.contains("closure") {
            "\t}()\n"
        } else {
            ""
        };
        let base = format!(
            "package a\n\n{signature} {{\n{first}{PAD}\tprintln(v)\n{PAD}\tprintln(v, 0)\n{PAD}\
             \tpanic(1)\n{close}}}\n"
        );
        let versions = edits(
            &base,
            ("println(v)", "println(1)"),
            ("println(v, 0)", "println(2, 0)"),
        );
        quiet(name, &versions);
    }
}

#[test]
fn a_variable_only_assigned_to_in_base_is_quiet() {
    let versions = sides("\tv := k", ("v = 1", "pad(5)"), ("v = 2", "pad(6)"));
    quiet("only assigned", &versions);
}

#[test]
fn a_use_in_a_closure_counts() {
    let decl = "\tv := k\n\tdefer func() { func() { println(v) }() }()";
    quiet("closure", &sides(decl, DROP, DROP));
}

#[test]
fn what_may_be_a_use_is_quiet() {
    for (name, rest) in [
        ("increment", "v++"),
        ("add", "v += 1"),
        ("key", "sink(T{v: 1})"),
        ("generic call or index", "m[v](k)"),
        ("field", "v.f = 1"),
        ("element", "v[0] = 1"),
        ("pointer", "*v = 1"),
        ("parenthesized", "(v) = 1"),
        ("range without :=", "for v = range xs {\n\t}"),
        ("receive without :=", "select {\n\tcase v = <-c:\n\t}"),
        ("array length", "var a [len(v)]int\n\tprintln(a)"),
        ("conversion", "sink((*v)(k))"),
    ] {
        let decl = format!("\tv := k\n\t{rest}");
        quiet(name, &sides(&decl, DROP, DROP));
    }
}

#[test]
fn constants_and_types_are_quiet() {
    quiet("constant", &sides("\tconst v = 1", DROP, DROP));
    let used = |n| (format!("sink(v{{{n}}})"), format!("sink({n})"));
    let (a, b) = (used(1), used(2));
    let versions = sides("\ttype v struct{ n int }", (&a.0, &a.1), (&b.0, &b.1));
    quiet("type", &versions);
}

#[test]
fn a_use_added_elsewhere_is_quiet() {
    let [base, a, b] = sides("\tv := k", DROP, DROP);
    // One side moves its use to the top instead of dropping it.
    let a = a.replace("\tv := k\n", "\tv := k\n\tprintln(v, 7)\n");
    quiet("moved", &[base, a, b]);
}

#[test]
fn one_side_alone_is_quiet() {
    let [base, a, b] = sides("\tv := k", DROP, DROP);
    let both = one("\tv := k", DROP.1, DROP.1);
    let elsewhere = base.replace("\tv := k\n", "\tv := k + 1\n");
    quiet("one drops both", &[base.clone(), both.clone(), base.clone()]);
    quiet(
        "one drops both, one edits elsewhere",
        &[base.clone(), both.clone(), elsewhere.clone()],
    );
    quiet("one drops both, one a use", &[base.clone(), both, b]);
    quiet("one drops one", &[base, a, elsewhere]);
}

#[test]
fn what_was_unused_before_is_quiet() {
    // Another `v`, unused in every version.
    let decl = "\tif k > 1 {\n\t\tv := 1\n\t}\n\tv := k";
    quiet("base", &sides(decl, DROP, DROP));
    // One side adds that one.
    let [base, a, b] = sides("\tv := k", DROP, DROP);
    let a = a.replace("\tv := k\n", "\tif k > 1 {\n\t\tv := 1\n\t}\n\tv := k\n");
    quiet("one side", &[base, a, b]);
}

#[test]
fn edits_in_two_functions_are_quiet() {
    let function = |name: &str| {
        format!("func {name}(k int) {{\n\tv := k\n{PAD}\tprintln(v, \"{name}\")\n\tsink(v)\n}}\n")
    };
    let base = format!("package a\n\n{}\n{}", function("One"), function("Two"));
    let versions = edits(
        &base,
        ("println(v, \"One\")", "println(1)"),
        ("println(v, \"Two\")", "println(1)"),
    );
    quiet("two functions", &versions);
}

#[test]
fn a_file_that_does_not_parse_is_quiet() {
    let versions = bead().map(|src| format!("{src}\nfunc Broken( {{\n"));
    for got in findings("syntax error", &versions, false) {
        assert_eq!(got, []);
    }
}

#[test]
fn a_use_commented_out_is_reported() {
    let versions = sides("\tv := k", ("println(v)", "// println(v)"), DROP);
    found("commented out", &versions, "One", &["v"]);
}

#[test]
fn files_the_go_command_ignores_are_quiet() {
    for path in ["a/testdata/a.go", "_old/a.go", "a/_a.go"] {
        for got in findings_at(path, path, &bead(), None, true) {
            assert_eq!(got, [], "{path}");
        }
    }
    let path = "a/a_test.go";
    for got in findings_at(path, path, &bead(), None, true) {
        let want = Finding {
            path: Some(path.to_string()),
            ..finding("v", "One")
        };
        assert_eq!(got, [want]);
    }
}

/// Neither side removed the third use: whoever resolved the merge did.
#[test]
fn a_use_only_a_resolution_by_hand_removed_is_quiet() {
    let versions = sides("\tv := k\n\tprintln(v, 3)", DROP, DROP);
    let merged = one("\tv := k\n\tprintln(3)", DROP.1, DROP.1);
    for got in findings_at("a/a.go", "by hand", &versions, Some(&merged), true) {
        assert_eq!(got, []);
    }
    // The same merge by hand is reported when the sides explain it.
    let versions = sides("\tv := k", DROP, DROP);
    let merged = one("\tv := k", DROP.1, DROP.1);
    for got in findings_at("a/a.go", "explained", &versions, Some(&merged), true) {
        assert_eq!(got, [finding("v", "One")]);
    }
}
