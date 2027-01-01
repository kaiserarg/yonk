//! One side deletes a class and adds another that only looks like it, further
//! down. What the other side does to the old class must not land in the new one.
use std::path::Path;
use yonk_core::{
    line::DiffAlgorithm, merge::MergeOptions, merge_files, parse::parse_entities, MergeOutcome,
};

/// The merge in both side orders and with both diffs: `None` for a conflict.
fn merge(path: &str, [base, a, b]: [&str; 3]) -> Vec<Option<String>> {
    let lang = yonk_core::Language::from_path(Path::new(path)).unwrap();
    for text in [base, a, b] {
        parse_entities(lang, text).unwrap_or_else(|e| panic!("{e:?}\n{text}"));
    }
    let mut out = Vec::new();
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for [ours, theirs] in [[a, b], [b, a]] {
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            out.push(
                match merge_files(Path::new(path), base, ours, theirs, &opts).unwrap() {
                    MergeOutcome::Clean(text) => Some(text),
                    MergeOutcome::Conflict { .. } => None,
                },
            );
        }
    }
    out
}

/// A Python class with its members, a blank line between two.
fn class(name: &str, members: &[&str]) -> String {
    format!("class {name}:\n    {}\n", members.join("\n\n    "))
}

const META: &str = "class Meta:\n        pass";
const OPTS: &str = "class Opts:\n        pass";
const INFO: &str = "class Info:\n        pass";
const RUN: &str = "def run(self):\n        pass";
const X: &str = "x = None";

#[test]
fn a_change_to_a_deleted_class_conflicts_beside_a_new_lookalike() {
    let o1 = class("O1", &[META]);
    let o3 = class("O3", &[X, META, INFO]);
    let base = [o1.clone(), class("O2", &[META, OPTS]), o3.clone()].concat();
    let theirs = [
        o1.clone(),
        class("O3", &[X, RUN, META]),
        class("O100", &[META]),
    ]
    .concat();
    for (what, changed) in [
        ("a statement added", class("O2", &[X, META])),
        ("a statement added at the end", class("O2", &[META, OPTS, X])),
        ("a method added", class("O2", &[META, OPTS, RUN])),
        (
            "a member edited",
            class("O2", &["class Meta:\n        ordering = 1", OPTS]),
        ),
    ] {
        let ours = [o1.clone(), changed, o3.clone()].concat();
        let got = merge("a.py", [&base, &ours, &theirs]);
        assert_eq!(got, vec![None; 4], "{what}");
    }
}

/// A line that only the old class had shows that it was renamed and moved: the
/// other side's change goes along.
#[test]
fn a_change_follows_a_class_that_kept_code_of_its_own() {
    let kept = "def total(self):\n        return self.price * self.count";
    let o1 = class("O1", &[META]);
    let o3 = class("O3", &[X, META, INFO]);
    let base = [o1.clone(), class("O2", &[META, kept]), o3.clone()].concat();
    let ours = [o1.clone(), class("O2", &[X, META, kept]), o3.clone()].concat();
    let theirs = [o1.clone(), o3.clone(), class("O100", &[META, kept])].concat();
    let want = [o1, o3, class("O100", &[X, META, kept])].concat();
    let got = merge("a.py", [&base, &ours, &theirs]);
    // Git conflicts here, and so does the merge with the sides swapped.
    for diff in got.chunks(2) {
        assert_eq!(diff, [Some(want.clone()), None]);
    }
}

/// Renamed in place, with a new class above that has a member like one of the
/// old class: the class didn't move, so the other side's method goes along.
#[test]
fn a_class_renamed_in_place_is_no_lookalike() {
    let opts = "def opts(self):\n        pass";
    let o0 = class("O0", &["def run(self):\n        return 963", opts]);
    let base = [o0.clone(), class("O1", &[opts, RUN])].concat();
    let get = "def get(self):\n        pass";
    let ours = [o0.clone(), class("O1", &[opts, RUN, get])].concat();
    let edited = "def opts(self):\n        return 1068";
    let new = class("New", &[opts]);
    let theirs = [new.clone(), o0.clone(), class("N1", &[edited, RUN])].concat();
    let want = [new, o0, class("N1", &[edited, RUN, get])].concat();
    let got = merge("a.py", [&base, &ours, &theirs]);
    assert_eq!(got, vec![Some(want); 4]);
}

/// One side only deletes a member, the other replaces the class: git conflicts,
/// and the class read as deleted must not make that clean.
#[test]
fn a_member_deleted_from_a_replaced_class_conflicts() {
    let x = "def x(self):\n        return x";
    let base = class("O0", &[RUN, x]) + "\n" + &class("O2", &[META, INFO]);
    let ours = class("O0", &[x]) + "\n" + &class("O2", &[META, INFO]);
    let theirs = class("O2", &[META, INFO]) + "\n" + &class("New", &[RUN, OPTS]);
    assert_eq!(merge("a.py", [&base, &ours, &theirs]), vec![None; 4]);
}
