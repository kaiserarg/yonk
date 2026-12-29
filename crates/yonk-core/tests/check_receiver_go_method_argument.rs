//! A Go method one side gives a pointer receiver, and a value the other side
//! passes to a method whose parameter is an interface with that method (bead
//! yonk-1lp83.286), also one declared in a file that neither side changed (bead
//! yonk-1lp83.321). `check_receiver_go_argument.rs` has the plain functions.
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// receiver and on the side that adds the argument.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changer: String,
    user: String,
}

const VALUE: &str = "package a\n\ntype I interface{ Do() }\n\ntype C struct{ n int }\n\n\
                     func (c C) Do() {}\n";
const POINTER: &str = "package a\n\ntype I interface{ Do() }\n\ntype C struct{ n int }\n\n\
                       func (c *C) Do() { c.n++ }\n";
/// Unchanged lines, so that both sides can edit one file.
const PAD: &str = "\nfunc pad() {\n\tone()\n\ttwo()\n}\n";

fn file(path: &'static str, base: &str, changer: &str, user: &str) -> File {
    File {
        path,
        base: base.to_string(),
        changer: changer.to_string(),
        user: user.to_string(),
    }
}

/// `a/a.go`, where one side gives `C.Do` a pointer receiver.
fn receiver() -> File {
    file("a/a.go", VALUE, POINTER, VALUE)
}

/// `a/a.go` with `from` replaced by `to` in every version.
fn receiver_with(from: &str, to: &str) -> File {
    let edit = |text: &str| {
        assert!(text.contains(from), "{from}");
        text.replace(from, to)
    };
    file("a/a.go", &edit(VALUE), &edit(POINTER), &edit(VALUE))
}

/// A new file of the side that adds the argument: `package a` and `body`.
fn new(path: &'static str, body: &str) -> File {
    file(path, "", "", &format!("package a\n\n{body}\n"))
}

/// A file of `package a` that neither side changes.
fn same(path: &'static str, body: &str) -> File {
    let text = format!("package a\n\n{body}\n");
    file(path, &text, &text, &text)
}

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

/// The merge's files when `side` changes the receiver.
fn versions<'a>(files: &'a [File], merged: &'a [String], side: MergeSide) -> Vec<FileVersions<'a>> {
    files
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
        .collect()
}

/// Every finding, of any kind, when `side` changes the receiver.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    check_merge(&versions(files, merged, side))
}

/// The finding on `C.<method>` and `I` in `path`, where `added` says what the
/// other side did.
fn finding(path: &str, method: &str, added: &str, side: MergeSide) -> Finding {
    let (changer, user) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::MissingField,
        symbol: format!("C.{method}"),
        side: Some(side),
        message: format!(
            "{changer} gave `C.{method}` a pointer receiver, so `C{{}}` no longer implements `I`, \
             but {user} {added}"
        ),
    }
}

/// Exactly one finding on `C.<method>`, in both side orders.
fn found_one(name: &str, files: &[File], path: &str, method: &str, added: &str) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let want = [finding(path, method, added, side)];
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

/// `a/s.go`: the type `S` and its method `Use`, in every version.
const S: &str = "type S struct{}\n\nfunc (S) Use(i I) {}";
const CALL: &str = "func U() {\n\ts := S{}\n\ts.Use(C{})\n}";

fn declared() -> File {
    same("a/s.go", S)
}

/// Exactly one finding in `a/b.go`, for `C{}` passed to `S.Use`.
fn found(name: &str, files: &[File]) {
    found_one(name, files, "a/b.go", "Do", "passed `C{}` to `S.Use` as `I`");
}

const HOLDER: &str = "package b\n\ntype I interface{ A() }\n\ntype S struct{}\n\n\
                      func (S) Use(i I) { i.A() }\n";

/// The bead's `b/h.go` and `b/b.go`, the files that its sides change.
fn bead() -> [File; 2] {
    let h = "package b\n\ntype C struct{}\n\nfunc (c C) A() {}\n";
    let b = "package b\n\nfunc Z() int { return 0 }\n";
    let user = "package b\n\nfunc Z() int {\n\ts := S{}\n\ts.Use(C{})\n\treturn 0\n}\n";
    [
        file("b/h.go", h, &h.replace("(c C)", "(c *C)"), h),
        file("b/b.go", b, b, user),
    ]
}

/// The files that the merge did not change: `go.mod`, `main.go` and `b/i.go`.
struct Unchanged {
    /// The text of `b/i.go`; `None` if it can't be read.
    holder: Option<String>,
    /// Whether the files of `b` can be listed.
    listed: bool,
}

/// [`Unchanged`] with this `b/i.go`.
fn unchanged(holder: &str) -> Unchanged {
    Unchanged {
        holder: Some(holder.to_string()),
        listed: true,
    }
}

impl RepoFiles for Unchanged {
    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        match dir {
            "b" => self.listed.then(|| vec!["b/i.go".to_string()]),
            _ => Some(vec!["go.mod".to_string(), "main.go".to_string()]),
        }
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let main = "package main\n\nimport \"m/b\"\n\nfunc main() { b.Z() }\n";
        let text = |path: &String| match path.as_str() {
            "go.mod" => Some("module m\n\ngo 1.22\n".to_string()),
            "main.go" => Some(main.to_string()),
            "b/i.go" => self.holder.clone(),
            _ => None,
        };
        paths.iter().map(text).collect()
    }
}

/// No finding, of any kind, in either side order, with the unchanged files.
fn quiet_in(name: &str, files: &[File], repo: &Unchanged) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let all = check_merge_in(&versions(files, &merged, side), repo);
        assert_eq!(all, [], "{name} ({side:?})");
    }
}

/// [`HOLDER`] with `from` replaced by `to`.
fn holder_with(from: &str, to: &str) -> String {
    assert!(HOLDER.contains(from), "{from}");
    HOLDER.replace(from, to)
}

#[test]
fn the_beads_case_is_reported_with_use_in_an_unchanged_file() {
    let files = bead();
    let merged = merged_all("bead", &files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let all = check_merge_in(&versions(&files, &merged, side), &unchanged(HOLDER));
        let want = finding("b/b.go", "A", "passed `C{}` to `S.Use` as `I`", side);
        assert_eq!(all, [want], "{side:?}");
        // `yonk check` exits 2 for every kind but this one.
        assert_ne!(all[0].kind, FindingKind::BothEdited);
    }
}

#[test]
fn a_pointer_is_quiet_with_use_in_an_unchanged_file() {
    let [h, mut b] = bead();
    b.user = b.user.replace("C{}", "&C{}");
    quiet_in("&C{}", &[h, b], &unchanged(HOLDER));
}

#[test]
fn an_unclear_method_in_an_unchanged_file_is_quiet() {
    let method = "type S struct{}\n\nfunc (S) Use(i I) { i.A() }";
    for (name, holder) in [
        ("any", holder_with("Use(i I) { i.A() }", "Use(i any) {}")),
        (
            "an interface without the method",
            holder_with("{ A() }\n", "{}\n").replace("i.A()", ""),
        ),
        (
            "variadic",
            holder_with("Use(i I) { i.A() }", "Use(i ...I) {}"),
        ),
        (
            "promoted",
            holder_with(
                method,
                "type B struct{}\n\nfunc (B) Use(i I) { i.A() }\n\ntype S struct{ B }",
            ),
        ),
        (
            "two types may supply it",
            holder_with(
                method,
                "type D struct{}\n\nfunc (D) Use(i I) {}\n\ntype B struct{}\n\n\
                 func (B) Use(i I) {}\n\ntype S struct {\n\tB\n\tD\n}",
            ),
        ),
    ] {
        quiet_in(name, &bead(), &unchanged(&holder));
    }
    let generic = holder_with(method, "type S[T any] struct{}\n\nfunc (S[T]) Use(i I) {}");
    let [h, mut b] = bead();
    b.user = b.user.replace("S{}", "S[int]{}");
    quiet_in("generic", &[h, b], &unchanged(&generic));
}

#[test]
fn a_type_that_embeds_another_is_quiet_with_use_in_an_unchanged_file() {
    let embed = |text: &str| {
        let to = "type B struct{}\n\nfunc (B) A() {}\n\ntype C struct{ B }";
        assert!(text.contains("type C struct{}"));
        text.replace("type C struct{}", to)
    };
    let [h, b] = bead();
    let h = file("b/h.go", &embed(&h.base), &embed(&h.changer), &embed(&h.user));
    quiet_in("embedded", &[h, b], &unchanged(HOLDER));
}

#[test]
fn a_break_the_merge_did_not_make_is_quiet_with_use_in_an_unchanged_file() {
    let [h, b] = bead();
    let both = file("b/b.go", &b.base, &b.user, &b.base);
    quiet_in("one side did both", &[h.clone(), both], &unchanged(HOLDER));
    let pointer = file("b/h.go", &h.changer, &h.changer, &h.changer);
    quiet_in("a pointer in base", &[pointer, b.clone()], &unchanged(HOLDER));
    let old = format!("{HOLDER}\nfunc old(s S) {{ s.Use(C{{}}) }}\n");
    quiet_in("an old call", &[h, b], &unchanged(&old));
}

#[test]
fn an_unchanged_file_that_is_unclear_is_quiet() {
    let unlisted = Unchanged {
        listed: false,
        ..unchanged(HOLDER)
    };
    let unread = Unchanged {
        holder: None,
        listed: true,
    };
    let broken = unchanged(&format!("{HOLDER}\nfunc {{\n"));
    for (name, repo) in [
        ("not listed", unlisted),
        ("not read", unread),
        ("a syntax error", broken),
    ] {
        quiet_in(name, &bead(), &repo);
    }
}

#[test]
fn the_beads_code_is_reported_if_a_side_also_changes_the_methods_file() {
    let [h, b] = bead();
    let user = format!("{HOLDER}\nfunc more() {{}}\n");
    let files = [h, b, file("b/i.go", HOLDER, HOLDER, &user)];
    let name = "go-receiver-method";
    found_one(name, &files, "b/b.go", "A", "passed `C{}` to `S.Use` as `I`");
    let all = findings(&files, &merged_all(name, &files), MergeSide::Ours);
    assert_eq!(
        all[0].message,
        "ours gave `C.A` a pointer receiver, so `C{}` no longer implements `I`, \
         but theirs passed `C{}` to `S.Use` as `I`"
    );
    // `yonk check` exits 2 for every kind but this one.
    assert_ne!(all[0].kind, FindingKind::BothEdited);
}

#[test]
fn every_clear_receiver_is_reported() {
    for call in [
        CALL,
        "func U() {\n\ts := &S{}\n\ts.Use(C{})\n}",
        "func U() {\n\ts := (&S{})\n\ts.Use(C{})\n}",
        "func U() {\n\tn, s := 1, S{}\n\ts.Use(C{})\n\t_ = n\n}",
        "func U() {\n\tvar s S\n\ts.Use(C{})\n}",
        "func U() {\n\tvar s *S\n\ts.Use(C{})\n}",
        "func U() {\n\tvar r, s S\n\ts.Use(C{})\n\t_ = r\n}",
        "func U() {\n\tvar s = S{}\n\ts.Use(C{})\n}",
        "func U() {\n\tvar s = &S{}\n\ts.Use(C{})\n}",
        "func U() {\n\tvar s S = S{}\n\ts.Use(C{})\n}",
        "func U(s S) { s.Use(C{}) }",
        "func U(s *S) { s.Use(C{}) }",
        "func U(n int, r, s *S) { s.Use(C{}) }",
        "func (s S) U() { s.Use(C{}) }",
        "func (s *S) U() { s.Use(C{}) }",
        "func U() { _ = func(s S) { s.Use(C{}) } }",
        "func U(s S) { func() { s.Use(C{}) }() }",
        "func U() {\n\tif s := (S{}); true {\n\t\ts.Use(C{})\n\t}\n}",
        // Another `s` counts only in its scope.
        "func f(s int) {}\n\nfunc U(s S) { s.Use(C{}) }",
        "func U(s S) {\n\ts.Use(C{})\n\tif true {\n\t\ts := 1\n\t\t_ = s\n\t}\n}",
        // A name of the method or a function is not the method.
        "func Use() {}\n\nfunc U(s S) { s.Use(C{}) }",
        "func U(s S) {\n\ttype Use int\n\ts.Use(C{})\n}",
    ] {
        found(call, &[receiver(), declared(), new("a/b.go", call)]);
    }
}

#[test]
fn the_method_may_take_more_and_be_in_any_changed_file() {
    let decl = same("a/s.go", "type S struct{}\n\nfunc (s *S) Use(n int, i I) {}");
    let call = new("a/b.go", "func U(s *S) { s.Use(1, C{}) }");
    found("a second parameter", &[receiver(), decl, call]);
    let both = new("a/b.go", &format!("{S}\n\n{CALL}"));
    found("a new method", &[receiver(), both]);
    found("two new files", &[receiver(), new("a/s.go", S), new("a/b.go", CALL)]);
    let own = same("a/s.go", "type B struct{}\n\nfunc (B) Use(i any) {}\n\n\
                              type S struct{ B }\n\nfunc (S) Use(i I) {}");
    found("its own method wins", &[receiver(), own, new("a/b.go", CALL)]);
    let any = format!("package a\n\ntype S struct{{}}\n\nfunc (S) Use(i any) {{}}\n\n{CALL}\n");
    let param = file("a/b.go", &any, &any, &any.replace("any", "I"));
    found("a parameter", &[receiver(), param]);
}

#[test]
fn a_pointer_is_quiet() {
    for arg in ["&C{}", "(&C{})", "new(C)"] {
        let call = CALL.replace("C{}", arg);
        quiet(arg, &[receiver(), declared(), new("a/b.go", &call)]);
    }
}

#[test]
fn a_parameter_that_is_not_an_interface_with_the_method_is_quiet() {
    for (param, more) in [
        ("any", ""),
        ("interface{}", ""),
        ("*I", ""),
        ("C", ""),
        ("[]I", ""),
        ("J", "type J interface{}"),
        ("J", "type J interface{ Len() int }\n\nfunc (c C) Len() int { return 0 }"),
    ] {
        let decl = format!("{}\n\n{more}", S.replace("i I", &format!("i {param}")));
        quiet(&decl, &[receiver(), same("a/s.go", &decl), new("a/b.go", CALL)]);
    }
    let decl = same("a/s.go", "type S struct{}\n\nfunc (S) Use(i I, x any) {}");
    let call = new("a/b.go", "func U(s S) { s.Use(nil, C{}) }");
    quiet("another parameter", &[receiver(), decl, call]);
}

#[test]
fn an_unclear_method_is_quiet() {
    for (name, decl) in [
        ("promoted", "type B struct{}\n\nfunc (B) Use(i I) {}\n\ntype S struct{ B }"),
        ("promoted, pointer", "type B struct{}\n\nfunc (*B) Use(i I) {}\n\ntype S struct{ *B }"),
        (
            "two types may supply it",
            "type A struct{}\n\nfunc (A) Use(i I) {}\n\ntype B struct{}\n\n\
             func (B) Use(i I) {}\n\ntype S struct {\n\tA\n\tB\n}",
        ),
        ("variadic", "type S struct{}\n\nfunc (S) Use(i ...I) {}"),
        ("a field", "type S struct{ Use func(I) }"),
        ("an interface", "type S interface{ Use(i I) }"),
        ("an alias", "type T struct{}\n\ntype S = T\n\nfunc (S) Use(i I) {}"),
        ("no declaration", "type S struct{}"),
    ] {
        let call = new("a/b.go", "func U(s S) { s.Use(C{}) }");
        quiet(name, &[receiver(), same("a/s.go", decl), call]);
    }
    let generic = same("a/s.go", "type S[T any] struct{}\n\nfunc (S[T]) Use(i I) {}");
    for call in [
        "func U(s S[int]) { s.Use(C{}) }",
        "func U() {\n\ts := S[int]{}\n\ts.Use(C{})\n}",
    ] {
        quiet(call, &[receiver(), generic.clone(), new("a/b.go", call)]);
    }
    let typed = same("a/s.go", "type S[T any] struct{}\n\nfunc (S[T]) Use(i T) {}");
    let call = new("a/b.go", "func U(s S[I]) { s.Use(C{}) }");
    quiet("a type parameter", &[receiver(), typed, call]);
    let again = same("a/c.go", "func (S) Use(i I) {}");
    quiet("twice", &[receiver(), declared(), again, new("a/b.go", CALL)]);
}

#[test]
fn a_type_that_embeds_another_is_quiet() {
    for embedded in ["B", "*B"] {
        let c = receiver_with(
            "type C struct{ n int }",
            &format!(
                "type B struct{{}}\n\nfunc (B) Do() {{}}\n\n\
                 type C struct {{\n\tn int\n\t{embedded}\n}}"
            ),
        );
        quiet(embedded, &[c, declared(), new("a/b.go", CALL)]);
    }
}

#[test]
fn an_unclear_receiver_is_quiet() {
    for call in [
        // Shadowed or declared again.
        "type T struct{}\n\nfunc (T) Use(i any) {}\n\n\
         func U(s S) {\n\tif true {\n\t\ts := T{}\n\t\ts.Use(C{})\n\t}\n}",
        "func U(s S) {\n\ts, n := s, 1\n\ts.Use(C{})\n\t_ = n\n}",
        "func U(s S, all []S) {\n\tfor _, s := range all {\n\t\ts.Use(C{})\n\t}\n}",
        // At the package level, or imported.
        "var s S\n\nfunc U() { s.Use(C{}) }",
        "var s = S{}\n\nfunc U() { s.Use(C{}) }",
        "import \"x/s\"\n\nfunc U() { s.Use(C{}) }",
        "import s \"x/other\"\n\nfunc U() { s.Use(C{}) }",
        // Of unknown type.
        "func newS() S { return S{} }\n\nfunc U() {\n\ts := newS()\n\ts.Use(C{})\n}",
        "func U(x any) {\n\ts := x.(S)\n\ts.Use(C{})\n}",
        "import \"x/other\"\n\nfunc U(s other.S) { s.Use(C{}) }",
        "import \"x/other\"\n\nfunc U() {\n\ts := other.S{}\n\ts.Use(C{})\n}",
        "func U(x any) {\n\tswitch s := x.(type) {\n\tcase S:\n\t\ts.Use(C{})\n\t}\n}",
        // Not a variable.
        "func U() { S{}.Use(C{}) }",
        "type T struct{ f S }\n\nfunc U(x T) { x.f.Use(C{}) }",
        "func U() { S.Use(S{}, C{}) }",
        // `S` is not the package's type.
        "type T struct{}\n\nfunc (T) Use(i any) {}\n\n\
         func U() {\n\ttype S struct{ T }\n\ts := S{}\n\ts.Use(C{})\n}",
        "func U[S interface{ Use(any) }](s S) { s.Use(C{}) }",
        // Another count, or not a call.
        "func U(s S) { s.Use(C{}, 1) }",
        "// s.Use(C{})\nvar x = \"s.Use(C{})\"",
    ] {
        quiet(call, &[receiver(), declared(), new("a/b.go", call)]);
    }
}

#[test]
fn files_outside_the_build_or_package_are_quiet() {
    let tagged = |body: &str| format!("//go:build linux\n\npackage a\n\n{body}\n");
    let call = file("a/b.go", "", "", &tagged(CALL));
    quiet("the call's file", &[receiver(), declared(), call]);
    let text = tagged("func (S) Use(i I) {}");
    let decl = file("a/s.go", &text, &text, &text);
    let ty = same("a/t.go", "type S struct{}");
    quiet("the method's file", &[receiver(), ty, decl, new("a/b.go", CALL)]);
    let ty = same("a/t_linux.go", "type S struct{}");
    let decl = same("a/s.go", "func (S) Use(i I) {}");
    quiet("the type's file", &[receiver(), ty, decl, new("a/b.go", CALL)]);
    quiet("another directory", &[receiver(), declared(), new("b/b.go", CALL)]);
}

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    let used = format!("package a\n\n{CALL}\n");
    let own = file("a/b.go", "", &used, "");
    quiet("one side did both", &[receiver(), declared(), own]);
    let before = file("a/a.go", POINTER, POINTER, POINTER);
    quiet("a pointer in base", &[before, declared(), new("a/b.go", CALL)]);
    // The changing side is broken by a call it has too, clear or not.
    for old in [
        "func Old(s S) { s.Use(C{}) }",
        "func Old() { S{}.Use(C{}) }",
        "func newS() S { return S{} }\n\nfunc Old() {\n\ts := newS()\n\ts.Use(C{})\n}",
        "type T struct{ S }\n\nfunc Old(t T) { t.Use(C{}) }",
    ] {
        let left = same("a/c.go", old);
        quiet(old, &[receiver(), declared(), left, new("a/b.go", CALL)]);
    }
    let base = format!("{used}{PAD}");
    let user = format!("{base}\nfunc more() {{}}\n");
    let fixed = file("a/b.go", &base, &base.replace("C{}", "&C{}"), &user);
    quiet("nothing added", &[receiver(), declared(), fixed]);
    let text = format!("package a\n\n{S}\n");
    let any = file("a/s.go", &text, &text.replace("i I", "i any"), &text);
    quiet("a wider parameter", &[receiver(), any, new("a/b.go", CALL)]);
}
