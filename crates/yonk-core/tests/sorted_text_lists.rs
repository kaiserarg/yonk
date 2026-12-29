//! `*.txt` files that are sorted lists with no repeats (bead yonk-cw5k9.12).
//! Where git's line merge conflicts, every kept and added line, sorted;
//! whatever is in doubt stays git's conflict, byte for byte.

use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::collections::BTreeSet;
use std::path::Path;
use yonk_core::merge::{merge_files_report, MergeStrategy};
use yonk_core::{line, MergeOptions, MergeOutcome};

/// Lines replaced by others: `("m05", &["m05", "m05a"])` adds after `m05`.
type Edit<'a> = &'a [(&'a str, &'a [&'a str])];

/// Lines put before the common ones so that only one order fits the list.
const BYTES: &[&str] = &["Zinc"];
const CASELESS: &[&str] = &["apple", "Banana", "c1", "c_"];
const LOCALE: &[&str] = &["apple", "Banana", "c_", "c1"];

/// `head`, then `m01` to `m<n>`, which are in every order.
fn list(head: &[&str], n: usize) -> Vec<String> {
    let head = head.iter().map(|l| l.to_string());
    head.chain((1..=n).map(|i| format!("m{i:02}"))).collect()
}

fn edited(base: &[String], edit: Edit) -> String {
    for (line, _) in edit {
        assert!(base.iter().any(|l| l == line), "no line {line}");
    }
    let mut out = String::new();
    for l in base {
        match edit.iter().find(|(line, _)| line == l) {
            Some((_, new)) => new.iter().for_each(|n| out += &format!("{n}\n")),
            None => out += &format!("{l}\n"),
        }
    }
    out
}

fn git(base: &str, ours: &str, theirs: &str) -> line::LineMerge {
    line::merge_lines(base, ours, theirs, &line::Labels::default())
}

/// The merged text, clean or not, and whether it is clean.
fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> (bool, String) {
    let opts = MergeOptions::default();
    let r = merge_files_report(Path::new(path), base, ours, theirs, &opts).unwrap();
    match r.outcome {
        MergeOutcome::Clean(text) => {
            if !git(base, ours, theirs).is_clean() {
                assert_eq!(r.strategy, MergeStrategy::Entity);
                assert!(r.line_conflicts.unwrap() > 0);
            }
            (true, text)
        }
        MergeOutcome::Conflict { merged, .. } => (false, merged),
    }
}

/// Both side orders give `want`, where git conflicts.
fn assert_clean(what: &str, base: &str, ours: &str, theirs: &str, want: &str) {
    for (o, t) in [(ours, theirs), (theirs, ours)] {
        assert!(!git(base, o, t).is_clean(), "{what}: git is clean");
        assert_eq!(
            merge("skipped.txt", base, o, t),
            (true, want.into()),
            "{what}"
        );
    }
}

/// Both side orders keep git's conflict.
fn assert_conflict(what: &str, path: &str, base: &str, ours: &str, theirs: &str) {
    for (o, t) in [(ours, theirs), (theirs, ours)] {
        let lm = git(base, o, t);
        assert!(!lm.is_clean(), "{what}: git is clean");
        assert_eq!(merge(path, base, o, t), (false, lm.text), "{what}");
    }
}

#[test]
fn merges_each_order() {
    let shapes: &[(&str, Edit, Edit, Edit)] = &[
        (
            "neighbouring additions",
            &[("m05", &["m05", "m05a"])],
            &[("m05", &["m05", "m05b"])],
            &[("m05", &["m05", "m05a", "m05b"])],
        ),
        (
            "the same addition on both sides",
            &[("m05", &["m05", "m05a", "m05c"])],
            &[("m05", &["m05", "m05a", "m05b"])],
            &[("m05", &["m05", "m05a", "m05b", "m05c"])],
        ),
        (
            "neighbouring removals",
            &[("m05", &[]), ("m07", &[])],
            &[("m06", &[])],
            &[("m05", &[]), ("m06", &[]), ("m07", &[])],
        ),
        (
            "a removal beside an addition",
            &[("m05", &[])],
            &[("m05", &["m05", "m05a"])],
            &[("m05", &["m05a"])],
        ),
        (
            "one changed line beside an addition",
            &[("m05", &["m05c"])],
            &[("m05", &["m05", "m05a"])],
            &[("m05", &["m05a", "m05c"])],
        ),
    ];
    // An addition on each side that only this order puts there.
    let own: &[(&str, &[&str], Edit, Edit, Edit)] = &[
        (
            "bytes",
            BYTES,
            &[("Zinc", &["Zinc", "Zoo"])],
            &[("Zinc", &["Zinc", "a9"])],
            &[("Zinc", &["Zinc", "Zoo", "a9"])],
        ),
        (
            "caseless",
            CASELESS,
            &[("c1", &["c1", "C5"])],
            &[("c1", &["c1", "c2"])],
            &[("c1", &["c1", "c2", "C5"])],
        ),
        (
            "locale",
            LOCALE,
            &[("c_", &["c_", "C_b"])],
            &[("c_", &["c_", "c0"])],
            &[("c_", &["c_", "C_b", "c0"])],
        ),
    ];
    for &(order, head, ours, theirs, want) in own {
        let base = list(head, 20);
        let text = |e| edited(&base, e);
        let own = ("placed by this order", ours, theirs, want);
        for &(shape, ours, theirs, want) in shapes.iter().chain([&own]) {
            let what = format!("{order}: {shape}");
            assert_clean(&what, &text(&[]), &text(ours), &text(theirs), &text(want));
        }
    }
}

#[test]
fn locale_order_of_punctuation() {
    // Each character alone, as `localeCompare` sorts them.
    let marks = "_-,;:?.'\"()[]{}@*/\\&%`^+<=>|~$0123456789";
    let base: Vec<String> = marks.chars().map(String::from).collect();
    let text = |e| edited(&base, e);
    assert_clean(
        "punctuation",
        &text(&[]),
        &text(&[("$", &["$", "$$"])]),
        &text(&[("$", &["$", "$a"])]),
        &text(&[("$", &["$", "$$", "$a"])]),
    );
}

#[test]
fn excluded_names() {
    let base = list(&[], 20);
    let [b, o, t] = [&[][..], &[("m05", &[][..])], &[("m06", &[])]].map(|e| edited(&base, e));
    let want = edited(&base, &[("m05", &[]), ("m06", &[])]);
    assert_clean("a list's name", &b, &o, &t, &want);
    assert_eq!(merge("a/b/Skipped.TXT", &b, &o, &t), (true, want));
    for path in [
        "LICENSE.txt",
        "license.txt",
        "LICENSE-MIT.txt",
        "Licence.txt",
        "requirements.txt",
        "requirements-dev.txt",
        "dev-requirements.txt",
        "Dev-Requirements.TXT",
        "constraints.txt",
        "requirements/dev.txt",
        "requirements/linux/dev.txt",
        "CMakeLists.txt",
        "src/cmakelists.txt",
        "robots.txt",
        "public/Robots.txt",
        "llms.txt",
        "llms-full.txt",
        // Not `.txt` at all.
        "skipped.lst",
        "skipped",
    ] {
        assert_conflict(path, path, &b, &o, &t);
    }
}

#[test]
fn not_a_sorted_list_stays_a_conflict() {
    let ours: Edit = &[("m05", &["m05", "m05a"])];
    let theirs: Edit = &[("m05", &["m05", "m05b"])];
    let sides = |base: &[String]| [&[][..], ours, theirs].map(|e| edited(base, e));
    let stays = |what: &str, [b, o, t]: [String; 3]| assert_conflict(what, "s.txt", &b, &o, &t);

    // The same edits merge in a list of 20 lines.
    let good = sides(&list(&[], 20));
    let want = edited(&list(&[], 20), &[("m05", &["m05", "m05a", "m05b"])]);
    assert_clean("20 lines", &good[0], &good[1], &good[2], &want);
    stays("19 lines", sides(&list(&[], 19)));

    for (i, version) in ["base", "ours", "theirs"].iter().enumerate() {
        for (what, from, to) in [
            ("unsorted", "m15\nm16\n", "m16\nm15\n"),
            ("a repeat", "m15\n", "m15\nm15\n"),
            ("CRLF", "m15\n", "m15\r\n"),
            ("a blank line", "m15\n", "m15\n\n"),
            ("no final newline", "m20\n", "m20"),
        ] {
            let mut texts = good.clone();
            texts[i] = texts[i].replace(from, to);
            stays(&format!("{what} in {version}"), texts);
        }
    }
    // First lines that are in byte order, so only their own rule refuses them.
    for first in ["", "  a", "\ta", "# Section", "// note", "!keep", "a\u{1}", "a "] {
        stays(&format!("{first:?}"), sides(&list(&[first], 20)));
    }
    let crlf = good.clone().map(|s| s.replace('\n', "\r\n"));
    stays("CRLF everywhere", crlf);
    stays("an emptied side", [good[0].clone(), String::new(), good[2].clone()]);
    stays("no base", [String::new(), good[1].clone(), good[2].clone()]);
}

#[test]
fn doubtful_changes_stay_a_conflict() {
    let cases: &[(&str, &[&str], Edit, Edit)] = &[
        (
            "both sides change one line",
            &[],
            &[("m05", &["m05a"])],
            &[("m05", &["m05b"])],
        ),
        (
            "one side changes a line the other removes",
            &[],
            &[("m05", &["m05a"])],
            &[("m05", &[])],
        ),
        (
            "one name added with two values",
            &[],
            &[("m05", &["m05", "m05a=1"])],
            &[("m05", &["m05", "m05a=2"])],
        ),
        (
            "one name added with and without a note",
            &[],
            &[("m05", &["m05", "m05a"])],
            &[("m05", &["m05", "m05a # flaky"])],
        ),
        (
            "one package added with two pins",
            &[],
            &[("m05", &["m05", "m05a==1"])],
            &[("m05", &["m05", "m05a>=2"])],
        ),
        (
            "a new value for a name the other side removes",
            &["a=1"],
            &[("a=1", &["a=1", "a=2"])],
            &[("a=1", &[])],
        ),
        (
            "names that differ in case",
            &[],
            &[("m05", &["m05", "m05A"])],
            &[("m05", &["m05", "m05a"])],
        ),
        (
            "names that differ in case, in byte order",
            BYTES,
            &[("m05", &["m05", "m05A"])],
            &[("m05", &["m05", "m05a"])],
        ),
        (
            "orders that place the additions differently",
            &[],
            &[("m05", &["m05", "m05_a"])],
            &[("m05", &["m05", "m051"])],
        ),
        (
            "two lines replaced by one beside an addition",
            &[],
            &[("m05", &["m05c"]), ("m06", &[])],
            &[("m06", &["m06", "m06a"])],
        ),
    ];
    for &(what, head, ours, theirs) in cases {
        let base = list(head, 20);
        let [b, o, t] = [&[][..], ours, theirs].map(|e| edited(&base, e));
        assert_conflict(what, "skipped.txt", &b, &o, &t);
    }
}

#[test]
fn a_clean_line_merge_is_kept() {
    let base = list(&[], 20);
    // Far apart, and unsorted: git's result, not a sorted one.
    let [b, o, t] = [
        &[][..],
        &[("m03", &["m03", "a"][..])],
        &[("m15", &["m15", "b"])],
    ]
    .map(|e| edited(&base, e));
    assert_eq!(merge("s.txt", &b, &o, &t), (true, git(&b, &o, &t).text));
}

#[test]
fn odd_input_does_not_panic() {
    let plain = list(&[], 20);
    let wide: Vec<String> = (0..20u8)
        .map(|i| format!("é{}", char::from(b'a' + i)))
        .collect();
    let short: Vec<String> = ('a'..='z').map(String::from).collect();
    let mut texts = vec![String::new(), "\n".into(), "é".into(), "é=\n".into()];
    for l in [plain, wide, short] {
        let cut = l.iter().skip(1).cloned().collect::<Vec<_>>();
        texts.push(edited(&l, &[]));
        texts.push(edited(&cut, &[]));
        texts.push(edited(&l, &[]) + "é=ß\n");
        texts.push(edited(&l, &[]) + "é\n");
    }
    for b in &texts {
        for o in &texts {
            for t in &texts {
                merge("s.txt", b, o, t);
            }
        }
    }
    // Non-ASCII lines are still in byte order.
    let base: Vec<String> = ('a'..='z').map(|c| format!("é{c}")).collect();
    let text = |e| edited(&base, e);
    assert_clean(
        "non-ASCII",
        &text(&[]),
        &text(&[("éb", &["éb", "ébé"])]),
        &text(&[("éb", &["éb", "éba"])]),
        &text(&[("éb", &["éb", "éba", "ébé"])]),
    );
}

fn config() -> Config {
    let env = Config::default();
    Config {
        cases: env.cases.max(256),
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    }
}

type Set = BTreeSet<String>;

/// Base, and for each side what it removes from it and adds to it.
#[derive(Debug, Clone)]
struct Sides {
    base: Set,
    removed: [Set; 2],
    added: [Set; 2],
}

impl Sides {
    /// Base, ours and theirs, in byte order.
    fn texts(&self) -> [String; 3] {
        let side = |i: usize| {
            let kept = self.base.difference(&self.removed[i]);
            text(&kept.chain(&self.added[i]).cloned().collect())
        };
        [text(&self.base), side(0), side(1)]
    }

    /// (base − removed) ∪ added, in byte order.
    fn expected(&self) -> String {
        let [r0, r1] = &self.removed;
        let kept = self
            .base
            .iter()
            .filter(|l| !r0.contains(*l) && !r1.contains(*l));
        text(&kept.chain(self.added.iter().flatten()).cloned().collect())
    }
}

fn text(lines: &Set) -> String {
    lines.iter().map(|l| format!("{l}\n")).collect()
}

/// Base lines and new lines matching `name`. `edits` turns a number per base
/// line into whether ours and theirs remove it.
fn sides(
    name: &'static str,
    min: usize,
    edits: fn(u8) -> [bool; 2],
) -> impl Strategy<Value = Sides> {
    let new = || prop::collection::btree_set(name, 0..6);
    let base = prop::collection::btree_map(name, 0u8..60, min..40);
    (base, new(), new()).prop_map(move |(base, a, b)| {
        let removed = [0, 1].map(|side| {
            let lines = base.iter().filter(|(_, n)| edits(**n)[side]);
            lines.map(|(l, _)| l.clone()).collect()
        });
        let base: Set = base.into_keys().collect();
        let added = [a, b].map(|s| s.difference(&base).cloned().collect());
        Sides {
            base,
            removed,
            added,
        }
    })
}

proptest! {
    #![proptest_config(config())]

    /// Sides that only add or only remove always merge.
    #[test]
    fn one_kind_of_edit_merges(
        mut s in sides("[a-z0-9]{1,3}", 20, |n| [n < 15, (15..30).contains(&n)]),
        adds in any::<[bool; 2]>(),
    ) {
        for (i, adds) in adds.into_iter().enumerate() {
            if adds {
                s.removed[i].clear();
            } else {
                s.added[i].clear();
            }
        }
        let [b, o, t] = s.texts();
        prop_assume!(!o.is_empty() && !t.is_empty());
        let want = (true, s.expected());
        prop_assert_eq!(&merge("s.txt", &b, &o, &t), &want);
        prop_assert_eq!(&merge("s.txt", &b, &t, &o), &want);
    }
}

/// Any edits: a clean result where git conflicts holds exactly the kept and
/// added lines, sorted, whichever side is ours. Where git is clean, its
/// result is kept, and a repeat in any version keeps its conflict.
#[test]
fn clean_means_kept_and_added_lines() {
    // Base lines: 1 in 60 removed by both sides, 1 in 20 by each alone.
    let edits = |n| [n < 4, n == 0 || (4..7).contains(&n)];
    let input = (sides("[abB1_=]{1,4}", 18, edits), 0usize..12);
    let merged = std::cell::Cell::new(0);
    let check = |(s, repeat): (Sides, usize)| {
        let mut texts = s.texts();
        if let Some(t) = texts.get_mut(repeat) {
            let first = t.split_inclusive('\n').next().unwrap_or("").to_owned();
            t.insert_str(0, &first);
        }
        let [b, o, t] = &texts;
        let got = merge("s.txt", b, o, t);
        let lm = git(b, o, t);
        if lm.is_clean() {
            prop_assert_eq!(got, (true, lm.text));
        } else if got.0 {
            prop_assert!(repeat > 2 && s.base.len() >= 20);
            prop_assert_eq!(&got.1, &s.expected());
            prop_assert_eq!(merge("s.txt", b, t, o), got);
            merged.set(merged.get() + 1);
        } else {
            prop_assert_eq!(got.1, lm.text);
            prop_assert!(!merge("s.txt", b, t, o).0);
        }
        Ok(())
    };
    let config = Config {
        cases: config().cases.max(2048),
        ..config()
    };
    TestRunner::new(config).run(&input, check).unwrap();
    // Refusing everything would pass the checks above.
    assert!(merged.get() >= 50, "only {} merged", merged.get());
}
