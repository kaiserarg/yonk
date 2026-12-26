//! A Go method whose parameters one side changes, and a method expression
//! (`Use(C.H)`) that the other side adds (bead yonk-1lp83.350).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// method and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changer: String,
    user: String,
}

fn file(path: &'static str, base: &str, changer: &str, user: &str) -> File {
    File {
        path,
        base: base.to_string(),
        changer: changer.to_string(),
        user: user.to_string(),
    }
}

/// A file of `package a` with this body in base, on the side that changes the
/// method and on the side that adds the use.
fn versions(path: &'static str, base: &str, changer: &str, user: &str) -> File {
    let text = |body: &str| format!("package a\n\n{body}\n");
    file(path, &text(base), &text(changer), &text(user))
}

/// `a/a.go`, where one side changes `from` to `to`.
fn changed(from: &str, to: &str) -> File {
    versions("a/a.go", from, to, from)
}

/// `a/a.go`, where one side gives the method `H` of `C` another parameter type.
fn other_type() -> File {
    changed(METHOD, &METHOD.replace("a int", "a string"))
}

/// `a/b.go`, where the other side adds `body`.
fn added(body: &str) -> File {
    versions("a/b.go", "", "", body)
}

/// A file of `package a` that neither side changes.
fn same(path: &'static str, body: &str) -> File {
    versions(path, body, body, body)
}

/// `a/c.go`, which declares `C`.
fn ty() -> File {
    same("a/c.go", TYPE)
}

/// `a/use.go`, which declares `Use`.
fn takes() -> File {
    same("a/use.go", USE)
}

/// The change of `H`, `C`, `Use`, and `body` added in `a/b.go`.
fn using(body: &str) -> Vec<File> {
    vec![other_type(), ty(), takes(), added(body)]
}

/// [`using`], with `C` in the file of the use.
fn using_beside(body: &str) -> Vec<File> {
    let with = format!("{TYPE}\n\n{body}");
    vec![other_type(), takes(), versions("a/b.go", TYPE, TYPE, &with)]
}

const TYPE: &str = "type C struct{}";
const METHOD: &str = "func (C) H(a int) int { return 0 }";
const USE: &str = "func Use(f func(C, int) int) int { return f(C{}, 1) }";
const PASS: &str = "func U() { Use(C.H) }";
const OLD: &str = "func(C, int) int";
const NEW: &str = "func(C, string) int";

/// Git's merged texts, the same in both side orders, after checking that every
/// version of a Go file parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
    let merged = |f: &File| {
        let merge = |ours: &str, theirs: &str| {
            let m = merge_lines(&f.base, ours, theirs, &Labels::default());
            assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
            m.text
        };
        let text = merge(&f.changer, &f.user);
        assert_eq!(text, merge(&f.user, &f.changer), "{name}");
        if let Some(lang) = Language::from_path(Path::new(f.path)) {
            for src in [&f.base, &f.changer, &f.user, &text] {
                let parsed = parse_entities(lang, src);
                assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
            }
        }
        text
    };
    files.iter().map(merged).collect()
}

/// Every finding, of any kind, when `side` changes the method.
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

/// Exactly one finding in both side orders: `C.H` changed from the first of
/// `sigs` to the second, and `shown` was added to `path`.
fn found(name: &str, files: &[File], path: &str, shown: &str, sigs: [&str; 2]) {
    let merged = merged_all(name, files);
    let [was, is] = sigs;
    for (side, changer, user) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::MissingField,
            symbol: "C.H".to_string(),
            side: Some(side),
            message: format!(
                "{changer} changed `C.H` from `{was}` to `{is}`, but {user} added `{shown}`, \
                 which takes a `{was}`"
            ),
        };
        assert_eq!(findings(files, &merged, side), [want], "{name} ({side:?})");
    }
}

/// No finding, of any kind, in either side order.
fn quiet(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(files, &merged, side), [], "{name} ({side:?})");
    }
}

#[test]
fn the_beads_case_is_reported_once() {
    let go_mod = "module m\n\ngo 1.22\n";
    let main = "package main\n\nimport \"m/b\"\n\nfunc main() { b.Z() }\n";
    let h = "package b\n\ntype C struct{}\n\nfunc (C) H(n int) int { return n }\n\n\
             func Use(f func(C, int) int) int { return f(C{}, 1) }\n";
    let string = h.replace("(n int) int { return n }", "(n string) int { return len(n) }");
    let old = "package b\n\nfunc Z() int { return 0 }\n";
    let new = "package b\n\nfunc Z() int { return Use(C.H) }\n";
    let files = [
        file("go.mod", go_mod, go_mod, go_mod),
        file("b/h.go", h, &string, h),
        file("b/b.go", old, old, new),
        file("main.go", main, main, main),
    ];
    found("go-method-expr", &files, "b/b.go", "Use(C.H)", [OLD, NEW]);
    let all = findings(&files, &merged_all("", &files), MergeSide::Ours);
    assert_eq!(
        all[0].message,
        "ours changed `C.H` from `func(C, int) int` to `func(C, string) int`, but theirs added \
         `Use(C.H)`, which takes a `func(C, int) int`"
    );
    // `yonk check` exits 2 for every kind but this one.
    assert_ne!(all[0].kind, FindingKind::BothEdited);
}

#[test]
fn every_method_expression_is_reported() {
    let var = "var F func(C, int) int = C.H";
    for (body, shown) in [
        (PASS, "Use(C.H)"),
        ("func U() { Use((C.H)) }", "Use((C.H))"),
        (var, var),
        // A name is hidden only in its scope.
        ("func f(C int) {}\n\nfunc U() { Use(C.H) }", "Use(C.H)"),
        ("func U() {\n\tUse(C.H)\n\t{\n\t\tC := 1\n\t\t_ = C\n\t}\n}", "Use(C.H)"),
    ] {
        found(body, &using(body), "a/b.go", shown, [OLD, NEW]);
        found(body, &using_beside(body), "a/b.go", shown, [OLD, NEW]);
    }
    let named = METHOD.replace("(C)", "(c C)");
    for (from, to, is) in [
        (&named, named.replace("a int", "a string"), NEW),
        (&named, named.replace("a int", "a, b int"), "func(C, int, int) int"),
        (&named, named.replace("a int", ""), "func(C) int"),
        (&named, named.replace("a int", "a ...int"), "func(C, ...int) int"),
        (&named, named.replace("int { return 0 }", "{}"), "func(C, int)"),
    ] {
        let files = [changed(from, &to), ty(), takes(), added(PASS)];
        found(&to, &files, "a/b.go", "Use(C.H)", [OLD, is]);
    }
    let decl = same("a/use.go", "func Use(n int, f func(C, int) int) {}");
    let files = [other_type(), ty(), decl, added("func U() { Use(1, C.H) }")];
    found("the second argument", &files, "a/b.go", "Use(1, C.H)", [OLD, NEW]);
}

#[test]
fn a_method_value_of_the_changer_is_another_use() {
    // `c.H` has the written type after the change, so the changer is not broken.
    let to = "func (C) H(c C, a int) int { return 0 }";
    let old = "func Old(c C) {}";
    let new = "func Old(c C) { Use(c.H) }";
    let files = [
        changed(METHOD, to),
        ty(),
        takes(),
        versions("a/old.go", old, new, old),
        added(PASS),
    ];
    found("c.H", &files, "a/b.go", "Use(C.H)", [OLD, "func(C, C, int) int"]);
}

// "Do not flag"

#[test]
fn a_variable_named_like_the_type_is_quiet() {
    let i = "type I interface{ H(c C, a int) int }\n\nfunc newI() I { return nil }";
    for body in [
        "func U(C I) { Use(C.H) }",
        "func U() {\n\tC := newI()\n\tUse(C.H)\n}",
        "func U() {\n\tvar C I\n\tUse(C.H)\n}",
        "func U(all []I) {\n\tfor _, C := range all {\n\t\tUse(C.H)\n\t}\n}",
        "func U(v any) {\n\tswitch C := v.(type) {\n\tcase I:\n\t\tUse(C.H)\n\t}\n}",
    ] {
        for mut files in [using(body), using_beside(body)] {
            files.push(same("a/i.go", i));
            quiet(body, &files);
        }
    }
    // A variable of the package, in the file of the use and in another one.
    let var = "var V = newI()";
    let body = "// Not a C.\nfunc U() { Use(V.H) }";
    let beside = format!("{var}\n\n{body}");
    let mut files = using(&beside);
    files.push(same("a/i.go", i));
    quiet("a package variable", &files);
    let mut files = using(body);
    files.push(same("a/i.go", &format!("{i}\n\n{var}")));
    quiet("a package variable of another file", &files);
}

#[test]
fn a_package_an_interface_or_a_local_type_is_quiet() {
    // Go rejects this in the package of the type `C`, but not in its test
    // package.
    let body = "import C \"m/pkg\"\n\nfunc U() { Use(C.H) }";
    quiet("a package", &using(body));
    let old = format!("package a_test\n\ntype C2 struct{{}}\n\n{}\n", USE.replace('C', "C2"));
    let import = old.replace("a_test\n", "a_test\n\nimport C \"m/pkg\"\n");
    let new = format!("{import}\n{PASS}\n");
    let test = file("a/b_test.go", &old, &old, &new);
    quiet("a package in a test package", &[other_type(), ty(), test]);

    let from = "type C interface{ H(a int) int }";
    let change = changed(from, &from.replace("a int", "a string"));
    let decl = same("a/use.go", "func Use(f func(C, int) int) {}");
    quiet("an interface", &[change, decl, added(PASS)]);

    let local = "type I interface{ H(a int) int }\n\n\
                 func U() {\n\ttype C struct{ I }\n\tvar f func(C, int) int = C.H\n\t_ = f\n}";
    quiet("a local type", &using(local));
    let param = "type I interface{ H(a int) int }\n\n\
                 func U[C I]() {\n\tvar f func(C, int) int = C.H\n\t_ = f\n}";
    quiet("a type parameter", &using(param));
    quiet("an alias", &using("type D = C\n\nfunc U() { Use(D.H) }"));
}

#[test]
fn a_promoted_method_is_quiet() {
    let body = "type D struct{ C }\n\nfunc Take(f func(D, int) int) {}\n\n\
                func U() { Take(D.H) }";
    quiet("promoted", &using(body));
}

#[test]
fn a_generic_type_or_function_is_quiet() {
    let from = "type C[T any] struct{}\n\nfunc (C[T]) H(a int) int { return 0 }";
    let change = changed(from, &from.replace("a int", "a string"));
    let decl = same("a/use.go", "func Use(f func(C[int], int) int) {}");
    let body = added("func U() { Use(C[int].H) }");
    quiet("a generic C", &[change, decl, body]);
    let decl = same("a/use.go", "func Use[T any](f func(C, T) int) {}");
    quiet("a generic Use", &[other_type(), ty(), decl, added(PASS)]);
}

#[test]
fn a_variadic_use_is_quiet() {
    let decl = same("a/use.go", "func Use(fs ...func(C, int) int) {}");
    quiet("variadic", &[other_type(), ty(), decl, added(PASS)]);
}

#[test]
fn a_pointer_receiver_is_quiet() {
    let pointer = METHOD.replace("(C)", "(*C)");
    let string = |text: &str| text.replace("a int", "a string");
    let decl = || same("a/use.go", "func Use(f func(*C, int) int) {}");
    let body = || added("func U() { Use((*C).H) }");
    let files = [changed(&pointer, &string(&pointer)), ty(), decl(), body()];
    quiet("(*C).H of a *C", &files);
    quiet("(*C).H of a C", &[other_type(), ty(), decl(), body()]);
    quiet("(C).H", &using("func U() { Use((C).H) }"));
    for (from, to) in [
        // Broken on the user's side.
        (pointer.clone(), string(&pointer)),
        (METHOD.to_string(), pointer.clone()),
        (METHOD.to_string(), string(&pointer)),
    ] {
        let files = [changed(&from, &to), ty(), takes(), added(PASS)];
        quiet(&format!("{from}\n{to}"), &files);
    }
}

#[test]
fn types_that_may_be_the_same_are_quiet() {
    for (from, to) in [("a int", "a N"), ("a int", "b int"), ("(C)", "(c C)")] {
        let mut files = using(PASS);
        files[0] = changed(METHOD, &METHOD.replace(from, to));
        files.push(same("a/n.go", "type N = int"));
        quiet(to, &files);
    }
}

#[test]
fn a_method_or_type_declared_twice_is_quiet() {
    for body in [TYPE, METHOD] {
        let mut files = using(PASS);
        files.push(same("a/again.go", body));
        quiet(body, &files);
    }
}

#[test]
fn files_with_build_constraints_are_quiet() {
    let tag = |text: &str| format!("//go:build linux\n\n{text}");
    for i in 0..using(PASS).len() {
        let mut files = using(PASS);
        let f = &files[i];
        files[i] = file(f.path, &tag(&f.base), &tag(&f.changer), &tag(&f.user));
        quiet(&format!("{} is tagged", files[i].path), &files);
    }
}

// Not caused by the merge

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    let with = |i: usize, change: &dyn Fn(&File) -> File| {
        let mut files = using(PASS);
        files[i] = change(&files[i]);
        files
    };
    let one_side = with(3, &|f| File {
        changer: f.user.clone(),
        user: f.base.clone(),
        ..f.clone()
    });
    quiet("one side did both", &one_side);
    let in_base = with(0, &|f| File {
        base: f.changer.clone(),
        user: f.changer.clone(),
        ..f.clone()
    });
    quiet("broken in base", &in_base);
    let both = with(0, &|f| File {
        user: f.changer.clone(),
        ..f.clone()
    });
    quiet("both changed H", &both);
    // The changing side was broken by the same use elsewhere.
    let mut broken = using(PASS);
    broken.push(same("a/old.go", "func Old() { Use(C.H) }"));
    quiet("the changer has such a use", &broken);
}
