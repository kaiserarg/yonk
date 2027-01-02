//! One side renames a member on every use in a file, and the other adds a use
//! of the old name far away: git and yonk merge are clean, and `yonk check`
//! asks for a review. As in prometheus, where `storage.SampleAppender` became
//! `storage.Appender` (merge 1d3cdd0d67, retrieval/target.go).

use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// A file `head` `uses` `far` `tail`: one side replaces `old` with `new` all
/// over `uses`, the other puts `added` between `far` and `tail`.
struct Case {
    path: &'static str,
    head: &'static str,
    uses: &'static str,
    old: &'static str,
    new: &'static str,
    far: &'static str,
    added: &'static str,
    tail: &'static str,
}

const GO: Case = Case {
    path: "retrieval/target.go",
    head: "package retrieval\n\n",
    uses: "func (t *Target) scrape(s Store) error {\n\treturn s.SampleAppender.Run(t)\n}\n\nfunc (t *Target) stop(s Store) {\n\ts.SampleAppender.Close()\n}\n\n",
    old: "SampleAppender",
    new: "Appender",
    far: "func (t *Target) url() string {\n\tu := t.base\n\tu += t.path\n\treturn u\n}\n\n",
    added: "func (t *Target) report(s Store) {\n\ts.SampleAppender.Append(t.health)\n}\n\n",
    tail: "func (t *Target) last() string {\n\treturn t.label\n}\n",
};

const CASES: [Case; 5] = [
    GO,
    Case {
        path: "src/unify.rs",
        head: "use crate::Table;\n\n",
        uses: "fn coerce(t: &mut Table) {\n    t.select_where_possible();\n}\n\nfn finish(t: &mut Table) {\n    t.select_where_possible();\n}\n\n",
        old: "select_where_possible",
        new: "try_evaluate_obligations",
        far: "fn size(t: &Table) -> usize {\n    let n = t.vars;\n    let m = t.goals;\n    n + m\n}\n\n",
        added: "fn probe(t: &mut Table) {\n    t.select_where_possible();\n}\n\n",
        tail: "fn last(t: &Table) -> usize {\n    t.depth\n}\n",
    },
    Case {
        path: "src/page.ts",
        head: "import { Root } from './root';\n\n",
        uses: "export function open(e: Root) {\n  return e.requiredRelated;\n}\n\nexport function close(e: Root) {\n  return e.requiredRelated;\n}\n\n",
        old: "requiredRelated",
        new: "requiredAssociate",
        far: "export function size(e: Root) {\n  const a = e.width;\n  const b = e.height;\n  return a * b;\n}\n\n",
        added: "export function id(e: Root) {\n  return e.requiredRelated.id;\n}\n\n",
        tail: "export function last(e: Root) {\n  return e.items;\n}\n",
    },
    Case {
        path: "app/page.py",
        head: "from app.root import load\n\n\n",
        uses: "def start(e):\n    return e.required_related\n\n\ndef close(e):\n    return e.required_related\n\n\n",
        old: "required_related",
        new: "required_associate",
        far: "def size(e):\n    a = e.width\n    b = e.height\n    return a * b\n\n\n",
        added: "def number(e):\n    return e.required_related.number\n\n\n",
        tail: "def last(e):\n    return e.items\n",
    },
    Case {
        path: "src/Page.java",
        head: "class Page {\n",
        uses: "    Object open(Root e) {\n        return e.requiredRelated;\n    }\n\n    Object close(Root e) {\n        return e.requiredRelated;\n    }\n\n",
        old: "requiredRelated",
        new: "requiredAssociate",
        far: "    int size(Root e) {\n        int a = e.width;\n        int b = e.height;\n        return a * b;\n    }\n\n",
        added: "    int number(Root e) {\n        return e.requiredRelated.number;\n    }\n\n",
        tail: "    int last(Root e) {\n        return e.items;\n    }\n}\n",
    },
];

impl Case {
    fn base(&self) -> String {
        [self.head, self.uses, self.far, self.tail].concat()
    }

    fn renamer(&self) -> String {
        self.base().replace(self.old, self.new)
    }

    fn user(&self) -> String {
        [self.head, self.uses, self.far, self.added, self.tail].concat()
    }
}

/// The clean merge of the three versions, which git has to agree with.
fn clean(path: &str, base: &str, ours: &str, theirs: &str) -> String {
    let git = merge_lines(base, ours, theirs, &Labels::default());
    assert!(git.is_clean(), "{path}: git conflicts");
    let opts = MergeOptions::default();
    match merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge never errors") {
        MergeOutcome::Clean(text) => text,
        other => panic!("{path}: {other:?}"),
    }
}

fn check(path: &str, base: &str, ours: &str, theirs: &str, merged: &str) -> Vec<Finding> {
    check_merge(&[FileVersions {
        path,
        base,
        ours,
        theirs,
        merged,
    }])
}

#[test]
fn a_far_away_use_of_a_renamed_member_asks_for_a_review() {
    for c in &CASES {
        let (base, renamer, user) = (c.base(), c.renamer(), c.user());
        for (ours, theirs, side) in [
            (&renamer, &user, MergeSide::Ours),
            (&user, &renamer, MergeSide::Theirs),
        ] {
            let merged = clean(c.path, &base, ours, theirs);
            assert!(merged.contains(c.added), "{}: {merged}", c.path);
            let found = check(c.path, &base, ours, theirs, &merged);
            let [f] = &found[..] else {
                panic!("{}: {found:?}", c.path);
            };
            // No break: `yonk check` fails on it only with `--strict`.
            assert_eq!(f.kind, FindingKind::BothEdited, "{}", c.path);
            assert_eq!(f.symbol, c.old, "{}", c.path);
            assert_eq!(f.side, Some(side), "{}", c.path);
            assert_eq!(f.path.as_deref(), Some(c.path));
            assert!(f.message.contains(&format!("`{}`", c.new)), "{f:?}");
            assert!(f.message.contains("added 1 use of"), "{f:?}");
        }
    }
}

#[test]
fn silent_when_the_old_name_may_be_right() {
    let base = GO.base();
    let (renamer, user) = (GO.renamer(), GO.user());
    let merged = clean(GO.path, &base, &renamer, &user);
    let one_left = renamer.replacen("Appender.Close", "SampleAppender.Close", 1);
    let one_left_merged = clean(GO.path, &base, &one_left, &user);
    let fixed = merged.replace(GO.old, GO.new);
    // The side moved to a member that base had too: no rename.
    let known = |text: &str| text.replace("t.label", "t.Appender");
    let known_merged = clean(GO.path, &known(&base), &known(&renamer), &known(&user));
    for (what, [base, ours, theirs, merged]) in [
        ("one use left", [&base, &one_left, &user, &one_left_merged]),
        ("the merge was fixed by hand", [&base, &renamer, &user, &fixed]),
        ("the merge dropped the rename", [&base, &renamer, &user, &user]),
        ("one side changed the file", [&base, &base, &user, &user]),
        (
            "a name that base has",
            [&known(&base), &known(&renamer), &known(&user), &known_merged],
        ),
    ] {
        let found = check(GO.path, base, ours, theirs, merged);
        assert!(found.is_empty(), "{what}: {found:?}");
    }
}

/// With the declaration in the merge, it is certain that the name is gone: a
/// broken reference, and no second finding for it.
#[test]
fn a_certain_break_is_reported_once() {
    let decl = "type Store struct {\n\tSampleAppender Sink\n}\n\n";
    let with = |text: String| text.replacen("package retrieval\n\n", &format!("package retrieval\n\n{decl}"), 1);
    let base = with(GO.base());
    let renamer = base.replace(GO.old, GO.new);
    let user = with(GO.user());
    let merged = clean(GO.path, &base, &renamer, &user);
    let found = check(GO.path, &base, &renamer, &user, &merged);
    let kinds: Vec<_> = found.iter().map(|f| f.kind).collect();
    assert_eq!(kinds, [FindingKind::BrokenReference], "{found:?}");
}
