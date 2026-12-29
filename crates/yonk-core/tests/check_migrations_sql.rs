//! Two numbered `.sql` migrations that both sides added with the same number
//! (bead yonk-1lp83.66). The names differ, so Git merges them clean.
use std::cell::RefCell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, RepoFiles,
};

const SQL: &str = "SELECT 1;\n";
const NEW: &str = "SELECT 2;\n";

/// A path and its base, ours, theirs and merged text; "" where it is absent.
type File = (String, [&'static str; 4]);

fn ours(path: &str) -> File {
    (path.into(), ["", SQL, "", SQL])
}

fn theirs(path: &str) -> File {
    (path.into(), ["", "", NEW, NEW])
}

/// The tree without the merge's files.
struct Repo {
    list: Vec<String>,
    /// The directories that can't be listed.
    unlistable: &'static [&'static str],
    listed: RefCell<Vec<String>>,
}

impl RepoFiles for Repo {
    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        self.listed.borrow_mut().push(dir.to_string());
        if self.unlistable.contains(&dir) {
            return None;
        }
        let parent = |p: &str| p.rsplit_once('/').map_or("", |(d, _)| d).to_string();
        let files = self.list.iter().filter(|p| parent(p) == dir);
        Some(files.cloned().collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        panic!("only names are needed, but {paths:?} were read");
    }
}

fn repo(list: &[&str]) -> Repo {
    Repo {
        list: list.iter().map(|p| p.to_string()).collect(),
        unlistable: &[],
        listed: RefCell::default(),
    }
}

fn versions(files: &[File]) -> Vec<FileVersions<'_>> {
    files
        .iter()
        .map(|(path, [base, ours, theirs, merged])| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect()
}

fn swapped(files: &[File]) -> Vec<File> {
    files
        .iter()
        .cloned()
        .map(|(path, [base, ours, theirs, merged])| (path, [base, theirs, ours, merged]))
        .collect()
}

/// One finding per `(number, ours' path, theirs' path)`, in both side orders.
fn reports(name: &str, unchanged: &[&str], files: &[File], want: &[(&str, &str, &str)]) {
    for swap in [false, true] {
        let files = if swap { swapped(files) } else { files.to_vec() };
        let mut want: Vec<Finding> = want
            .iter()
            .map(|&(number, a, b)| if swap { (number, b, a) } else { (number, a, b) })
            .map(|(number, ours, theirs)| Finding {
                path: Some(theirs.into()),
                kind: FindingKind::DuplicateDefinition,
                symbol: number.into(),
                side: None,
                message: format!(
                    "both sides added a migration numbered `{number}`: \
                     `{ours}` (ours) and `{theirs}` (theirs)"
                ),
            })
            .collect();
        want.sort();
        let found = check_merge_in(&versions(&files), &repo(unchanged));
        assert_eq!(found, want, "{name}, swapped: {swap}");
    }
}

const BASE: [&str; 2] = ["migrations/0000_a.sql", "migrations/0001_b.sql"];
const FOO: &str = "migrations/0002_foo.sql";
const BAR: &str = "migrations/0002_bar.sql";

#[test]
fn the_same_number_from_both_sides() {
    reports(
        "the bead's example",
        &BASE,
        &[ours(FOO), theirs(BAR)],
        &[("0002", FOO, BAR)],
    );
}

#[test]
fn other_directories_and_names() {
    reports(
        "Flyway",
        &["db/V1__a.sql", "db/V2__b.sql", "db/R__views.sql"],
        &[ours("db/V3__foo.sql"), theirs("db/V3__bar.sql")],
        &[("3", "db/V3__foo.sql", "db/V3__bar.sql")],
    );
    reports(
        "up and down on both sides",
        &[
            "m/000001_a.up.sql",
            "m/000001_a.down.sql",
            "m/000002_b.up.sql",
        ],
        &[
            ours("m/000003_x.up.sql"),
            ours("m/000003_x.down.sql"),
            theirs("m/000003_y.up.sql"),
            theirs("m/000003_y.down.sql"),
        ],
        &[("000003", "m/000003_x.down.sql", "m/000003_y.down.sql")],
    );
    reports(
        "the root, beside files that are no migrations",
        &["1_a.sql", "2_b.sql", "schema.sql", "README.md"],
        &[ours("3_x.sql"), theirs("3_y.sql")],
        &[("3", "3_x.sql", "3_y.sql")],
    );
    reports(
        "two numbers",
        &BASE,
        &[
            ours(FOO),
            ours("migrations/0003_foo.sql"),
            theirs(BAR),
            theirs("migrations/0003_bar.sql"),
        ],
        &[
            ("0002", FOO, BAR),
            (
                "0003",
                "migrations/0003_foo.sql",
                "migrations/0003_bar.sql",
            ),
        ],
    );
    let (a, b) = ("m/20240102030405_x.sql", "m/20240102030405_y.sql");
    reports(
        "timestamps to the second",
        &["m/20230102030405_a.sql", "m/20230202030405_b.sql"],
        &[ours(a), theirs(b)],
        &[("20240102030405", a, b)],
    );
}

#[test]
fn the_merge_changes_what_is_listed() {
    reports(
        "the listing is one side's tree",
        &[BASE[0], BASE[1], FOO, BAR],
        &[ours(FOO), theirs(BAR)],
        &[("0002", FOO, BAR)],
    );
    reports(
        "base files that one side edited or deleted",
        &[],
        &[
            (BASE[0].into(), [SQL, NEW, SQL, NEW]),
            (BASE[1].into(), [SQL, "", SQL, ""]),
            ours(FOO),
            theirs(BAR),
        ],
        &[("0002", FOO, BAR)],
    );
}

fn silent(name: &str, unchanged: &[&str], files: &[File]) {
    for files in [files.to_vec(), swapped(files)] {
        let found = check_merge_in(&versions(&files), &repo(unchanged));
        assert_eq!(found, [], "{name}");
    }
}

#[test]
fn do_not_flag() {
    let clash = [ours(FOO), theirs(BAR)];
    let clash_and = |f: File| [ours(FOO), theirs(BAR), f];

    silent(
        "the up and the down file of one migration",
        &["m/1_a.up.sql", "m/2_b.up.sql"],
        &[ours("m/3_x.up.sql"), theirs("m/3_x.down.sql")],
    );

    let again = "migrations/0001_again.sql";
    silent("base repeats a number", &[BASE[0], BASE[1], again], &clash);
    silent(
        "base repeats a number, in a file that one side edited",
        &BASE,
        &clash_and((again.into(), [SQL, NEW, SQL, NEW])),
    );
    silent(
        "base repeats a number, in a file that one side deleted",
        &BASE,
        &clash_and((again.into(), [SQL, "", SQL, ""])),
    );

    silent(
        "base may repeat a number, in an empty file that one side deleted",
        &BASE,
        &clash_and((again.into(), ["", "", "", ""])),
    );
    silent(
        "base may repeat a number, in an empty file that one side filled in",
        &BASE,
        &clash_and((again.into(), ["", SQL, "", SQL])),
    );

    silent("no file in base", &[], &clash);
    silent("one numbered file", &[BASE[0], "migrations/x.sql"], &clash);
    silent(
        "one migration of two files",
        &["migrations/0001_a.up.sql", "migrations/0001_a.down.sql"],
        &clash,
    );

    silent(
        "the same file from both sides",
        &BASE,
        &[(FOO.into(), ["", SQL, SQL, SQL])],
    );
    silent(
        "the same file from both sides, and another from one",
        &BASE,
        &[(FOO.into(), ["", SQL, SQL, SQL]), theirs(BAR)],
    );
    silent(
        "different directories",
        &["a/1_a.sql", "a/2_b.sql", "b/1_a.sql", "b/2_b.sql"],
        &[ours("a/3_x.sql"), theirs("b/3_y.sql")],
    );
    silent(
        "a directory and one in it",
        &["a/1_a.sql", "a/2_b.sql", "a/b/1_a.sql", "a/b/2_b.sql"],
        &[ours("a/3_x.sql"), theirs("a/b/3_y.sql")],
    );

    silent(
        "Django",
        &["app/migrations/0001_a.py", "app/migrations/0002_b.py"],
        &[
            ours("app/migrations/0003_x.py"),
            theirs("app/migrations/0003_y.py"),
        ],
    );
    let python = "migrations/__init__.py";
    silent("SQL beside Python", &[BASE[0], BASE[1], python], &clash);
    silent("SQL beside new Python", &BASE, &clash_and(ours(python)));
}

#[test]
fn uncertain() {
    let clash = [ours(FOO), theirs(BAR)];
    for files in [clash.to_vec(), swapped(&clash)] {
        let unlisted = Repo {
            unlistable: &["migrations"],
            ..repo(&BASE)
        };
        assert_eq!(check_merge_in(&versions(&files), &unlisted), []);
        assert_eq!(*unlisted.listed.borrow(), ["migrations"]);
        assert_eq!(check_merge(&versions(&files)), [], "no repository");
    }

    // In the base, or added by one side beside the clash.
    for name in [
        "V2_1__x.sql",
        "V2.1__x.sql",
        "V2.sql",
        "0002-x.sql",
        "0002.sql",
        "0002_.sql",
        "0002_x.y.sql",
        "0009_01_x.sql",
        "2024_x.sql",
        "20240102_x.sql",
        "2fa.sql",
        "V9__x.sql",
        "999999999999999999999999999999_x.sql",
    ] {
        let path = format!("migrations/{name}");
        silent(name, &[BASE[0], BASE[1], &path], &clash);
        silent(name, &BASE, &[ours(FOO), theirs(BAR), ours(&path)]);
    }

    for (a, b) in [
        ("0002_x.sql", "2_y.sql"),
        ("V2__x.sql", "2_y.sql"),
        ("V2_1__x.sql", "V2_1__y.sql"),
        ("2024_x.sql", "2024_y.sql"),
        ("20240102_x.sql", "20240102_y.sql"),
        (
            "999999999999999999999999999999_x.sql",
            "999999999999999999999999999999_y.sql",
        ),
    ] {
        let [a, b] = [a, b].map(|name| format!("migrations/{name}"));
        silent(&a, &BASE, &[ours(&a), theirs(&b)]);
    }
}

#[test]
fn a_directory_that_cannot_be_listed_silences_only_itself() {
    let clash = [
        ours("a/3_x.sql"),
        theirs("a/3_y.sql"),
        ours("b/3_x.sql"),
        theirs("b/3_y.sql"),
    ];
    for files in [clash.to_vec(), swapped(&clash)] {
        let repo = Repo {
            unlistable: &["a"],
            ..repo(&["a/1_a.sql", "a/2_b.sql", "b/1_a.sql", "b/2_b.sql"])
        };
        let found = check_merge_in(&versions(&files), &repo);
        assert_eq!(found.len(), 1, "{found:?}");
        for path in ["`b/3_x.sql`", "`b/3_y.sql`"] {
            assert!(found[0].message.contains(path), "{found:?}");
        }
        assert_eq!(*repo.listed.borrow(), ["a", "b"]);
    }
}

#[test]
fn not_caused_by_the_merge() {
    silent("one side adds", &BASE, &[ours(FOO)]);
    silent("one side adds both", &BASE, &[ours(FOO), ours(BAR)]);
    silent(
        "one side adds both, the other a third",
        &BASE,
        &[ours(FOO), ours(BAR), theirs("migrations/0002_baz.sql")],
    );
    silent(
        "the number is in base",
        &[BASE[0], BASE[1], "migrations/0002_old.sql"],
        &[ours(FOO), theirs(BAR)],
    );
    silent(
        "the merge dropped one",
        &BASE,
        &[ours(FOO), (BAR.into(), ["", "", NEW, ""])],
    );
}

/// The directories listed for these files; `Repo::read` panics.
fn listed(files: &[File]) -> Vec<String> {
    let repo = repo(&BASE);
    check_merge_in(&versions(files), &repo);
    repo.listed.into_inner()
}

#[test]
fn lists_only_a_directory_with_a_clash() {
    let none: [&str; 0] = [];
    assert_eq!(listed(&[ours(FOO)]), none, "one side adds");
    assert_eq!(
        listed(&[ours(FOO), theirs("migrations/0003_bar.sql")]),
        none,
        "the numbers differ"
    );
    assert_eq!(
        listed(&[
            (FOO.into(), [SQL, NEW, SQL, NEW]),
            (BAR.into(), [SQL, SQL, NEW, NEW]),
        ]),
        none,
        "only edits"
    );
    assert_eq!(
        listed(&[
            ours(FOO),
            ours("migrations/0003_foo.sql"),
            theirs(BAR),
            theirs("migrations/0003_bar.sql"),
        ]),
        ["migrations"],
        "two shared numbers"
    );
}
