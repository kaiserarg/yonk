//! A Go function or method whose signature one side changes, and a `var` or a
//! method value (`Use(c.H)`) that the other side adds (bead yonk-1lp83.283).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// function and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changer: String,
    user: String,
}

/// Unchanged lines, so that both sides can edit one file.
const PAD: &str = "\nfunc pad() {\n\tone()\n\ttwo()\n}\n\nfunc one() {}\n\nfunc two() {}\n";

fn file(path: &'static str, base: &str, changer: &str, user: &str) -> File {
    File {
        path,
        base: base.to_string(),
        changer: changer.to_string(),
        user: user.to_string(),
    }
}

/// A file of `package a` with this body in base, on the side that changes the
/// function and on the side that adds the use.
fn versions(path: &'static str, base: &str, changer: &str, user: &str) -> File {
    let text = |body: &str| format!("package a\n\n{body}\n");
    file(path, &text(base), &text(changer), &text(user))
}

/// `a/a.go`, where one side changes `from` to `to`.
fn changed(from: &str, to: &str) -> File {
    versions("a/a.go", from, to, from)
}

/// `a/a.go`, where one side gives the function `H` a second parameter.
fn wider() -> File {
    changed(ONE, TWO)
}

/// `a/a.go`, where one side gives the method `H` of `C` a second parameter.
fn wider_method() -> File {
    changed(METHOD, &METHOD.replace("a int", "a, b int"))
}

/// `a/b.go`, where the other side adds `body`.
fn added(body: &str) -> File {
    versions("a/b.go", "", "", body)
}

/// `a/use.go`, which declares `Use`.
fn takes() -> File {
    same("a/use.go", USE)
}

/// A file of `package a` that neither side changes.
fn same(path: &'static str, body: &str) -> File {
    versions(path, body, body, body)
}

const ONE: &str = "func H(a int) int { return a }";
const TWO: &str = "func H(a, b int) int { return a + b }";
const METHOD: &str = "type C struct{}\n\nfunc (c C) H(a int) int { return a }";
const USE: &str = "func Use(f func(int) int) int { return f(1) }";
const VAR: &str = "var F func(int) int = H";
const PASS: &str = "func U() {\n\tc := C{}\n\tUse(c.H)\n}";

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.changer, &f.user);
    assert_eq!(text, merge(&f.user, &f.changer), "{name}");
    text
}

/// Git's merged texts, after checking that every version of a Go file parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        let Some(lang) = Language::from_path(Path::new(f.path)) else {
            continue;
        };
        for src in [&f.base, &f.changer, &f.user, m] {
            let parsed = parse_entities(lang, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    merged
}

/// Every finding, of any kind, when `side` changes the function.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.changer, &f.user),
                MergeSide::Theirs => (&f.user, &f.changer),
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
    check_merge(&versions)
}

/// The finding when `side` changed `symbol` from the first of `sigs` to the
/// second, and the other side added `shown` to `path`.
fn finding(side: MergeSide, path: &str, symbol: &str, shown: &str, sigs: [&str; 2]) -> Finding {
    let (changer, user) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    let [was, is] = sigs;
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::MissingField,
        symbol: symbol.to_string(),
        side: Some(side),
        message: format!(
            "{changer} changed `{symbol}` from `{was}` to `{is}`, but {user} added `{shown}`, \
             which takes a `{was}`"
        ),
    }
}

const WIDER: [&str; 2] = ["func(int) int", "func(int, int) int"];

/// Exactly these findings on `symbol` in `path`, in both side orders: one for
/// each text in `shown`.
fn found(name: &str, files: &[File], path: &str, symbol: &str, shown: &[&str]) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let want: Vec<Finding> = shown
            .iter()
            .map(|shown| finding(side, path, symbol, shown, WIDER))
            .collect();
        assert_eq!(findings(files, &merged, side), want, "{name} ({side:?})");
    }
}

/// No finding, of any kind, in either side order.
fn quiet(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(files, &merged, side), [], "{name} ({side:?})");
    }
}

/// The files of a bead case: `b/h.go` and `b/b.go` change.
fn case(h: [&str; 2], b: &str) -> Vec<File> {
    let go_mod = "module m\n\ngo 1.22\n";
    let main = "package main\n\nimport \"m/b\"\n\nfunc main() { b.Z() }\n";
    let old = "package b\n\nfunc Z() int { return 0 }\n";
    vec![
        file("go.mod", go_mod, go_mod, go_mod),
        file("b/h.go", h[0], h[1], h[0]),
        file("b/b.go", old, old, b),
        file("main.go", main, main, main),
    ]
}

#[test]
fn the_beads_var_is_reported_once() {
    let files = case(
        [
            "package b\n\nfunc H(a int) int { return a }\n",
            "package b\n\nfunc H(a int, c int) int { return a + c }\n",
        ],
        "package b\n\nvar F func(int) int = H\n\nfunc Z() int { return F(1) }\n",
    );
    found("go-funcvalue-var", &files, "b/b.go", "H", &[VAR]);
    let all = findings(&files, &merged_all("", &files), MergeSide::Ours);
    assert_eq!(
        all[0].message,
        "ours changed `H` from `func(int) int` to `func(int, int) int`, but theirs added \
         `var F func(int) int = H`, which takes a `func(int) int`"
    );
    // `yonk check` exits 2 for every kind but this one.
    assert_ne!(all[0].kind, FindingKind::BothEdited);
}

#[test]
fn the_beads_method_is_reported_once() {
    let h = "package b\n\ntype C struct{}\n\nfunc (c C) H(a int) int { return a }\n\n\
             func Use(f func(int) int) int { return f(1) }\n";
    let wider = h.replace("(a int) int { return a }", "(a int, d int) int { return a + d }");
    let user = "package b\n\nfunc Z() int {\n\tc := C{}\n\treturn Use(c.H)\n}\n";
    let files = case([h, &wider], user);
    found("go-funcvalue-method", &files, "b/b.go", "C.H", &["Use(c.H)"]);
    let all = findings(&files, &merged_all("", &files), MergeSide::Theirs);
    assert_eq!(
        all[0].message,
        "theirs changed `C.H` from `func(int) int` to `func(int, int) int`, but ours added \
         `Use(c.H)`, which takes a `func(int) int`"
    );
    assert_ne!(all[0].kind, FindingKind::BothEdited);
}

#[test]
fn every_var_with_a_function_type_is_reported() {
    let long = format!("var {} func(int) int = H", "F".repeat(50));
    let cut = format!("var {} ... = H", "F".repeat(50));
    for (body, shown) in [
        ("func U() {\n\tvar f func(int) int = H\n\t_ = f\n}", "var f func(int) int = H"),
        ("var (\n\tn int\n\n\tF func(int) int = H\n)", VAR),
        ("var _ func(int) int = H", "var _ func(int) int = H"),
        ("var F func(a int) (r int) = (H)", "var F func(a int) (r int) = (H)"),
        (
            "func K(a int) int { return a }\n\nvar F, G func(int) int = H, K",
            "var F, G func(int) int = H, K",
        ),
        (&long, &cut),
        // A name is hidden only in its scope.
        ("func f(H int) {}\n\nvar F func(int) int = H", VAR),
    ] {
        found(body, &[wider(), added(body)], "a/b.go", "H", &[shown]);
    }
    let two = "var F func(int) int = H\n\nvar G func(int) int = H";
    let shown = [VAR, "var G func(int) int = H"];
    found("two", &[wider(), added(two)], "a/b.go", "H", &shown);
}

#[test]
fn every_variable_of_a_written_type_is_reported() {
    for body in [
        "func U() {\n\tvar c C\n\tUse(c.H)\n}",
        "func U() {\n\tvar c *C\n\tUse(c.H)\n}",
        "func U() {\n\tvar c, d C\n\tUse(c.H)\n\t_ = d\n}",
        "func U() {\n\tvar c = C{}\n\tUse(c.H)\n}",
        "func U() {\n\tc := &C{}\n\tUse(c.H)\n}",
        "func U() {\n\tn, c := 1, C{}\n\tUse(c.H)\n\t_ = n\n}",
        "func U() {\n\tif c := (C{}); true {\n\t\tUse(c.H)\n\t}\n}",
        "var c C\n\nfunc U() { Use(c.H) }",
        "var (\n\tc = &C{}\n\td int\n)\n\nfunc U() { Use(c.H) }",
        "func U(c C) { Use(c.H) }",
        "func U(b, c *C) { Use(c.H) }",
        "func U() (c C) {\n\tUse(c.H)\n\treturn\n}",
        "func (c C) M() { Use(c.H) }",
        "func (c *C) M() { Use(c.H) }",
        "var _ = func(c C) int { return Use(c.H) }",
        "func U(c C) {\n\tfunc() { Use(c.H) }()\n}",
        // Another `c` in another scope.
        "func f(c int) {}\n\nfunc U(c C) { Use(c.H) }",
        // The outer `c`, as the inner one is not declared yet.
        "func U(c C) {\n\tUse(c.H)\n\t{\n\t\tc := 1\n\t\t_ = c\n\t}\n}",
    ] {
        let files = [wider_method(), takes(), added(body)];
        found(body, &files, "a/b.go", "C.H", &["Use(c.H)"]);
    }
    let body = "func U(c C) {\n\tvar f func(int) int = c.H\n\t_ = f\n}";
    let shown = "var f func(int) int = c.H";
    found(body, &[wider_method(), added(body)], "a/b.go", "C.H", &[shown]);
    let from = METHOD.replace("(c C)", "(c *C)");
    let pointer = changed(&from, &from.replace("a int", "a, b int"));
    let files = [pointer, takes(), added(PASS)];
    found("a pointer receiver", &files, "a/b.go", "C.H", &["Use(c.H)"]);
}

#[test]
fn a_long_call_shows_the_method_value() {
    let decl = "func Use(n int, f func(int) int) {}";
    let sum = format!("1{}", " + 1".repeat(20));
    let body = format!("func U(c C) {{ Use({sum}, c.H) }}");
    let files = [wider_method(), same("a/use.go", decl), added(&body)];
    found("long", &files, "a/b.go", "C.H", &["Use(..., c.H)"]);
}

#[test]
fn a_new_var_is_reported_next_to_one_that_the_changer_fixed() {
    let base = format!("var G func(int) int = H\n{PAD}");
    let fixed = base.replace("func(int) int", "func(int, int) int");
    let user = format!("{base}\n{VAR}");
    let files = [wider(), versions("a/b.go", &base, &fixed, &user)];
    found("fixed G", &files, "a/b.go", "H", &[VAR]);
}

// "Do not flag"

#[test]
fn types_that_may_be_the_same_are_quiet() {
    for (from, to, body) in [
        ("func H(a int) {}", "func H(a N) {}", "var F func(int) = H"),
        ("func H(a N) {}", "func H(a int) {}", "var F func(N) = H"),
        ("func H(a byte) {}", "func H(a uint8) {}", "var F func(byte) = H"),
        ("func H(a any) {}", "func H(a interface{}) {}", "var F func(any) = H"),
        ("func H(a int) {}", "func H(b int) {}", "var F func(int) = H"),
    ] {
        let files = [changed(from, to), same("a/n.go", "type N = int"), added(body)];
        quiet(&format!("{from}\n{to}"), &files);
    }
    let from = "import \"m/pkg\"\n\nvar _ pkg.T\n\nfunc H(a int) {}";
    let to = from.replace("a int", "a pkg.T");
    quiet("pkg.T", &[changed(from, &to), added("var F func(int) = H")]);
    let alias = same("a/d.go", "type D = C");
    let body = "// d is a C.\nfunc U(d D) { Use(d.H) }";
    quiet("an alias of C", &[wider_method(), takes(), alias, added(body)]);
}

#[test]
fn a_local_type_in_the_type_of_a_var_is_quiet() {
    let change = || changed("type T int\n\nfunc H(a T) {}", "type T int\n\nfunc H(a, b T) {}");
    let var = "var f func(T) = H\n\t_ = f";
    let plain = format!("func U() {{\n\t{var}\n}}");
    let files = [change(), added(&plain)];
    let merged = merged_all("no local type", &files);
    assert_eq!(findings(&files, &merged, MergeSide::Ours).len(), 1);
    for body in [
        format!("func U() {{\n\ttype T int\n\t{var}\n}}"),
        format!("func U[T any]() {{\n\t{var}\n}}"),
        format!("type B[K any] struct{{}}\n\nfunc (b B[T]) M() {{\n\t{var}\n}}"),
    ] {
        quiet(&body, &[change(), added(&body)]);
    }
}

#[test]
fn a_variable_whose_type_is_not_clear_is_quiet() {
    let decls = "type D struct{ C }\n\ntype I interface{ H(a int) int }\n\n\
                 func newC() C { return C{} }\n\nfunc two() (C, error) { return C{}, nil }";
    for body in [
        "// A promoted method of C.\nfunc U(d D) { Use(d.H) }",
        "func U(d D) { Use(d.C.H) }",
        "func U() {\n\td := D{C{}}\n\tUse(d.H)\n}",
        "// Not a C.\nfunc U(c I) { Use(c.H) }",
        "// A C.\nfunc U() {\n\tc := newC()\n\tUse(c.H)\n}",
        "func U() {\n\tc := new(C)\n\tUse(c.H)\n}",
        "func U() {\n\tvar c = newC()\n\tUse(c.H)\n}",
        "func U() { Use(C{}.H) }",
        "func U() { Use(newC().H) /* C */ }",
        "// A C.\nfunc U() {\n\tc, err := two()\n\tUse(c.H)\n\t_ = err\n}",
        "func U(c I) {\n\tc, n := C{}, 1\n\tUse(c.H)\n\t_ = n\n}",
        "func U(c C) {\n\t{\n\t\tc := I(c)\n\t\tUse(c.H)\n\t}\n}",
        "func U(c C, all []I) {\n\tfor _, c := range all {\n\t\tUse(c.H)\n\t}\n}",
        "func U(all []C) {\n\tfor _, c := range all {\n\t\tUse(c.H)\n\t}\n}",
        "func U(v any) {\n\tswitch c := v.(type) {\n\tcase C:\n\t\tUse(c.H)\n\t}\n}",
        "func U(c ...C) { Use(c[0].H) }",
        "func U() {\n\ttype C struct{ I }\n\tc := C{}\n\tUse(c.H)\n}",
        "func U[C I](c C) { Use(c.H) }",
        "import c \"m/pkg\"\n\nvar _ C\n\nfunc U() { Use(c.H) }",
    ] {
        quiet(body, &[wider_method(), takes(), same("a/d.go", decls), added(body)]);
    }
    let elsewhere = [wider_method(), takes(), same("a/d.go", "var c C")];
    let body = added("// c is a C.\nfunc U() { Use(c.H) }");
    quiet("declared in another file", &[&elsewhere[..], &[body]].concat());
    let decl = "func Use(f func(C, int) int) {}";
    let files = [wider_method(), same("a/use.go", decl), added("func U() { Use(C.H) }")];
    quiet("a method expression", &files);
}

#[test]
fn a_shadowed_function_is_quiet() {
    for body in [
        "func U(H func(int) int) {\n\tvar f func(int) int = H\n\t_ = f\n}",
        "func U() {\n\tH := func(a int) int { return a }\n\tvar f func(int) int = H\n\t_ = f\n}",
    ] {
        quiet(body, &[wider(), added(body)]);
    }
    let body = "func U(c C, Use func(any)) { Use(c.H) }";
    quiet(body, &[wider_method(), takes(), added(body)]);
}

#[test]
fn a_generic_function_or_type_is_quiet() {
    let to = "func H[T any](a T) T { return a }";
    quiet("H made generic", &[changed(ONE, to), added(VAR)]);
    let decl = same("a/use.go", "func Use[T any](f func(T) T) {}");
    quiet("a generic Use", &[wider_method(), decl, added(PASS)]);
    let from = "type C[T any] struct{}\n\nfunc (c C[T]) H(a int) int { return a }";
    let generic = changed(from, &from.replace("a int", "a, b int"));
    let body = added("func U() {\n\tc := C[int]{}\n\tUse(c.H)\n}");
    quiet("a generic C", &[generic, takes(), body]);
}

#[test]
fn files_with_build_constraints_are_quiet() {
    let tag = |f: &File| {
        let tagged = |text: &str| format!("//go:build linux\n\n{text}");
        file(f.path, &tagged(&f.base), &tagged(&f.changer), &tagged(&f.user))
    };
    let method = "func (c C) H(a int) int { return a }";
    let sets = [
        vec![wider(), added(VAR)],
        vec![
            changed(method, &method.replace("a int", "a, b int")),
            same("a/c.go", "type C struct{}"),
            takes(),
            added(PASS),
        ],
    ];
    found("a var", &sets[0], "a/b.go", "H", &[VAR]);
    found("a method", &sets[1], "a/b.go", "C.H", &["Use(c.H)"]);
    for files in sets {
        for i in 0..files.len() {
            let mut files = files.clone();
            files[i] = tag(&files[i]);
            quiet(&format!("{} is tagged", files[i].path), &files);
        }
    }
}

#[test]
fn a_type_that_is_not_written_out_is_quiet() {
    for body in [
        "var F = H",
        "type Handler func(int) int\n\nvar F Handler = H",
        "var F any = H",
        "var F func(int) int\n\nfunc U() { F = H }",
        "func U() func(int) int { return H }",
        "var s = \"var F func(int) int = H\"",
        "// var F func(int) int = H\nvar s int",
    ] {
        quiet(body, &[wider(), added(body)]);
    }
}

#[test]
fn a_change_of_the_receiver_only_is_quiet() {
    let change = changed(METHOD, &METHOD.replace("(c C)", "(c *C)"));
    quiet("receiver", &[change, takes(), added(PASS)]);
}

#[test]
fn a_method_or_type_declared_twice_is_quiet() {
    for body in ["type C struct{}", "func (c C) H(a int) int { return a }"] {
        let files = [wider_method(), takes(), same("a/c.go", body), added(PASS)];
        quiet(body, &files);
    }
}

// Not caused by the merge

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    let sets = [
        ("a var", vec![wider(), added(VAR)], VAR),
        ("a method", vec![wider_method(), takes(), added(PASS)], PASS),
    ];
    for (name, files, body) in sets {
        let with = |i: usize, change: &dyn Fn(&File) -> File| {
            let mut files = files.clone();
            files[i] = change(&files[i]);
            files
        };
        let last = files.len() - 1;
        let one_side = with(last, &|f| File {
            changer: f.user.clone(),
            user: f.base.clone(),
            ..f.clone()
        });
        quiet(&format!("{name}: one side did both"), &one_side);
        let in_base = with(0, &|f| File {
            base: f.changer.clone(),
            user: f.changer.clone(),
            ..f.clone()
        });
        quiet(&format!("{name}: broken in base"), &in_base);
        let both = with(0, &|f| File {
            user: f.changer.clone(),
            ..f.clone()
        });
        quiet(&format!("{name}: both changed H"), &both);
        // The changing side was broken by the same use elsewhere.
        let old = body.replace("func U", "func Old").replace("var F", "var Old");
        let broken = [&files[..], &[same("a/old.go", &old)]].concat();
        quiet(&format!("{name}: the changer has such a use"), &broken);
    }
}

#[test]
fn a_var_with_the_new_type_is_quiet() {
    let body = "var F func(int, int) int = H";
    let both = versions("a/a.go", ONE, TWO, TWO);
    quiet("written for the new one", &[both, added(body)]);
    // The changing side fixed the var of base; the other one added nothing.
    let base = format!("{VAR}\n{PAD}");
    let fixed = base.replace("func(int) int", "func(int, int) int");
    let user = format!("{base}\nfunc more() {{}}");
    quiet("updated", &[wider(), versions("a/b.go", &base, &fixed, &user)]);
}
