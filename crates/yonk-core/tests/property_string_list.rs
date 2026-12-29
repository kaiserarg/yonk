//! Items both sides insert into one comma-separated list inside one string
//! literal (`merge/same_statement/string_list.rs`), through the public merger.
use proptest::{
    prelude::*,
    sample::select,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::{collections::BTreeSet, path::Path};
use yonk_core::{line, merge_files, MergeOptions, MergeOutcome};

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

const PATHS: [&str; 3] = ["x.ts", "x.py", "x.go"];

/// Text before and after the list, then the same two after a prose edit.
/// No commas: a comma in the prose is ambiguous with the list by design.
const PROSE: [[&str; 4]; 5] = [
    [
        "Valid options: ",
        ". See the docs.",
        "Allowed options: ",
        ". See the manual.",
    ],
    ["one of ", "", "any of ", " only"],
    ["", "", "use ", " only"],
    ["levels (", ")", "names (", ") only"],
    ["mode=", "", "kind=", " only"],
];

type Items = Vec<String>;

#[derive(Clone, Debug)]
struct Side {
    items: Items,
    /// Which end of the prose this side edited: 0 before, 1 after the list.
    prose: Option<usize>,
}

#[derive(Clone, Debug)]
struct Case {
    prose: usize,
    base: Items,
    ours: Side,
    theirs: Side,
}

/// The file up to the string's contents, and after them.
fn around(path: &str) -> (&'static str, &'static str) {
    match path {
        "x.ts" => (
            "function f() {\n    return call(`",
            "`, 1);\n}\nfunction g() { return 0; }\n",
        ),
        "x.py" => (
            "def f():\n    return call('",
            "', 1)\n\ndef g():\n    return 0\n",
        ),
        _ => (
            "package p\n\nfunc f() int {\n    return call(\"",
            "\", 1)\n}\nfunc g() int { return 0 }\n",
        ),
    }
}

fn file(path: &str, prose: usize, side: &Side) -> String {
    let (head, tail) = around(path);
    let p = PROSE[prose];
    let before = p[if side.prose == Some(0) { 2 } else { 0 }];
    let after = p[if side.prose == Some(1) { 3 } else { 1 }];
    format!("{head}{before}{}{after}{tail}", side.items.join(", "))
}

impl Case {
    /// Base, ours and theirs as files.
    fn files(&self, path: &str) -> [String; 3] {
        let base = Side {
            items: self.base.clone(),
            prose: None,
        };
        [&base, &self.ours, &self.theirs].map(|s| file(path, self.prose, s))
    }
}

fn merge(path: &str, b: &str, o: &str, t: &str) -> Option<String> {
    match merge_files(Path::new(path), b, o, t, &MergeOptions::default()).unwrap() {
        MergeOutcome::Clean(s) => Some(s),
        MergeOutcome::Conflict { .. } => None,
    }
}

/// What a side inserted before each base item and after the last one. `None`
/// if it did anything but insert.
fn gaps(base: &[String], side: &Side) -> Option<Vec<Items>> {
    if side.prose.is_some() {
        return None;
    }
    let mut out = vec![Vec::new()];
    for item in &side.items {
        if base.get(out.len() - 1) == Some(item) {
            out.push(Vec::new());
        } else {
            out.last_mut().unwrap().push(item.clone());
        }
    }
    (out.len() == base.len() + 1).then_some(out)
}

/// The gaps where both sides inserted, but not the same items.
fn contested(case: &Case) -> Vec<usize> {
    let (Some(o), Some(t)) = (gaps(&case.base, &case.ours), gaps(&case.base, &case.theirs)) else {
        return Vec::new();
    };
    (0..o.len())
        .filter(|&g| !o[g].is_empty() && !t[g].is_empty() && o[g] != t[g])
        .collect()
}

fn check(case: &Case) {
    for path in PATHS {
        let [b, o, t] = case.files(path);
        let left = merge(path, &b, &o, &t);
        let right = merge(path, &b, &t, &o);
        assert_eq!(left, right, "{path}: swapping the sides, {case:?}");
        // One side changed nothing, or both did the same: no list merge.
        if o == b || t == b || o == t {
            let want = if o == b { &t } else { &o };
            assert_eq!(left.as_ref(), Some(want), "{path} {case:?}");
            continue;
        }
        assert!(
            !line::merge_lines(&b, &o, &t, &Default::default()).is_clean(),
            "{path} {case:?}"
        );
        let Some(clean) = left else { continue };
        for side in [&case.ours, &case.theirs] {
            assert!(
                gaps(&case.base, side).is_some(),
                "{path}: clean hides an edit in {clean}, {case:?}"
            );
        }
        check_clean(path, case, &clean);
    }
}

/// `clean` is the clean merge of two sides that only inserted items.
fn check_clean(path: &str, case: &Case, clean: &str) {
    let (head, tail) = around(path);
    let [before, after, ..] = PROSE[case.prose];
    let list = clean
        .strip_prefix(&format!("{head}{before}"))
        .and_then(|s| s.strip_suffix(&format!("{after}{tail}")))
        .unwrap_or_else(|| panic!("{path}: text outside the list changed: {clean}, {case:?}"));
    let items: Items = list.split(", ").map(str::to_owned).collect();
    let set: BTreeSet<_> = items.iter().collect();
    let want: BTreeSet<_> = case
        .base
        .iter()
        .chain(&case.ours.items)
        .chain(&case.theirs.items)
        .collect();
    assert_eq!(set.len(), items.len(), "{path}: repeated {list}, {case:?}");
    assert_eq!(set, want, "{path}: items of {list}, {case:?}");
    for side in [&case.ours, &case.theirs] {
        let kept: Items = items
            .iter()
            .filter(|i| side.items.contains(i))
            .cloned()
            .collect();
        assert_eq!(kept, side.items, "{path}: order of {list}, {case:?}");
    }
    for g in contested(case) {
        assert!(
            g > 0 && g < case.base.len(),
            "{path}: guessed an order at the end of {list}, {case:?}"
        );
        let at = |x: &String| items.iter().position(|i| i == x).unwrap();
        let run = &items[at(&case.base[g - 1])..=at(&case.base[g])];
        assert!(
            run.windows(2).all(|p| p[0] < p[1]),
            "{path}: guessed an order in {list}, {case:?}"
        );
    }
}

/// 2 to 6 distinct items, sorted or not, some of two words. Every word is
/// distinct.
fn base() -> impl Strategy<Value = Items> {
    (
        Just(vec!['b', 'f', 'j', 'n', 'r', 'v']).prop_shuffle(),
        // The merger wants three items (two with a separator after them).
        prop_oneof![1 => 2usize..4, 4 => 4usize..7],
        prop_oneof![
            2 => Just(vec![false; 6]),
            1 => prop::collection::vec(any::<bool>(), 6),
        ],
        prop::bool::weighted(0.8),
    )
        .prop_map(|(letters, n, two, sorted)| {
            let mut items: Items = (0..n)
                .map(|i| match two[i] {
                    true => format!("{}9 {}8", letters[i], letters[(i + 1) % 6]),
                    false => format!("{}9", letters[i]),
                })
                .collect();
            if sorted {
                items.sort();
            }
            items
        })
}

/// One inserted item: kind, letter, digit.
type New = (u8, u8, u8);

fn new() -> impl Strategy<Value = New> {
    (0u8..20, 0u8..26, 0u8..4)
}

/// The name of an item inserted at `gap`. Both sides draw from one pool.
fn name(base: &[String], gap: usize, (kind, letter, digit): New) -> String {
    let near = base.get(gap).filter(|_| kind % 4 != 1);
    let letter = match near {
        // 1 to 3 letters before the next base item.
        Some(next) => next.as_bytes()[0].saturating_sub(1 + letter % 3).max(b'a'),
        None => b'a' + letter,
    } as char;
    match kind {
        0 | 1 => format!("{letter}{digit} {letter}x"),
        2 => base[digit as usize % base.len()].clone(),
        _ => format!("{letter}{digit}"),
    }
}

#[derive(Clone, Copy, Debug)]
enum Edit {
    Remove(usize),
    Rename(usize, New),
    Swap(usize, usize),
    Prose(usize),
}

fn edit() -> impl Strategy<Value = Edit> {
    prop_oneof![
        (0usize..6).prop_map(Edit::Remove),
        (0usize..6, 3u8..20, 0u8..26, 0u8..4).prop_map(|(i, k, l, d)| Edit::Rename(i, (k, l, d))),
        (0usize..6, 1usize..6).prop_map(|(i, by)| Edit::Swap(i, by)),
        (0usize..2).prop_map(Edit::Prose),
    ]
}

/// Insert `adds` (gap, item), sorting each gap's items if `sort`, then edit.
/// An item of kind 19 repeats the one added before it.
fn side(base: &[String], adds: &[(usize, New)], sort: bool, edit: Option<Edit>) -> Side {
    let n = base.len();
    let mut runs = vec![Vec::new(); n + 1];
    let mut last = None;
    for &(gap, new) in adds {
        // Seldom after the last item: that always conflicts.
        let gap = if gap % 12 == 11 { n } else { gap % n };
        let item = match last.take() {
            Some(again) if new.0 == 19 => again,
            _ => name(base, gap, new),
        };
        last = Some(item.clone());
        runs[gap].push(item);
    }
    let mut kept: Vec<Option<String>> = base.iter().cloned().map(Some).collect();
    let mut prose = None;
    match edit {
        Some(Edit::Remove(i)) => kept[i % n] = None,
        Some(Edit::Rename(i, new)) => kept[i % n] = Some(name(base, i % n, new)),
        Some(Edit::Swap(i, by)) => kept.swap(i % n, (i % n + 1 + (by - 1) % (n - 1)) % n),
        Some(Edit::Prose(end)) => prose = Some(end),
        None => {}
    }
    let mut items = Vec::new();
    for (gap, mut run) in runs.into_iter().enumerate() {
        if sort {
            run.sort();
        }
        items.extend(run);
        items.extend(kept.get(gap).cloned().flatten());
    }
    Side { items, prose }
}

fn adds(count: std::ops::Range<usize>) -> impl Strategy<Value = Vec<(usize, New)>> {
    prop::collection::vec((0usize..60, new()), count)
}

/// A gap for both sides, mostly one with a base item and its separator on
/// each side, where the order can be known.
fn shared_gap(base: &[String], gap: usize) -> usize {
    let n = base.len();
    if n < 3 || gap % 5 == 4 {
        gap % n
    } else {
        1 + gap % (n - 2)
    }
}

/// Any two sides, each with insertions (often at one gap, sometimes the same
/// ones) and sometimes a destructive edit.
fn cases() -> impl Strategy<Value = Case> {
    let one = || {
        (
            adds(0..3),
            prop::option::of(new()),
            prop::bool::weighted(0.8),
            prop::option::weighted(0.25, edit()),
        )
    };
    let both = prop_oneof![3 => Just(Vec::new()), 1 => adds(1..2)];
    let start = (0..PROSE.len(), base(), 0usize..60, both);
    (start, one(), one()).prop_map(|((prose, base, gap, both), o, t)| {
        let gap = shared_gap(&base, gap);
        let make = |(own, shared, sort, edit): (Vec<_>, Option<New>, bool, _)| {
            let mut adds = both.clone();
            adds.extend(own);
            adds.extend(shared.map(|new| (gap, new)));
            side(&base, &adds, sort, edit)
        };
        Case {
            prose,
            ours: make(o),
            theirs: make(t),
            base: base.clone(),
        }
    })
}

/// One side only inserts, the other makes a destructive edit.
fn destructive() -> impl Strategy<Value = Case> {
    (0..PROSE.len(), base(), adds(1..4), adds(0..2), edit()).prop_map(|(prose, base, o, t, e)| {
        // A copy of a base item could undo the edit.
        let t: Vec<_> = t
            .into_iter()
            .map(|(g, (k, l, d))| (g, (if k == 2 { 4 } else { k }, l, d)))
            .collect();
        Case {
            prose,
            ours: side(&base, &o, true, None),
            theirs: side(&base, &t, true, Some(e)),
            base,
        }
    })
}

/// Both sides insert at one gap, and perhaps elsewhere.
fn same_gap() -> impl Strategy<Value = Case> {
    let run = || prop::collection::vec(new(), 1..3);
    let sort = || prop::bool::weighted(0.8);
    (
        (0..PROSE.len(), base(), 0usize..60),
        (run(), adds(0..2), sort()),
        (run(), adds(0..2), sort()),
    )
        .prop_map(|((prose, base, gap), o, t)| {
            let gap = shared_gap(&base, gap);
            let make = |(run, more, sort): (Vec<New>, Vec<(usize, New)>, bool)| {
                let adds: Vec<_> = run.into_iter().map(|n| (gap, n)).chain(more).collect();
                side(&base, &adds, sort, None)
            };
            Case {
                prose,
                ours: make(o),
                theirs: make(t),
                base: base.clone(),
            }
        })
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn clean_keeps_every_item(case in cases()) {
        check(&case);
    }

    #[test]
    fn destructive_edit_never_clean(case in destructive()) {
        prop_assert!(gaps(&case.base, &case.ours).is_some());
        prop_assert!(gaps(&case.base, &case.theirs).is_none());
        for path in PATHS {
            let [b, o, t] = case.files(path);
            prop_assert_eq!(merge(path, &b, &o, &t), None);
            prop_assert_eq!(merge(path, &b, &t, &o), None);
        }
    }

    #[test]
    fn same_gap_needs_sorted_neighbours(case in same_gap()) {
        check(&case);
    }

    #[test]
    fn damaged_inputs(
        case in prop_oneof![cases(), same_gap()],
        cut in 0usize..200,
        garbage in prop::collection::vec(
            select(vec!["\"", "'", "`", "\\", "é", "\r\n", "${", "%", ", ", ",", " "]),
            1..12,
        ),
    ) {
        let garbage = garbage.concat();
        for path in PATHS {
            let files = case.files(path);
            for i in 0..3 {
                let at = files[i]
                    .char_indices()
                    .map(|(at, _)| at)
                    .nth(cut % files[i].chars().count())
                    .unwrap();
                let (head, tail) = files[i].split_at(at);
                for bad in [head, &format!("{head}{garbage}"), &format!("{head}{garbage}{tail}")] {
                    let mut damaged = files.each_ref().map(String::as_str);
                    damaged[i] = bad;
                    let [b, o, t] = damaged;
                    merge(path, b, o, t);
                }
            }
        }
    }
}

/// The properties above hold vacuously if everything conflicts, so count
/// what the mixed generator reaches where the line merge conflicts.
#[test]
fn generator_reaches_the_merger() {
    let mut runner = TestRunner::new(config());
    let mut counts = [[0; 3]; 3];
    for _ in 0..256 {
        let case = cases().new_tree(&mut runner).unwrap().current();
        let pure = [&case.ours, &case.theirs].map(|s| gaps(&case.base, s).is_some());
        for (path, [clean, same_gap, destructive]) in PATHS.into_iter().zip(&mut counts) {
            let [b, o, t] = case.files(path);
            if line::merge_lines(&b, &o, &t, &Default::default()).is_clean() {
                continue;
            }
            if merge(path, &b, &o, &t).is_some() {
                *clean += 1;
                *same_gap += usize::from(!contested(&case).is_empty());
            } else if pure[0] != pure[1] {
                *destructive += 1;
            }
        }
    }
    println!("{counts:?}");
    for [clean, same_gap, destructive] in counts {
        assert!(
            clean >= 10 && same_gap >= 5 && destructive >= 20,
            "[clean, same gap, destructive] per path: {counts:?}"
        );
    }
}
