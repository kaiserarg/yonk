//! Two numbered `.sql` migrations that both sides added with the same number
//! (bead yonk-1lp83.66). The names differ, so Git merges them clean.
use std::cell::RefCell;
use yonk_core::checks::{
    check_merge_in, FileVersions, Finding, FindingKind, RepoFiles,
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

/// The tree without the merge's files; `None` when it can't be listed.
struct Repo {
    list: Option<Vec<String>>,
    listed: RefCell<Vec<String>>,
}

impl RepoFiles for Repo {
    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        self.listed.borrow_mut().push(dir.to_string());
        let list = self.list.as_ref()?;
        let parent = |p: &str| p.rsplit_once('/').map_or("", |(d, _)| d).to_string();
        Some(list.iter().filter(|p| parent(p) == dir).cloned().collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        panic!("only names are needed, but {paths:?} were read");
    }
}

fn repo(list: &[&str]) -> Repo {
    Repo {
        list: Some(list.iter().map(|p| p.to_string()).collect()),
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
