//! A new Go import of a package directory the other side moved or deleted
//! (bead yonk-geqe0).
use std::cell::RefCell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
    MAX_FILE_BYTES,
};
use yonk_core::line::{merge_lines, Labels};

const GO_MOD: &str = "module m\n\ngo 1.22\n";
const OLD: &str = "package old\n\nfunc A() int { return 1 }\n";
const NEW: &str = "package nw\n\nfunc A() int { return 1 }\n";
const USER: &str = "package c\n\nimport \"m/old\"\n\nfunc B() int { return old.A() }\n";

/// One file: its path, and its text in base, on the side that moves the
/// package and on the side that adds the import (`""`: no such file).
#[derive(Clone)]
struct File {
    path: String,
    base: String,
    mover: String,
    adder: String,
}

fn file(path: &str, base: &str, mover: &str, adder: &str) -> File {
    let [path, base, mover, adder] = [path, base, mover, adder].map(str::to_string);
    File {
        path,
        base,
        mover,
        adder,
    }
}

fn same(path: &str, text: &str) -> File {
    file(path, text, text, text)
}

/// A file only the moving side deletes.
fn deleted(path: &str, text: &str) -> File {
    file(path, text, "", text)
}

/// A file only the moving side adds.
fn moved_to(path: &str, text: &str) -> File {
    file(path, "", text, "")
}

/// A file only the importing side adds.
fn added(path: &str, text: &str) -> File {
    file(path, "", "", text)
}

/// The bead's case, with `c/b.go` as given.
fn moved(user: &str) -> Vec<File> {
    vec![
        deleted("old/a.go", OLD),
        moved_to("nw/a.go", NEW),
        added("c/b.go", user),
    ]
}

/// A `c/b.go` with this import spec and this body of `B`.
fn user(spec: &str, body: &str) -> String {
    format!("package c\n\nimport {spec}\n\nfunc B() int {{ {body} }}\n")
}

fn with(mut files: Vec<File>, more: impl IntoIterator<Item = File>) -> Vec<File> {
    files.extend(more);
    files
}

/// The repository's unchanged files, recording what is read.
struct Repo<'a> {
    files: &'a [(&'a str, &'a str)],
    reads: RefCell<Vec<String>>,
}

impl<'a> Repo<'a> {
    fn new(files: &'a [(&'a str, &'a str)]) -> Self {
        let reads = RefCell::default();
        Repo { files, reads }
    }

    fn asked_late(&self) -> bool {
        self.reads.borrow().iter().any(|p| p.ends_with("go.work"))
    }
}

impl RepoFiles for Repo<'_> {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.reads.borrow_mut().extend_from_slice(paths);
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// The findings with the moving side as ours, then as theirs.
fn run(name: &str, files: &[File], repo: Option<&Repo>) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|mover| {
        let texts: Vec<[&str; 3]> = files
            .iter()
            .map(|f| match mover {
                MergeSide::Ours => [&f.base, &f.mover, &f.adder],
                MergeSide::Theirs => [&f.base, &f.adder, &f.mover],
            })
            .map(|t| t.map(String::as_str))
            .collect();
        let merged: Vec<String> = texts
            .iter()
            .map(|[base, ours, theirs]| {
                let m = merge_lines(base, ours, theirs, &Labels::default());
                assert!(m.is_clean(), "{name}: conflicts\n{}", m.text);
                m.text
            })
            .collect();
        let versions: Vec<FileVersions> = files
            .iter()
            .zip(&texts)
            .zip(&merged)
            .map(|((f, [base, ours, theirs]), merged)| FileVersions {
                path: &f.path,
                base,
                ours,
                theirs,
                merged,
            })
            .collect();
        let found = match repo {
            Some(repo) => check_merge_in(&versions, repo),
            None => check_merge(&versions),
        };
        (mover, found)
    })
}

/// The one finding, with `names` as the message lists them. `yonk check` exits
/// 2 for every kind but `BothEdited`.
fn finding(
    mover: MergeSide,
    names: &str,
    path: &str,
    import: &str,
    to: Option<&str>,
) -> Finding {
    let (x, y) = match mover {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    let what = match to {
        Some(to) => format!("moved {names} from `{import}` to `{to}`"),
        None => format!("deleted {names} from `{import}`"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::BrokenReference,
        symbol: import.to_string(),
        side: Some(mover),
        message: format!("{x} {what}, but {y} added an import of `{import}`"),
    }
}

/// Exactly the one finding in both side orders, with `go.mod` unchanged in
/// the repository.
fn assert_found(
    name: &str,
    files: &[File],
    names: &str,
    path: &str,
    import: &str,
    to: Option<&str>,
) {
    assert_found_in(&[("go.mod", GO_MOD)], name, files, names, path, import, to);
}

/// [`assert_found`] with these unchanged files in the repository.
fn assert_found_in(
    repo: &[(&str, &str)],
    name: &str,
    files: &[File],
    names: &str,
    path: &str,
    import: &str,
    to: Option<&str>,
) {
    let repo = Repo::new(repo);
    for (mover, found) in run(name, files, Some(&repo)) {
        assert_eq!(found, [finding(mover, names, path, import, to)], "{name}");
    }
    assert!(repo.asked_late(), "{name}: go.work was not looked for");
}

/// No finding at all, in both side orders.
fn assert_quiet(name: &str, files: &[File], repo: &[(&str, &str)]) {
    let repo = Repo::new(repo);
    for (mover, found) in run(name, files, Some(&repo)) {
        assert_eq!(found, [], "{name}, {mover:?} moves");
    }
}

/// No finding from this check. Others may still report that the used name
/// itself is gone, which is true in these cases.
fn assert_not_ours(name: &str, files: &[File], repo: &[(&str, &str)]) {
    let repo = Repo::new(repo);
    for (mover, found) in run(name, files, Some(&repo)) {
        let ours = |f: &Finding| f.message.contains("added an import of");
        assert!(!found.iter().any(ours), "{name}, {mover:?}: {found:?}");
    }
}

#[test]
fn reports_the_beads_example() {
    assert_found("example", &moved(USER), "`A`", "c/b.go", "m/old", Some("m/nw"));
    let repo = [("go.mod", GO_MOD)];
    let [_, (_, found)] = run("example", &moved(USER), Some(&Repo::new(&repo)));
    assert_eq!(
        found[0].message,
        "theirs moved `A` from `m/old` to `m/nw`, but ours added an import of `m/old`"
    );
}

#[test]
fn reports_every_form_of_import() {
    let body = "return old.A()";
    let mut existing = moved(USER);
    let before = "package c\n\nfunc B() int { return 1 }\n";
    existing[2] = file("c/b.go", before, before, USER);
    let cases = [
        ("alias", moved(&user("p \"m/old\"", "return p.A()"))),
        (
            "grouped",
            moved(&user("(\n\t\"fmt\"\n\n\t\"m/old\"\n)", body)),
        ),
        ("raw string", moved(&user("`m/old`", body))),
        ("existing file", existing),
        (
            "a local of the same name elsewhere",
            moved(&format!("{USER}\nfunc C(old T) int {{ return old.X }}\n")),
        ),
    ];
    for (name, files) in cases {
        assert_found(name, &files, "`A`", "c/b.go", "m/old", Some("m/nw"));
    }
}

#[test]
fn reports_one_finding_for_all_the_names_used() {
    let more = "\ntype T struct{}\n";
    let mut files = moved(&format!("{USER}\nvar V old.T\n"));
    files[0] = deleted("old/a.go", &format!("{OLD}{more}"));
    files[1] = moved_to("nw/a.go", &format!("{NEW}{more}"));
    assert_found("one file", &files, "`A` and `T`", "c/b.go", "m/old", Some("m/nw"));

    files[0] = deleted("old/a.go", OLD);
    files[1] = moved_to("nw/a.go", NEW);
    files.push(deleted("old/t.go", &format!("package old\n{more}")));
    files.push(moved_to("nw/t.go", &format!("package nw\n{more}")));
    assert_found("two files", &files, "`A` and `T`", "c/b.go", "m/old", Some("m/nw"));
}

#[test]
fn reports_in_a_nested_module() {
    let mut files = moved(&USER.replace("m/old", "m/svc/old"));
    for f in &mut files {
        f.path = format!("svc/{}", f.path);
    }
    files.push(same("svc/go.mod", "module m/svc\n\ngo 1.22\n"));
    let to = Some("m/svc/nw");
    assert_found("nested", &files, "`A`", "svc/c/b.go", "m/svc/old", to);
}

#[test]
fn reports_a_package_deleted_or_split() {
    let mut files = moved(USER);
    files.remove(1);
    assert_found("deleted", &files, "`A`", "c/b.go", "m/old", None);

    let files = with(moved(USER), [moved_to("nx/a.go", NEW)]);
    assert_found("two homes", &files, "`A`", "c/b.go", "m/old", None);
}

/// A deleted package whose `New` another package of the merge declares too,
/// so no other check has anything to say.
fn shared_name() -> Vec<File> {
    let other = "package other\n\nfunc New() int { return 1 }\n";
    vec![
        deleted("old/a.go", "package old\n\nfunc New() int { return 1 }\n"),
        file("other/o.go", other, &format!("{other}\nvar X = 1\n"), other),
        added("c/b.go", &user("\"m/old\"", "return old.New()")),
    ]
}

#[test]
fn reports_a_name_another_package_declares_too() {
    assert_found("shared", &shared_name(), "`New`", "c/b.go", "m/old", None);
}

#[test]
fn lists_two_names_and_a_count_when_many_are_used() {
    let four = "\nfunc C() int { return 1 }\n\nfunc D() int { return 1 }\n\nfunc E() int { return 1 }\n";
    let mut files = moved(&user("\"m/old\"", "return old.A() + old.C() + old.D()"));
    files[0] = deleted("old/a.go", &format!("{OLD}{four}"));
    files[1] = moved_to("nw/a.go", &format!("{NEW}{four}"));
    let to = Some("m/nw");
    let names = "`A`, `C` and `D`";
    assert_found("three", &files, names, "c/b.go", "m/old", to);
    let body = "return old.A() + old.C() + old.D() + old.E()";
    files[2] = added("c/b.go", &user("\"m/old\"", body));
    let names = "`A`, `C` and 2 more";
    assert_found("four", &files, names, "c/b.go", "m/old", to);
}

/// An unchanged file the merge doesn't show keeps the package alive, but the
/// name used is gone: the merge is broken, and the message must not say that
/// the package was moved or deleted.
#[test]
fn never_says_the_package_is_gone_when_an_unseen_file_may_be_left() {
    let keep = "package old\n\nfunc K() int { return 1 }\n";
    let repo = [("go.mod", GO_MOD), ("old/keep.go", keep)];
    let cases = [
        ("moved", moved(USER), "`A`", Some("m/nw")),
        ("shared", shared_name(), "`New`", None),
    ];
    for (name, files, names, to) in cases {
        assert_found_in(&repo, name, &files, names, "c/b.go", "m/old", to);
        for (_, found) in run(name, &files, Some(&Repo::new(&repo))) {
            let package = |f: &Finding| f.message.contains("package");
            assert!(!found.iter().any(package), "{name}: {found:?}");
        }
    }
    // A name of the unseen file as well: the import is not ours to judge.
    let both = user("\"m/old\"", "return old.A() + old.K()");
    assert_not_ours("both", &moved(&both), &repo);
}

#[test]
fn quiet_for_an_import_outside_the_module() {
    let outside = user("\"other.com/old\"", "return old.New()");
    let mut files = shared_name();
    files[2] = added("c/b.go", &outside);
    assert_quiet("other.com/old", &files, &[("go.mod", GO_MOD)]);
    files[2] = added("c/b.go", &outside.replace("other.com/old", "m/older"));
    assert_quiet("m/older", &files, &[("go.mod", GO_MOD)]);
}

#[test]
fn quiet_when_the_directory_may_still_have_a_go_file() {
    let uses_b = user("\"m/old\"", "return old.B()");
    let unseen = "package old\n\nfunc B() int { return 1 }\n";
    for path in ["old/b.go", "old/doc.go", "old/old.go"] {
        let repo = [("go.mod", GO_MOD), (path, unseen)];
        assert_quiet(path, &moved(&uses_b), &repo);
    }
    for path in ["old/doc.go", "old/old.go"] {
        let repo = [("go.mod", GO_MOD), (path, "package old\n")];
        assert_quiet(path, &shared_name(), &repo);
    }
    // Another check may still say that `A` itself is gone.
    let repo = [("go.mod", GO_MOD), ("old/doc.go", "package old\n")];
    assert_not_ours("moved but for doc.go", &moved(USER), &repo);
    for left in [
        same("old/b.go", unseen),
        added("old/b.go", unseen),
        moved_to("old/b.go", unseen),
        same("old/a_test.go", "package old\n"),
        moved_to("old", "nw"),
    ] {
        let name = left.path.clone();
        let files = with(shared_name(), [left]);
        assert_quiet(&name, &files, &[("go.mod", GO_MOD)]);
    }
}

#[test]
fn quiet_when_go_mod_may_map_the_import_elsewhere() {
    for lines in [
        "replace m/old => ../old\n",
        "replace (\n\tm/old v1.0.0 => ../old\n)\n",
        "ignore ./c\n",
        "require m/old v1.0.0\n",
        "require (\n\t\"m/old\" v1.0.0 // indirect\n)\n",
    ] {
        let text = format!("{GO_MOD}\n{lines}");
        assert_quiet(lines, &shared_name(), &[("go.mod", &text)]);
        // Only one side adds it.
        let files = with(shared_name(), [file("go.mod", GO_MOD, &text, GO_MOD)]);
        assert_quiet(lines, &files, &[]);
    }
    let unrelated = format!("{GO_MOD}\nrequire x.y/old v1.0.0 // not a replace\n");
    let files = with(shared_name(), [same("go.mod", &unrelated)]);
    assert_found("unrelated", &files, "`New`", "c/b.go", "m/old", None);
}

#[test]
fn quiet_when_the_module_is_uncertain() {
    assert_quiet("no go.mod", &shared_name(), &[]);
    let work = [("go.mod", GO_MOD), ("go.work", "go 1.22\n")];
    assert_quiet("go.work", &shared_name(), &work);
    let files = with(shared_name(), [moved_to("go.work", "go 1.22\n")]);
    assert_quiet("new go.work", &files, &[("go.mod", GO_MOD)]);
    for dir in ["old", "c"] {
        let nested = format!("{dir}/go.mod");
        let repo = [("go.mod", GO_MOD), (nested.as_str(), "module n\n")];
        assert_quiet(&nested, &shared_name(), &repo);
    }
    let renamed = file("go.mod", GO_MOD, "module n\n\ngo 1.22\n", GO_MOD);
    assert_quiet("renamed module", &with(shared_name(), [renamed]), &[]);
}

#[test]
fn quiet_when_the_use_is_uncertain() {
    let shadowed = "old := T{}\n\treturn old.New()";
    for text in [
        user("_ \"m/old\"", "return 1"),
        user(". \"m/old\"", "return New()"),
        user("\"m/old\"", shadowed),
        user("\"m/old\"", "return old.New() + old.Unknown()"),
        format!("//go:build ignore\n\n{}", shared_name()[2].adder),
        format!("{}\nfunc {{\n", shared_name()[2].adder),
        format!(
            "{}\n// {}\n",
            shared_name()[2].adder,
            "x".repeat(MAX_FILE_BYTES)
        ),
        "package c\n\n// See \"m/old\".\nvar X = \"m/old\"\n".to_string(),
    ] {
        let mut files = shared_name();
        files[2] = added("c/b.go", &text);
        let name = text.get(..60).unwrap_or(&text);
        assert_not_ours(name, &files, &[("go.mod", GO_MOD)]);
    }
    for path in ["c/b_linux.go", "c/testdata/b.go", "vendor/c/b.go"] {
        let mut files = shared_name();
        files[2].path = path.to_string();
        assert_quiet(path, &files, &[("go.mod", GO_MOD)]);
    }
}

#[test]
fn quiet_when_the_deleted_package_is_uncertain() {
    let old = shared_name()[0].base.clone();
    for (path, text) in [
        ("old/a_linux.go", old.clone()),
        ("old/a.go", format!("//go:build linux\n\n{old}")),
        ("old/a.go", old.replacen("\n\n", "\n\nimport \"C\"\n\n", 1)),
        ("old/a.go", old.replace("package old", "package main")),
        ("old/a.go", format!("{old}\nfunc {{\n")),
    ] {
        let mut files = shared_name();
        files[0] = deleted(path, &text);
        assert_quiet(&text, &files, &[("go.mod", GO_MOD)]);
    }
    let files = with(shared_name(), [deleted("old/b.go", "package older\n")]);
    assert_quiet("two packages", &files, &[("go.mod", GO_MOD)]);
}

/// A build step may write a deleted generated file again, unless its names
/// have a new home.
#[test]
fn a_generated_package_counts_only_when_it_moved() {
    let mark = "// Code generated by gen. DO NOT EDIT.\n\n";
    let mut files = shared_name();
    files[0] = deleted("old/a.go", &format!("{mark}{}", files[0].base));
    assert_quiet("deleted", &files, &[("go.mod", GO_MOD)]);

    let mut files = moved(USER);
    files[0] = deleted("old/a.go", &format!("{mark}{OLD}"));
    files[1] = moved_to("nw/a.go", &format!("{mark}{NEW}"));
    assert_found("moved", &files, "`A`", "c/b.go", "m/old", Some("m/nw"));
}

#[test]
fn without_a_repository_go_mod_must_be_in_the_merge() {
    let files = with(moved(USER), [same("go.mod", GO_MOD)]);
    for (mover, found) in run("go.mod", &files, None) {
        let expected = finding(mover, "`A`", "c/b.go", "m/old", Some("m/nw"));
        assert_eq!(found, [expected]);
    }
    for (mover, found) in run("no go.mod", &moved(USER), None) {
        let ours = |f: &Finding| f.message.contains("added an import of");
        assert!(!found.iter().any(ours), "{mover:?}: {found:?}");
    }
}

#[test]
fn quiet_when_one_side_did_both_or_it_was_broken_before() {
    let repo = [("go.mod", GO_MOD)];
    let mut one_side = shared_name();
    let user = one_side[2].adder.clone();
    one_side[2] = moved_to("c/b.go", &user);
    assert_quiet("one side", &one_side, &repo);

    let mut in_base = shared_name();
    in_base[2] = file("c/b.go", &user, &user, &format!("{user}\nvar X = 1\n"));
    assert_quiet("already in base", &in_base, &repo);

    let d = user.replace("package c", "package d");
    let files = with(shared_name(), [same("d/d.go", &d)]);
    assert_quiet("the mover still imports it", &files, &repo);

    let mut both = shared_name();
    both[0] = file("old/a.go", &both[0].base, "", "");
    assert_quiet("both deleted it", &both, &repo);
}

#[test]
fn asks_nothing_more_when_no_package_is_gone() {
    let mut kept = shared_name();
    kept[0] = same("old/a.go", &kept[0].base);
    let unused = shared_name()[..2].to_vec();
    for (name, files) in [("kept", kept), ("no import", unused)] {
        let repo = [("go.mod", GO_MOD)];
        let repo = Repo::new(&repo);
        for (_, found) in run(name, &files, Some(&repo)) {
            assert_eq!(found, [], "{name}");
        }
        assert!(!repo.asked_late(), "{name}: {:?}", repo.reads.borrow());
    }
}
