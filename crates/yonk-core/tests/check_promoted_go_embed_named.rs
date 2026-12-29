//! One side turns the embedded struct `O` of a Go struct `K` into a named
//! field, or removes it, while the other side adds a use of a field or method
//! that `K` only had from `O` (bead yonk-1lp83.397). Git merges these clean,
//! and the result does not compile.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// struct and on the side that adds the use.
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

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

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

/// Every finding, of any kind, when `side` changes the struct.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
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
    check_merge(&versions)
}

/// What the finding says the side did to `K`.
const TURNED: &str = "turned the embedded `O` of `K` into the field `P`";
const REMOVED: &str = "removed the embedded `O` of `K`";

/// Check that the merge gives one finding, in `path`, in both side orders:
/// `did` to the struct, and `names` used on it. `yonk check` exits 2 for it.
fn reported(name: &str, files: &[File], path: &str, did: &str, names: &[&str]) {
    let texts = texts(name, files);
    for side in SIDES {
        let (changer, user) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let list: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: format!("K.{}", names[0]),
            side: Some(side),
            message: format!(
                "{changer} {did}, but {user} uses {} on it, which the merge kept",
                list.join(", ")
            ),
        };
        assert_eq!(findings(files, &texts, side), [want], "{name} ({side:?})");
    }
}

fn silent(name: &str, files: &[File]) {
    let texts = texts(name, files);
    for side in SIDES {
        assert_eq!(findings(files, &texts, side), [], "{name} ({side:?})");
    }
}

/// Git's merged texts, after checking that every version parses.
fn texts(name: &str, files: &[File]) -> Vec<String> {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        if Language::from_path(Path::new(f.path)).is_none() {
            continue;
        }
        for src in [&f.base, &f.shape, &f.user, m] {
            let parsed = parse_entities(Language::Go, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    merged
}

const O: &str = "type O struct{ N int }\n\nfunc (O) Run() {}\n";
const A: &str = "a/a.go";
const U: &str = "u/u.go";

fn go_mod() -> File {
    same("go.mod", "module m\n\ngo 1.21\n")
}

/// `a/a.go` with `rest` after its package clause, and `K` with the lines
/// `old`, which one side turns into `new`.
fn outer_with(rest: &str, old: &str, new: &str) -> File {
    let text = |fields: &str| format!("package a\n\n{rest}\ntype K struct {{\n{fields}}}\n");
    file(A, &text(old), &text(new), &text(old))
}

fn outer(old: &str, new: &str) -> File {
    outer_with(O, old, new)
}

/// The change of the bead: `O` becomes `P O`.
fn named() -> File {
    outer("\tO\n", "\tP O\n")
}

/// `u/u.go`, where the other side adds `body` at the end.
fn user(body: &str) -> File {
    let base = "package u\n\nimport \"m/a\"\n\nvar Z a.K\n";
    file(U, base, base, &format!("{base}\n{body}\n"))
}

fn merge(outer: File, body: &str) -> Vec<File> {
    vec![go_mod(), outer, user(body)]
}

const FIELD: &str = "func F() int { return Z.N }";
const METHOD: &str = "func F() { Z.Run() }";
const PARAM: &str = "func F(k a.K) int { return k.N }";

#[test]
fn the_cases_of_the_bead_are_reported() {
    reported("promoted-field", &merge(named(), FIELD), U, TURNED, &["N"]);
    let files = merge(named(), METHOD);
    reported("promoted-method", &files, U, TURNED, &["Run"]);
    reported("promoted-param", &merge(named(), PARAM), U, TURNED, &["N"]);
}

#[test]
fn other_changes_of_the_struct_are_reported() {
    let removed = outer("\tO\n\tA int\n", "\tA int\n");
    reported("removed", &merge(removed, FIELD), U, REMOVED, &["N"]);
    let pointer = outer("\t*O\n", "\tP *O\n");
    reported("pointer", &merge(pointer, METHOD), U, TURNED, &["Run"]);
    // An older field of the type did not take its place.
    let older = outer("\tO\n\tQ O\n", "\tQ O\n");
    reported("older field", &merge(older, FIELD), U, REMOVED, &["N"]);
    let lock = outer_with(
        &format!("import \"sync\"\n\n{O}"),
        "\tsync.Mutex\n\tO\n",
        "\tsync.Mutex\n\tP O\n",
    );
    reported("mutex", &merge(lock, FIELD), U, TURNED, &["N"]);
    let other = outer_with(
        &format!("{O}\ntype Q struct{{ M int }}\n"),
        "\tQ\n\tO\n",
        "\tQ\n\tP O\n",
    );
    reported("other embed", &merge(other, FIELD), U, TURNED, &["N"]);
    let private = outer_with("type o struct{ N int }\n", "\to\n", "\tP o\n");
    let did = "turned the embedded `o` of `K` into the field `P`";
    reported("unexported O", &merge(private, FIELD), U, did, &["N"]);
}

#[test]
fn every_value_with_a_written_type_is_read() {
    let cases = [
        ("pointer", "func F(k *a.K) int { return k.N }"),
        ("local", "func F() int {\n\tvar k a.K\n\treturn k.N\n}"),
        (
            "local group",
            "func F() int {\n\tvar (\n\t\ti int\n\t\tk a.K\n\t)\n\treturn k.N + i\n}",
        ),
        (
            "used in a closure",
            "func F(k a.K) func() int {\n\treturn func() int { return k.N }\n}",
        ),
        ("assigned", "func F(k *a.K) { k.N = 1 }"),
        ("new variable", "var Y *a.K\n\nfunc F() int { return Y.N }"),
    ];
    for (name, body) in cases {
        reported(name, &merge(named(), body), U, TURNED, &["N"]);
    }
    let both = "func F(k a.K) int {\n\tk.Run()\n\treturn k.N + Z.N\n}";
    reported("two", &merge(named(), both), U, TURNED, &["N", "Run"]);

    let base = "package a\n";
    let text = "package a\n\nfunc (k *K) F() int { return k.N }\n";
    let files = [go_mod(), named(), file("a/b.go", base, base, text)];
    reported("receiver", &files, "a/b.go", TURNED, &["N"]);
    let base = "package u\n";
    let files = [
        go_mod(),
        named(),
        user(""),
        file("u/v.go", base, base, &format!("{base}\n{FIELD}\n")),
    ];
    reported("variable elsewhere", &files, "u/v.go", TURNED, &["N"]);
    let text = "package u\n\nimport b \"m/a\"\n\nfunc F(k b.K) int { return k.N }\n";
    let files = [go_mod(), named(), file(U, base, base, text)];
    reported("import alias", &files, U, TURNED, &["N"]);
}

/// `K` still has the name: its own, or from another embedded type.
#[test]
fn a_name_the_struct_still_has_is_silent() {
    let method = format!("{O}\nfunc (K) Run() {{}}\n");
    let own_method = outer_with(&method, "\tO\n", "\tP O\n");
    silent("own method", &merge(own_method, METHOD));
    silent("own field", &merge(outer("\tO\n\tN int\n", "\tP O\n\tN int\n"), FIELD));
    silent("new field", &merge(outer("\tO\n", "\tN O\n"), "func F() { _ = Z.N }"));
    let mut files = merge(named(), METHOD);
    let text = "package a\n\nfunc (k *K) Run() {}\n";
    files.push(file("a/k.go", "package a\n", text, "package a\n"));
    silent("own method in another file", &files);
    let alias = format!("{O}\ntype L = K\n\nfunc (L) Run() {{}}\n");
    silent("method of an alias", &merge(outer_with(&alias, "\tO\n", "\tP O\n"), METHOD));
    let q = format!("{O}\ntype Q struct{{ N int }}\n");
    silent("from a new embed", &merge(outer_with(&q, "\tO\n", "\tP O\n\tQ\n"), FIELD));
}

#[test]
fn another_embed_that_is_not_known_is_silent() {
    let rest = [
        ("not in the merge", "", "\tQ\n"),
        ("embeds another", "type R struct{ M int }\n\ntype Q struct{ R }\n", "\tQ\n"),
        ("interface", "type Q interface{ M() }\n", "\tQ\n"),
        ("alias", "type R struct{ M int }\n\ntype Q = R\n", "\tQ\n"),
    ];
    for (name, rest, embed) in rest {
        let old = format!("{embed}\tO\n");
        let new = format!("{embed}\tP O\n");
        let outer = outer_with(&format!("{O}\n{rest}"), &old, &new);
        silent(name, &merge(outer, FIELD));
    }
    let import = format!("import \"time\"\n\n{O}");
    let outer = outer_with(&import, "\ttime.Time\n\tO\n", "\ttime.Time\n\tP O\n");
    silent("another package", &merge(outer, FIELD));
}

#[test]
fn an_embedded_type_that_is_not_known_is_silent() {
    let cases = [
        ("not in the merge", "", "O"),
        ("alias", "type R struct{ N int }\n\ntype O = R\n", "O"),
        ("generic", "type O[T any] struct{ N T }\n", "O[int]"),
        ("another package", "import \"m/b\"\n", "b.O"),
    ];
    for (name, rest, ty) in cases {
        let outer = outer_with(rest, &format!("\t{ty}\n"), &format!("\tP {ty}\n"));
        silent(name, &merge(outer, FIELD));
    }
    let interface = outer_with("type O interface{ Run() }\n", "\tO\n", "\tP O\n");
    silent("interface", &merge(interface, METHOD));
    let deeper = "type R struct{ N int }\n\ntype O struct{ R }\n";
    silent("deeper", &merge(outer_with(deeper, "\tO\n", "\tP O\n"), FIELD));
}

#[test]
fn a_value_that_is_not_clear_is_silent() {
    let cases = [
        ("inferred", "func get() a.K { return Z }\n\nfunc F() int {\n\tk := get()\n\treturn k.N\n}"),
        ("literal", "func F() int {\n\tk := a.K{}\n\treturn k.N\n}"),
        ("hidden by :=", "type T struct{ N int }\n\nfunc F() int {\n\tZ := T{}\n\treturn Z.N\n}"),
        (
            "parameter hidden by :=",
            "type T struct{ N int }\n\nfunc F(k a.K) int {\n\t_ = k\n\t{\n\t\tk := T{}\n\t\treturn k.N\n\t}\n}",
        ),
        (
            "hidden by a closure's parameter",
            "type T struct{ N int }\n\nfunc F() {\n\t_ = func(Z T) int { return Z.N }\n}",
        ),
        (
            "hidden by range",
            "type T struct{ N int }\n\nfunc F(ts []T) (n int) {\n\tfor _, Z := range ts {\n\t\tn += Z.N\n\t}\n\treturn\n}",
        ),
        (
            "outside the local's block",
            "type T struct{ N int }\n\nvar k T\n\nfunc F() int {\n\t{\n\t\tvar k a.K\n\t\t_ = k\n\t}\n\treturn k.N\n}",
        ),
        (
            "before the local",
            "type T struct{ N int }\n\nvar k T\n\nfunc F() int {\n\tn := k.N\n\tvar k a.K\n\t_ = k\n\treturn n\n}",
        ),
        (
            "hidden package",
            "type T struct{ N int }\n\nfunc F(a T) int { return a.N }",
        ),
        (
            "generic function",
            "func F[T any](k a.K) int { return k.N }",
        ),
    ];
    for (name, body) in cases {
        silent(name, &merge(named(), body));
    }
    let base = "package a\n";
    let text = "package a\n\nfunc F() int {\n\ttype K struct{ N int }\n\tvar k K\n\treturn k.N\n}\n";
    let files = [go_mod(), named(), file("a/b.go", base, base, text)];
    silent("local type", &files);
}

#[test]
fn a_use_the_merge_did_not_break_is_silent() {
    // The side that changed `K` still has the use: it gets `N` from elsewhere,
    // or was broken before the merge.
    let mut own = merge(named(), FIELD);
    let base = "package u\n";
    own.push(file("u/v.go", base, "package u\n\nfunc G() int { return Z.N }\n", base));
    silent("the changing side uses it", &own);

    let mut both = merge(named(), FIELD);
    both[1].user = both[1].shape.clone();
    silent("both sides changed the struct", &both);

    let mut one = merge(named(), FIELD);
    one[1].user = one[1].base.clone();
    one[2].shape = one[2].user.clone();
    one[2].user = one[2].base.clone();
    silent("both on one side", &one);

    let mut unchanged = merge(named(), FIELD);
    unchanged[1].shape = unchanged[1].base.clone();
    silent("no change of the struct", &unchanged);
    silent("now a pointer", &merge(outer("\tO\n", "\t*O\n"), FIELD));
    silent("not a name of O", &merge(outer("\tO\n\tA int\n", "\tP O\n\tA int\n"), "func F() int { return Z.A }"));
    silent("through the new field's struct", &merge(named(), "func F(o a.O) int { return o.N }"));

    // `n` was never visible in another package.
    let small = outer_with("type O struct{ n int }\n", "\tO\n", "\tP O\n");
    silent("unexported", &merge(small, "func F() int { return Z.n }"));
}

#[test]
fn a_struct_that_only_moved_is_silent() {
    let k = "\ntype K struct {\n\tO\n}\n";
    let head = format!("package a\n\n{O}");
    let with = format!("{head}{k}");
    let mut files = merge(file(A, &with, &head, &with), FIELD);
    files.push(file("a/k.go", "package a\n", &format!("package a\n{k}"), "package a\n"));
    silent("moved", &files);
}

#[test]
fn files_that_are_not_in_every_build_are_silent() {
    let tag = |f: &File| {
        let tag = |s: &str| format!("//go:build linux\n\n{s}");
        file(f.path, &tag(&f.base), &tag(&f.shape), &tag(&f.user))
    };
    for i in [1, 2] {
        let mut files = merge(named(), FIELD);
        files[i] = tag(&files[i]);
        silent("build tag", &files);
    }
    let mut files = merge(named(), FIELD);
    files[1].path = "a/a_windows.go";
    silent("file name", &files);
    // Only the tests of `a` see the method.
    let test = "package a\n\nfunc (O) Help() {}\n";
    let mut files = merge(named(), "func F() { Z.Help() }");
    files.push(same("a/a_test.go", test));
    silent("method in a test file", &files);
}

/// A syntax error in the file of the struct or of the use.
#[test]
fn a_file_with_a_syntax_error_is_silent() {
    for i in [1, 2] {
        let mut files = merge(named(), FIELD);
        let broken = |s: &str| s.replacen("\n\n", "\n\nfunc (\n\n", 1);
        let f = &files[i];
        files[i] = file(f.path, &broken(&f.base), &broken(&f.shape), &broken(&f.user));
        assert!(parse_entities(Language::Go, &files[i].base).is_err());
        let merged: Vec<String> = files.iter().map(|f| merged("syntax error", f)).collect();
        for side in SIDES {
            assert_eq!(findings(&files, &merged, side), [], "{i} ({side:?})");
        }
    }
}
