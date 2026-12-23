//! Property tests for the append-only list merge (`merge/list_append.rs`)
//! and the line merge it falls back to: no item is lost, revived or
//! reordered in a clean merge.

use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::path::Path;
use yonk_core::{line, merge_files, parse::parse_entities, Language, MergeOptions, MergeOutcome};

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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Ts,
    Js,
    PyList,
    PyTuple,
}
use Kind::{Js, PyList, PyTuple, Ts};
const KINDS: [Kind; 4] = [Ts, Js, PyList, PyTuple];

impl Kind {
    fn python(self) -> bool {
        matches!(self, PyList | PyTuple)
    }
    fn path(self) -> &'static str {
        match self {
            Ts => "x.ts",
            Js => "x.js",
            _ => "x.py",
        }
    }
    fn lang(self) -> Language {
        match self {
            Ts => Language::TypeScript,
            Js => Language::JavaScript,
            _ => Language::Python,
        }
    }
    /// The text around the items, brackets included.
    fn frame(self) -> (&'static str, &'static str) {
        match self {
            Ts | Js => (
                "export const X = [",
                "];\n\nexport function after() {\n  return 1;\n}\n",
            ),
            PyList => ("X = [", "]\n\ndef after():\n    return 1\n"),
            PyTuple => ("X = (", ")\n\ndef after():\n    return 1\n"),
        }
    }
    fn comment(self) -> &'static str {
        if self.python() {
            "# note"
        } else {
            "// note"
        }
    }
}

fn is_comment(row: &str) -> bool {
    row.starts_with("//") || row.starts_with('#')
}

/// The rows of one version: items by their text, and own-line comments.
type Rows = Vec<String>;

#[derive(Clone, Debug)]
struct Case {
    kind: Kind,
    base: Rows,
    sides: [Rows; 2],
    /// One item per line, and a trailing comma: base, ours, theirs.
    layout: [(bool, bool); 3],
}

impl Case {
    fn render(&self, rows: &Rows, (multi, comma): (bool, bool)) -> String {
        let (pre, post) = self.kind.frame();
        let items = rows.iter().filter(|r| !is_comment(r)).count();
        let comma = comma || (self.kind == PyTuple && items == 1);
        // A line comment needs its own line.
        let multi = multi || items < rows.len();
        let mut out = String::from(pre);
        if multi {
            out.push('\n');
        }
        let mut seen = 0;
        for row in rows {
            if multi {
                out.push_str("    ");
            } else if seen > 0 {
                out.push(' ');
            }
            out.push_str(row);
            if !is_comment(row) {
                seen += 1;
                if seen < items || comma {
                    out.push(',');
                }
            }
            if multi {
                out.push('\n');
            }
        }
        out + post
    }

    fn files(&self) -> [String; 3] {
        let rows = [&self.base, &self.sides[0], &self.sides[1]];
        std::array::from_fn(|i| self.render(rows[i], self.layout[i]))
    }

    fn merge(&self, [b, o, t]: [&str; 3]) -> MergeOutcome {
        merge_files(
            Path::new(self.kind.path()),
            b,
            o,
            t,
            &MergeOptions::default(),
        )
        .expect("merge never errors")
    }

    /// Merge both ways round: they must agree on whether it is clean. The
    /// items of each clean result, which must parse.
    fn merge_both(&self) -> Option<[Vec<String>; 2]> {
        let files = self.files();
        let [b, o, t] = files.each_ref().map(String::as_str);
        let results = [self.merge([b, o, t]), self.merge([b, t, o])];
        assert_eq!(
            results[0].conflicts() == 0,
            results[1].conflicts() == 0,
            "swapping the sides changed the outcome: {results:?}"
        );
        if results[0].conflicts() > 0 {
            return None;
        }
        Some(results.map(|m| {
            parse_entities(self.kind.lang(), m.text())
                .unwrap_or_else(|e| panic!("doesn't parse: {e}\n{}", m.text()));
            read(self.kind, m.text())
        }))
    }
}

/// The items of the list in `text`, read without the crate's parser. Panics
/// if the text around the list changed, on an empty slot, and on a
/// one-element tuple without its comma.
fn read(kind: Kind, text: &str) -> Vec<String> {
    let (pre, post) = kind.frame();
    let inner = text
        .strip_prefix(pre)
        .and_then(|t| t.strip_suffix(post))
        .unwrap_or_else(|| panic!("code around the list changed:\n{text}"));
    let code: String = inner
        .lines()
        .filter(|l| !is_comment(l.trim_start()))
        .flat_map(|l| [l, "\n"])
        .collect();
    let (mut depth, mut quoted, mut start) = (0, false, 0);
    let mut slots = vec![];
    for (i, c) in code.char_indices() {
        match c {
            '"' => quoted = !quoted,
            _ if quoted => {}
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                slots.push(code[start..i].trim().to_owned());
                start = i + 1;
            }
            _ => {}
        }
        assert!(depth >= 0, "unbalanced list:\n{text}");
    }
    assert!(depth == 0 && !quoted, "unbalanced list:\n{text}");
    let last = code[start..].trim();
    if !last.is_empty() {
        assert!(
            kind != PyTuple || !slots.is_empty(),
            "not a tuple any more:\n{text}"
        );
        slots.push(last.to_owned());
    }
    assert!(slots.iter().all(|s| !s.is_empty()), "empty slot:\n{text}");
    slots
}

/// An item no other `n` gives, whatever the form.
fn item(n: usize, form: u8) -> String {
    match form % 5 {
        0 => format!("\"s{n}\""),
        1 => format!("{n}"),
        2 => format!("f(\"a\", {n})"),
        3 => format!("[{n}, 1]"),
        _ => format!("\"a, ]{n}\""),
    }
}

/// What a side does before it appends.
#[derive(Clone, Copy, Debug)]
enum Edit {
    None,
    Remove,
    Move,
    Change,
    Insert,
    Spread,
    Comment,
}

fn edit() -> impl Strategy<Value = Edit> + Clone {
    prop_oneof![
        6 => Just(Edit::None),
        1 => Just(Edit::Remove),
        1 => Just(Edit::Move),
        1 => Just(Edit::Change),
        1 => Just(Edit::Insert),
        1 => Just(Edit::Spread),
        1 => Just(Edit::Comment),
    ]
}

fn apply(edit: Edit, rows: &mut Rows, kind: Kind, side: usize, [at, to, form]: [u8; 3]) {
    let len = rows.len();
    if len == 0 {
        return;
    }
    let (at, to) = (at as usize % len, to as usize % len);
    match edit {
        Edit::None => {}
        Edit::Remove => {
            rows.remove(at);
        }
        Edit::Move => {
            let row = rows.remove(at);
            rows.insert(to, row);
        }
        Edit::Change => rows[at] = item(100 * side + 50, form),
        Edit::Insert => rows.insert(at, item(100 * side + 60, form)),
        Edit::Spread => {
            let stars = if kind.python() { "*" } else { "..." };
            rows.insert(at, format!("{stars}x{side}"));
        }
        Edit::Comment => rows.insert(at, kind.comment().to_owned()),
    }
}

/// The base items `side` moved: taking one out of both lists makes the
/// orders of what is left equal. Both items of an adjacent swap count.
fn moved<'a>(base: &'a Rows, side: &Rows) -> Vec<&'a String> {
    let kept: Vec<&String> = base.iter().filter(|r| side.contains(r)).collect();
    let now: Vec<&String> = side.iter().filter(|r| base.contains(r)).collect();
    if kept == now {
        return vec![];
    }
    let without = |rows: &[&String], x: &String| -> Vec<String> {
        let rest = rows.iter().filter(|r| **r != x);
        rest.map(|r| r.to_string()).collect()
    };
    let one_move = |x: &&String| without(&kept, x) == without(&now, x);
    kept.iter().copied().filter(one_move).collect()
}

/// A known false clean merge outside `list_append`, one item per line: one
/// side moves an item and the other removes it (`[a, b]`, ours `[b]`, theirs
/// `[b, a]` gives `[b, a]`) or moves it elsewhere (`[a, b, c]`, ours
/// `[b, a, c]`, theirs `[b, c, a]` gives `[b, a, c, a]`). The line merge is
/// clean, so `unit_merge` never asks for the list merge. A follow-up of
/// yonk-wqnq; drop this exclusion when `merge.rs` checks lists for it.
fn moved_and_gone(base: &Rows, [o, t]: [&Rows; 2]) -> bool {
    let clash = |a: &Rows, b: &Rows| {
        let others = moved(base, b);
        moved(base, a)
            .iter()
            .any(|x| !b.contains(x) || others.contains(x))
    };
    clash(o, t) || clash(t, o)
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Both sides only append distinct items.
    Appends,
    /// Appends, some of them copies of a base item or of the side's own.
    Repeats,
    /// Each side may edit the list before it appends.
    Edits,
}

fn cases(mode: Mode, max_base: usize) -> impl Strategy<Value = Case> {
    let side = (
        edit(),
        any::<[u8; 3]>(),
        prop::collection::vec(any::<u8>(), 0..=3),
        any::<[u8; 3]>(),
    );
    (
        prop::sample::select(KINDS.to_vec()),
        prop::collection::vec(any::<u8>(), 0..=max_base),
        [side.clone(), side],
        any::<(bool, bool)>(),
        prop_oneof![3 => Just(0u8), 1 => 1..64u8],
    )
        .prop_map(move |(kind, forms, seeds, (multi, comma), flips)| {
            let base: Rows = forms.iter().enumerate().map(|(i, f)| item(i, *f)).collect();
            let build = |j: usize, edits: bool| {
                let (edit, at, forms, pick) = &seeds[j];
                let mut rows = base.clone();
                if edits {
                    apply(*edit, &mut rows, kind, j + 1, *at);
                }
                for (k, form) in forms.iter().enumerate() {
                    let new = if mode == Mode::Repeats && pick[k] % 3 == 0 && !rows.is_empty() {
                        rows[pick[k] as usize / 3 % rows.len()].clone()
                    } else if pick[0] as usize % 6 == k {
                        item(999, 0) // The one item both sides may append.
                    } else {
                        item(100 * (j + 1) + k, *form)
                    };
                    rows.push(new);
                }
                rows
            };
            let edits = mode == Mode::Edits;
            let ours = build(0, edits);
            let mut theirs = build(1, edits);
            if edits && moved_and_gone(&base, [&ours, &theirs]) {
                theirs = build(1, false);
                // Appends alone move and remove nothing.
                assert!(!moved_and_gone(&base, [&ours, &theirs]));
            }
            Case {
                kind,
                base,
                sides: [ours, theirs],
                layout: std::array::from_fn(|i| {
                    let flip = flips >> (2 * i);
                    (multi ^ (flip & 1 != 0), comma ^ (flip & 2 != 0))
                }),
            }
        })
}

fn count(items: &[String], x: &String) -> usize {
    items.iter().filter(|i| *i == x).count()
}

/// Base, then `first`'s new items, then `second`'s that are not there yet.
fn appended(c: &Case, first: usize, second: usize) -> Rows {
    let mut want = c.sides[first].clone();
    for x in &c.sides[second] {
        if !want.contains(x) {
            want.push(x.clone());
        }
    }
    want
}

fn check_edits(c: &Case) {
    let Some(results) = c.merge_both() else {
        return;
    };
    let [ours, theirs] = &c.sides;
    for got in &results {
        for x in &c.base {
            let want = usize::from(ours.contains(x) && theirs.contains(x));
            assert_eq!(count(got, x), want, "base item {x} in {got:?}");
        }
        for x in ours.iter().chain(theirs).filter(|x| !is_comment(x)) {
            if !c.base.contains(x) {
                assert!(got.contains(x), "added item {x} lost from {got:?}");
            }
        }
        for x in got {
            assert!(
                ours.contains(x) || theirs.contains(x),
                "{x} came from nowhere in {got:?}"
            );
        }
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn identities(c in cases(Mode::Edits, 6)) {
        let files = c.files();
        let [b, o, t] = files.each_ref().map(String::as_str);
        for x in [o, t] {
            for args in [[b, x, b], [b, b, x], [b, x, x]] {
                let m = c.merge(args);
                prop_assert_eq!(m.conflicts(), 0);
                prop_assert_eq!(m.text(), x);
            }
        }
    }

    #[test]
    fn edits_never_lost_or_revived(c in cases(Mode::Edits, 6)) {
        check_edits(&c);
    }

    #[test]
    fn appends_keep_order(c in cases(Mode::Appends, 6)) {
        if let Some([got, swapped]) = c.merge_both() {
            prop_assert_eq!(got, appended(&c, 0, 1));
            prop_assert_eq!(swapped, appended(&c, 1, 0));
        }
    }

    #[test]
    fn repeated_items_not_lost(c in cases(Mode::Repeats, 6)) {
        for got in c.merge_both().into_iter().flatten() {
            for x in c.sides.iter().flatten() {
                let want = count(&c.sides[0], x).max(count(&c.sides[1], x));
                prop_assert!(count(&got, x) >= want, "{} lost from {:?}", x, got);
            }
        }
    }

    /// `read` rejects a one-element tuple without its comma.
    #[test]
    fn one_element_tuple(mut c in cases(Mode::Edits, 1)) {
        if c.kind.python() {
            c.kind = PyTuple;
        }
        check_edits(&c);
    }

    #[test]
    fn damaged_inputs(c in cases(Mode::Edits, 6), cuts in any::<[(bool, u16); 3]>()) {
        let mut files = c.files();
        for (s, (cut, n)) in files.iter_mut().zip(cuts) {
            let mut at = n as usize % (s.len() + 1);
            while !s.is_char_boundary(at) {
                at -= 1;
            }
            if cut {
                s.truncate(at);
            } else {
                s.insert_str(at, "é\r\n/*'\"]}(");
            }
        }
        c.merge(files.each_ref().map(String::as_str));
    }
}

/// Git's line merge conflicts on these and the list merge doesn't, so the
/// properties above are about the list merge.
#[test]
fn generator_reaches_the_merger() {
    let mut runner = TestRunner::new(config());
    for kind in KINDS {
        for multi in [false, true] {
            let mut hits = 0;
            for _ in 0..256 {
                let mut c = cases(Mode::Appends, 6)
                    .new_tree(&mut runner)
                    .unwrap()
                    .current();
                c.kind = kind;
                c.layout = [(multi, c.layout[0].1); 3];
                let files = c.files();
                let [b, o, t] = files.each_ref().map(String::as_str);
                if !line::merge_lines(b, o, t, &Default::default()).is_clean()
                    && c.merge([b, o, t]).conflicts() == 0
                {
                    hits += 1;
                }
            }
            assert!(hits >= 10, "{kind:?}, multi-line {multi}: {hits} of 256");
        }
    }
}
