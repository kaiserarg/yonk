//! One side removes a Go struct field or method, the other adds code that
//! has its name: a use counts only if it can be of the struct that lost it,
//! not when another struct, such as a test's table, declares the name (bead
//! yonk-1lp83.411). Every case runs in both side orders.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

const WITH: &str = "package p\n\ntype User struct {\n\tid   int\n\tname string\n}\n";
const WITHOUT: &str = "package p\n\ntype User struct {\n\tid int\n}\n";
const USE: &str = "package p\n\nfunc keep() {}\n\n";

/// The table test of the bead.
const TABLE: &str = r#"func TestAdd(t *testing.T) {
	for _, tc := range []struct {
		name       string
		a, b, want int
	}{
		{name: "one", a: 1, b: 2, want: 3},
		{name: "two", a: 2, b: 2, want: 4},
	} {
		t.Run(tc.name, func(t *testing.T) { check(t, tc.a+tc.b, tc.want) })
	}
}
"#;

/// A file of the merge: its path, and its text in base, on the side that
/// removes, on the side that adds, and merged.
type File<'a> = (&'a str, &'a str, &'a str, &'a str, &'a str);

fn findings(files: &[File], remover: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|&(path, base, removing, adding, merged)| {
            let (ours, theirs) = match remover {
                MergeSide::Ours => (removing, adding),
                MergeSide::Theirs => (adding, removing),
            };
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    let mut found = check_merge(&versions);
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

/// The merge has one broken reference to `symbol` with `uses` uses, in `path`
/// and blamed on the removing side; no finding of any kind for 0 uses.
#[track_caller]
fn assert_uses(files: &[File], symbol: &str, path: &str, uses: usize) {
    for &(path, base, removing, adding, merged) in files {
        let lang = Language::from_path(Path::new(path)).unwrap();
        for text in [base, removing, adding, merged] {
            let parsed = parse_entities(lang, text);
            assert!(parsed.is_ok(), "{path}: {parsed:?}\n{text}");
        }
    }
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let mut found = findings(files, side);
        if uses == 0 {
            assert!(found.is_empty(), "{side:?}\n{files:#?}\n{found:#?}");
            continue;
        }
        // `User{name: "x"}` also breaks another check.
        found.retain(|f| f.kind != FindingKind::MissingField);
        let [f] = &found[..] else {
            panic!("not one finding, {side:?}\n{files:#?}\n{found:#?}");
        };
        assert_eq!(
            (f.kind, f.path.as_deref(), f.symbol.as_str(), f.side),
            (FindingKind::BrokenReference, Some(path), symbol, Some(side)),
        );
        let count = format!("added {uses} use{} of it", if uses == 1 { "" } else { "s" });
        assert!(f.message.contains(&count), "want {count}: {}", f.message);
    }
}

/// `code` added to `p/use.go`, which has `before` already, while `User`
/// loses `name` in `p/user.go`.
#[track_caller]
fn assert_added(before: &str, code: &str, uses: usize) {
    let base = format!("{USE}{before}");
    let adding = format!("{base}{code}\n");
    let files = [
        ("p/user.go", WITH, WITHOUT, WITH, WITHOUT),
        ("p/use.go", &base, &base, &adding, &adding),
    ];
    assert_uses(&files, "name", "p/use.go", uses);
}

#[track_caller]
fn assert_fine(code: &str) {
    assert_added("", code, 0);
}

#[test]
fn the_table_test_of_the_bead_is_fine() {
    let test = |package: &str| format!("package {package}\n\nimport \"testing\"\n\n{TABLE}");
    for (path, package) in [("p/add_test.go", "p"), ("q/add_test.go", "q")] {
        let added = test(package);
        let files = [
            ("p/user.go", WITH, WITHOUT, WITH, WITHOUT),
            (path, "", "", &added, &added),
        ];
        assert_uses(&files, "name", path, 0);
    }
    // In the file of `User`.
    let [with, without] = [WITH, WITHOUT].map(|t| format!("{t}\nfunc keep() {{}}\n"));
    let [adding, merged] = [&with, &without].map(|t| format!("{t}\n{TABLE}"));
    let files = [("p/user.go", &*with, &*without, &*adding, &*merged)];
    assert_uses(&files, "name", "p/user.go", 0);
}

#[test]
fn a_named_struct_with_its_own_field_is_fine() {
    let ty = "type T struct{ name string }";
    for body in [
        "_ = T{name: \"a\"}",
        "_ = &T{name: \"a\"}",
        "_ = []T{{name: \"a\"}}",
        "_ = []*T{{name: \"a\"}}",
        "_ = [...]T{{name: \"a\"}}",
        "_ = [1]T{0: {name: \"a\"}}",
        "_ = map[string]T{\"a\": {name: \"a\"}}",
        "_ = map[T]int{{name: \"a\"}: 1}",
        "_ = map[string][]T{\"a\": {{name: \"a\"}}}",
        "t := T{}; _ = t.name",
        "t := &T{}; _ = t.name",
        "t := new(T); _ = t.name",
        "var t T; _ = t.name",
        "var t = T{}; _ = t.name",
        "for _, t := range []T{{name: \"a\"}} { _ = t.name }",
    ] {
        assert_fine(&format!("{ty}\n\nfunc f() {{ {body} }}"));
        assert_fine(&format!("func f() {{\n\t{ty}\n\t{body}\n}}"));
    }
    assert_fine(&format!("{ty}\n\nfunc f(t *T) string {{ return t.name }}"));
    assert_fine(&format!("{ty}\n\nfunc (t T) f() string {{ return t.name }}"));
    assert_fine(
        "type G[A any] struct{ name A }\n\nfunc f(g G[int]) { _ = G[int]{name: 1}; _ = g.name }",
    );
}

#[test]
fn a_name_that_is_no_field_is_fine() {
    for code in [
        "var tests = []struct{ name string }{{name: \"a\"}}\n\nfunc f() { _ = tests[0].name }",
        "func f(name string) string { return name }",
        "func f() string { name := \"a\"; return name }",
        "func f(name string) { _ = map[string]int{name: 1} }",
        "func f(name int) { _ = []int{name: 1} }",
    ] {
        assert_fine(code);
    }
}

#[test]
fn a_use_of_the_struct_that_lost_the_field_is_found() {
    for code in [
        "func f(u User) string { return u.name }",
        "func f(u *User) string { return u.name }",
        "func (u *User) f() string { return u.name }",
        "func f() string { u := User{}; return u.name }",
        "func f() string { u := &User{}; return u.name }",
        "func f() string { u := new(User); return u.name }",
        "func f() string { var u User; return u.name }",
        "func f() string { var a, u = 1, User{}; return u.name }",
        "func f() any { return User{name: \"x\"} }",
        "func f() any { return &User{name: \"x\"} }",
        "func f() any { return []User{{name: \"x\"}} }",
        "func f() any { return map[string]*User{\"a\": {name: \"x\"}} }",
        // Of unknown type, and nothing else has the field.
        "func f() string { u := load(); return u.name }",
        "func f() string { return load().name }",
    ] {
        assert_added("", code, 1);
    }
}

#[test]
fn a_table_beside_a_real_use_does_not_hide_it() {
    let in_table_test = |line: &str| {
        let head = "func TestAdd(t *testing.T) {\n";
        assert!(TABLE.starts_with(head));
        TABLE.replacen(head, &format!("{head}\t{line}\n"), 1)
    };
    let u = "u := User{}; _ = u.name";
    assert_added("", &in_table_test(u), 1);
    assert_added("", &in_table_test("_ = User{name: \"x\"}"), 1);
    let both = "u := User{name: \"x\"}; _ = u.name";
    assert_added("", &in_table_test(both), 2);
    // At package level too.
    let tests = "var tests = []struct{ name string }{{name: \"a\"}}\n\n";
    let user = "func f(u User) string { return u.name }";
    assert_added("", &format!("{tests}{user}"), 1);
    // A table in another function is out of reach of a value of unknown type,
    // one in the same function is not.
    let load = "func g() string { u := load(); return u.name }\n";
    assert_added("", &format!("{TABLE}\n{load}"), 1);
    assert_added("", &in_table_test("u := load(); _ = u.name"), 0);
}

#[test]
fn an_old_unknown_use_does_not_hide_a_new_one() {
    let old = "func old() string { o := load(); return o.name }\n\n";
    let new = "func f(u User) string { return u.name }";
    assert_added(old, new, 1);
    // A new table in reach of the old use proves it other in every version.
    let tests = "var tests = []struct{ name string }{{name: \"a\"}}\n\n";
    assert_added(old, &format!("{tests}{new}"), 1);
}

/// `User` loses the method `Name` while `code` is added to `app/use.go`.
#[track_caller]
fn assert_method(code: &str, uses: usize) {
    let without = "package p\n\ntype User struct{ id int }\n";
    let with = format!("{without}\nfunc (u User) Name() string {{ return \"\" }}\n");
    let base = "package app\n\nfunc keep() {}\n\n";
    let adding = format!("{base}{code}\n");
    let files = [
        ("p/user.go", &*with, without, &*with, without),
        ("app/use.go", base, base, &*adding, &*adding),
    ];
    assert_uses(&files, "Name", "app/use.go", uses);
}

#[test]
fn a_data_field_does_not_hide_a_call_of_a_removed_method() {
    let test = |field: &str, body: &str| {
        format!("func f() {{\n\tfor _, tc := range []struct{{ {field} }}{{}} {{\n\t\tu := load(tc)\n\t\t{body}\n\t}}\n}}")
    };
    assert_method(&test("Name string", "_ = u.Name()"), 1);
    assert_method(&test("Name string", "_ = tc.Name"), 0);
    assert_method(&test("Name func() string", "_ = tc.Name()"), 0);
}

#[test]
fn a_struct_of_an_imported_package_is_in_reach_if_the_field_is_exported() {
    let field = |name: &str| {
        let without = "package p\n\ntype User struct {\n\tid int\n}\n";
        let with = without.replace("}", &format!("\t{name} string\n}}"));
        let case = format!("package cases\n\ntype Case struct{{ {name} string }}\n");
        let base = "package app\n\nimport \"example.com/m/cases\"\n\nfunc keep() {}\n";
        let adding = format!("{base}\nfunc f() {{ c := cases.Load(); _ = c.{name} }}\n");
        let files = [
            ("p/user.go", &*with, without, &*with, without),
            ("cases/cases.go", "", "", &*case, &*case),
            ("app/use.go", base, base, &*adding, &*adding),
        ];
        let uses = usize::from(name == "name");
        assert_uses(&files, name, "app/use.go", uses);
    };
    field("Name");
    field("name");
}

/// `User` of the package `p` loses `Name` while the package `q` gets `code`,
/// and `r` has a `T` with a `Name` of its own.
#[track_caller]
fn assert_imported(code: &str, uses: usize) {
    let [with, without] = [WITH, WITHOUT].map(|t| t.replace("name", "Name"));
    let own = "package r\n\ntype T struct{ Name string }\n\ntype U struct{ T }\n";
    let base = "package q\n\nimport (\n\t\"example.com/m/p\"\n\t\"example.com/m/r\"\n\t\"example.com/x/z\"\n)\n\nfunc keep() {}\n\n";
    let adding = format!("{base}{code}\n");
    let files = [
        ("p/user.go", &*with, &*without, &*with, &*without),
        ("r/own.go", "", "", own, own),
        ("q/use.go", base, base, &*adding, &*adding),
    ];
    assert_uses(&files, "Name", "q/use.go", uses);
}

/// The forms that show the type `ty` of a local `u`.
fn locals(ty: &str) -> [String; 9] {
    [
        format!("u := {ty}{{}}"),
        format!("u := &{ty}{{}}"),
        format!("u := new({ty})"),
        format!("var u = {ty}{{}}"),
        format!("var u = &{ty}{{}}"),
        format!("var u = new({ty})"),
        format!("var u {ty}"),
        format!("var u *{ty}"),
        format!("n, u := 1, {ty}{{}}; _ = n"),
    ]
}

#[test]
fn a_local_of_an_imported_struct_that_lost_the_field_is_found() {
    for local in locals("p.User").iter().chain(&locals("p.User[int]")) {
        let f = format!("func f() string {{ {local}; return u.Name }}");
        assert_imported(&f, 1);
        // Another struct with the field, at package level.
        assert_imported(&format!("type T struct{{ Name string }}\n\n{f}"), 1);
        // A table in the same function, before and around the use.
        let table = "[]struct{ Name string }{{Name: \"a\"}}";
        assert_imported(
            &format!("func f() {{\n\ttests := {table}\n\t{local}\n\t_, _ = tests[0].Name, u.Name\n}}"),
            1,
        );
        assert_imported(
            &format!("func f() {{\n\tfor _, tc := range {table} {{\n\t\t{local}\n\t\t_, _ = tc.Name, u.Name\n\t}}\n}}"),
            1,
        );
    }
}

#[test]
fn a_local_of_another_imported_struct_is_fine() {
    // Of a package of the merge that has the field, and of one outside it.
    for local in locals("r.T").iter().chain(&locals("z.T")) {
        assert_imported(&format!("func f() string {{ {local}; return u.Name }}"), 0);
    }
    assert_imported("func f() any { return []r.T{{Name: \"a\"}} }", 0);
    assert_imported("func f(t *r.T) string { return t.Name }", 0);
    // `U` declares no field of the name: it may embed the struct that lost it.
    assert_imported("func f() string { u := r.U{}; return u.Name }", 1);
}

#[test]
fn hostile_texts_do_not_panic() {
    let deep = format!(
        "var x = {}T{}{}{}",
        "[]".repeat(60),
        "{".repeat(60),
        "name: 1",
        "}".repeat(60)
    );
    for code in [
        "var x = T{}",
        "var x = []T{{}, {}}",
        "var x = [][]T{{{name: 1}}, {}}",
        "var x = T{{name: 1}}",
        "var x = struct{ name int }{{name: 1}}",
        "var x = map[T]T{{name: 1}: {name: 1}}",
        "var x, y = f()",
        "func f() { x := new(); _ = x.name }",
        "func f() { x := new(p.); _ = x.name }",
        "func f() { x := p.User{; _ = x.name }",
        "func f() { a, b := new(T), 1, 2; _ = a.name }",
        "var x = []T{name: {name: 1}}",
        "type T struct{ name",
        &deep,
    ] {
        let base = USE;
        let adding = format!("{base}{code}\n");
        for merged in [adding.as_str(), ""] {
            let files = [
                ("p/user.go", WITH, WITHOUT, WITH, WITHOUT),
                ("p/use.go", base, base, &adding, merged),
            ];
            for side in [MergeSide::Ours, MergeSide::Theirs] {
                findings(&files, side);
            }
        }
        // The file with the struct is deleted.
        let files = [
            ("p/user.go", WITH, "", WITH, ""),
            ("p/use.go", base, base, &adding, &adding),
        ];
        findings(&files, MergeSide::Ours);
    }
}
