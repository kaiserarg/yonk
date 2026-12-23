//! Check the line merge, the fallback behind every failed entity merge,
//! against its own invariants: it is symmetric, keeps the lines each side
//! added, and never merges one line that both sides changed differently.
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::line::{
    merge_lines_with_options, ConflictStyle, DiffAlgorithm, Labels, LineMerge, MergeLevel,
    MergeOptions,
};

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

/// Longer than any marker lookalike in the generated text.
const SIZE: usize = 64;

fn all_opts() -> Vec<MergeOptions> {
    let mut all = Vec::new();
    for style in [
        ConflictStyle::Merge,
        ConflictStyle::Diff3,
        ConflictStyle::Zdiff3,
    ] {
        for diff_algorithm in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
            for level in [MergeLevel::ZealousAlnum, MergeLevel::Zealous] {
                all.push(MergeOptions {
                    style,
                    marker_size: SIZE,
                    diff_algorithm,
                    level,
                });
            }
        }
    }
    all
}

/// Merge with labels that never occur in the generated text.
fn merge(base: &str, ours: &str, theirs: &str, opts: &MergeOptions) -> LineMerge {
    let labels = Labels {
        ours: "YONK-O".into(),
        base: "YONK-B".into(),
        theirs: "YONK-T".into(),
    };
    merge_lines_with_options(base, ours, theirs, &labels, opts)
}

/// A line without its ending: a conflict may end an unterminated line.
fn norm(line: &str) -> &str {
    line.trim_end_matches(['\r', '\n'])
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    Ours,
    Theirs,
}

/// Take `side` in every conflict of `text`; also count the conflicts.
/// Panics on a marker that is out of order, unclosed or not on its own line.
fn resolve(text: &str, side: Side, style: ConflictStyle) -> (String, usize) {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum At {
        Outside,
        Ours,
        Base,
        Theirs,
    }
    let mark = |c: &str, label: &str| c.repeat(SIZE) + label;
    let (open, base) = (mark("<", " YONK-O"), mark("|", " YONK-B"));
    let (middle, close) = (mark("=", ""), mark(">", " YONK-T"));
    let before_middle = match style {
        ConflictStyle::Merge => At::Ours,
        _ => At::Base,
    };
    let (mut at, mut out, mut blocks) = (At::Outside, String::new(), 0);
    for line in text.split_inclusive('\n') {
        let l = norm(line);
        let (from, to) = if l == open {
            blocks += 1;
            (At::Outside, At::Ours)
        } else if l == base {
            (At::Ours, At::Base)
        } else if l == middle {
            (before_middle, At::Theirs)
        } else if l == close {
            (At::Theirs, At::Outside)
        } else {
            assert!(!l.contains("YONK-"), "marker inside a line in {text:?}");
            if at == At::Outside
                || (at == At::Ours && side == Side::Ours)
                || (at == At::Theirs && side == Side::Theirs)
            {
                out.push_str(line);
            }
            continue;
        };
        assert_eq!(at, from, "marker {l:?} out of order in {text:?}");
        at = to;
    }
    assert_eq!(at, At::Outside, "unclosed conflict in {text:?}");
    (out, blocks)
}

/// The lines of `side` that are nowhere in base, in order, must be in `text`.
fn check_added(base: &str, side: &str, text: &str) -> Result<(), TestCaseError> {
    let old: Vec<_> = base.split_inclusive('\n').map(norm).collect();
    let mut rest = text.split_inclusive('\n').map(norm);
    for line in side.split_inclusive('\n').map(norm) {
        if !old.contains(&line) {
            prop_assert!(
                rest.any(|l| l == line),
                "added line {line:?} of {side:?} is missing in {text:?}"
            );
        }
    }
    Ok(())
}

fn check_keeps_added(files: &[String; 3], opts: &MergeOptions) -> Result<(), TestCaseError> {
    let [b, o, t] = files;
    let m = merge(b, o, t, opts);
    for (side, lines) in [(Side::Ours, o), (Side::Theirs, t)] {
        check_added(b, lines, &resolve(&m.text, side, opts.style).0)?;
        if m.is_clean() {
            check_added(b, lines, &m.text)?;
        }
    }
    Ok(())
}

fn check_markers(files: &[String; 3], opts: &MergeOptions) -> Result<(), TestCaseError> {
    let [b, o, t] = files;
    let m = merge(b, o, t, opts);
    let (_, blocks) = resolve(&m.text, Side::Ours, opts.style);
    prop_assert_eq!(blocks, m.conflicts);
    prop_assert_eq!(m.is_clean(), blocks == 0);
    for label in ["YONK-O", "YONK-T"] {
        prop_assert_eq!(m.text.matches(label).count(), m.conflicts);
    }
    // The marker size changes the markers only.
    let default_size = MergeOptions {
        marker_size: 0,
        ..*opts
    };
    let d = merge(b, o, t, &default_size);
    prop_assert_eq!(d.conflicts, m.conflicts);
    prop_assert_eq!(d.text.matches("YONK-O").count(), m.conflicts);
    Ok(())
}

// ---------------------------------------------------------------------------
// Generator
// ---------------------------------------------------------------------------

type Lines = Vec<String>;

/// Lines that repeat within and across the versions.
fn common_line() -> impl Strategy<Value = String> {
    prop_oneof![
        6 => prop::sample::select(vec!["a", "b", "}", ""]),
        1 => prop::sample::select(vec!["<<<<<<< ours", "||||||| base", "=======", ">>>>>>> theirs"]),
        2 => prop::sample::select(vec!["@a", "@b(1)", "@b(2)", "def f():"]),
    ]
    .prop_map(String::from)
}

/// Up to 30 lines; `None` becomes a line unique to its position.
fn base_lines() -> impl Strategy<Value = Lines> {
    prop::collection::vec(
        prop_oneof![common_line().prop_map(Some), Just(None)],
        0..=30,
    )
    .prop_map(|lines| {
        (lines.into_iter().enumerate())
            .map(|(i, l)| l.unwrap_or_else(|| format!("u{i}")))
            .collect()
    })
}

/// Positions are taken modulo the number of lines.
#[derive(Clone, Debug)]
enum Edit {
    Replace(usize, String),
    Insert(usize, String),
    Delete(usize, usize),
    Move(usize, usize, usize),
}

/// Lines never in base: `prefix` ones are one side's, `s` ones shared.
fn fresh(prefix: &'static str) -> impl Strategy<Value = String> {
    prop_oneof![
        3 => (0..6).prop_map(move |k| format!("{prefix}{k}")),
        1 => (0..3).prop_map(|k| format!("s{k}")),
    ]
}

/// Edits that only delete base lines or write fresh ones.
fn fresh_edit(prefix: &'static str) -> impl Strategy<Value = Edit> {
    let at = 0usize..64;
    prop_oneof![
        (at.clone(), fresh(prefix)).prop_map(|(i, l)| Edit::Replace(i, l)),
        (at.clone(), fresh(prefix)).prop_map(|(i, l)| Edit::Insert(i, l)),
        (at, 1usize..4).prop_map(|(i, n)| Edit::Delete(i, n)),
    ]
}

fn edit(prefix: &'static str) -> impl Strategy<Value = Edit> {
    let at = 0usize..64;
    prop_oneof![
        4 => fresh_edit(prefix),
        1 => (at.clone(), common_line()).prop_map(|(i, l)| Edit::Replace(i, l)),
        1 => (at.clone(), common_line()).prop_map(|(i, l)| Edit::Insert(i, l)),
        1 => (at.clone(), 1usize..5, at).prop_map(|(i, n, to)| Edit::Move(i, n, to)),
    ]
}

/// Apply `edits`, skipping any that would touch the line `keep`.
fn apply(lines: &[String], edits: &[Edit], keep: Option<&str>) -> Lines {
    let mut v = lines.to_vec();
    for e in edits {
        let range = |i: usize, n: usize| {
            let i = i % v.len().max(1);
            let r = i..(i + n).min(v.len());
            (!r.is_empty() && !v[r.clone()].iter().any(|l| Some(l.as_str()) == keep)).then_some(r)
        };
        match e {
            Edit::Insert(i, l) => v.insert(i % (v.len() + 1), l.clone()),
            Edit::Replace(i, l) => {
                if let Some(r) = range(*i, 1) {
                    v[r.start] = l.clone();
                }
            }
            Edit::Delete(i, n) => {
                if let Some(r) = range(*i, *n) {
                    v.drain(r);
                }
            }
            Edit::Move(i, n, to) => {
                if let Some(r) = range(*i, *n) {
                    let block: Lines = v.drain(r).collect();
                    let to = to % (v.len() + 1);
                    v.splice(to..to, block);
                }
            }
        }
    }
    v
}

/// Which lines end in CRLF (one bit per line), and whether the last line
/// has an ending at all.
#[derive(Clone, Copy, Debug)]
struct Ends {
    crlf: u64,
    last: bool,
}

impl Ends {
    fn text(self, lines: &[String]) -> String {
        let mut s = String::new();
        for (i, l) in lines.iter().enumerate() {
            s.push_str(l);
            if self.last || i + 1 < lines.len() {
                let crlf = self.crlf >> (i % 64) & 1 == 1;
                s.push_str(if crlf { "\r\n" } else { "\n" });
            }
        }
        s
    }
}

fn ends() -> impl Strategy<Value = Ends> {
    let crlf = prop_oneof![4 => Just(0), 2 => Just(u64::MAX), 1 => any::<u64>()];
    (crlf, prop::bool::weighted(0.7)).prop_map(|(crlf, last)| Ends { crlf, last })
}

/// Endings of base, ours and theirs: mostly the same, or nothing merges.
fn all_ends() -> impl Strategy<Value = [Ends; 3]> {
    prop_oneof![
        4 => ends().prop_map(|e| [e; 3]),
        1 => [ends(), ends(), ends()],
    ]
}

/// Base, ours and theirs.
fn files() -> impl Strategy<Value = [String; 3]> {
    let edits = |p, n| prop::collection::vec(edit(p), n);
    let independent = (edits("o", 0..=5), edits("t", 0..=5));
    // The same edits on both sides, which the two diffs may align
    // differently, then at most one more on each.
    let shared = (edits("s", 1..=5), edits("o", 0..=1), edits("t", 0..=1)).prop_map(|(s, o, t)| {
        let with = |more| [s.clone(), more].concat();
        (with(o), with(t))
    });
    let edits = prop_oneof![3 => independent, 1 => shared];
    (base_lines(), edits, all_ends()).prop_map(|(base, (o, t), [be, oe, te])| {
        [
            be.text(&base),
            oe.text(&apply(&base, &o, None)),
            te.text(&apply(&base, &t, None)),
        ]
    })
}

const TARGET: &str = "target";

/// Files whose one `TARGET` line became `ours!` in ours and `theirs!` in
/// theirs. With repeated lines, independent edits can legitimately merge
/// clean (the diffs may match another copy), so either both sides make the
/// same other edits, or every line is unique and nothing moves.
fn competing() -> impl Strategy<Value = [String; 3]> {
    fn build(base: &[String], o: &[Edit], t: &[Edit], ends: [Ends; 3]) -> [String; 3] {
        let side = |edits: &[Edit], new: &str| -> Lines {
            (apply(base, edits, Some(TARGET)).into_iter())
                .map(|l| if l == TARGET { new.into() } else { l })
                .collect()
        };
        [
            ends[0].text(base),
            ends[1].text(&side(o, "ours!")),
            ends[2].text(&side(t, "theirs!")),
        ]
    }
    fn with_target(mut base: Lines, at: usize) -> Lines {
        base.insert(at % (base.len() + 1), TARGET.into());
        base
    }
    let same_edits = (
        base_lines(),
        0usize..64,
        prop::collection::vec(edit("s"), 0..=5),
        [ends(), ends()],
    )
        .prop_map(|(base, at, e, [be, se])| build(&with_target(base, at), &e, &e, [be, se, se]));
    let unique_lines = (
        0usize..30,
        0usize..64,
        prop::collection::vec(fresh_edit("o"), 0..=5),
        prop::collection::vec(fresh_edit("t"), 0..=5),
        all_ends(),
    )
        .prop_map(|(n, at, o, t, ends)| {
            let base = (0..n).map(|i| format!("u{i}")).collect();
            build(&with_target(base, at), &o, &t, ends)
        });
    prop_oneof![same_edits, unique_lines]
}

#[derive(Clone, Debug)]
enum Damage {
    Truncate(usize),
    Garbage(usize, String),
}

impl Damage {
    fn apply(&self, text: &str) -> String {
        let (Damage::Truncate(at) | Damage::Garbage(at, _)) = self;
        let mut at = at % (text.len() + 1);
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        let (head, tail) = text.split_at(at);
        match self {
            Damage::Truncate(_) => head.into(),
            Damage::Garbage(_, s) => [head, s, tail].concat(),
        }
    }
}

fn damage() -> impl Strategy<Value = Damage> {
    let garbage = prop::sample::select("<=>|@(\"\r\n\0é".chars().collect::<Vec<_>>());
    let garbage = prop::collection::vec(garbage, 0..=30);
    prop_oneof![
        any::<usize>().prop_map(Damage::Truncate),
        (any::<usize>(), garbage).prop_map(|(i, s)| Damage::Garbage(i, s.into_iter().collect())),
    ]
}

// ---------------------------------------------------------------------------
// Properties
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(config())]

    #[test]
    fn never_panics(files in files(), damage in damage()) {
        for i in 0..3 {
            let mut files = files.clone();
            files[i] = damage.apply(&files[i]);
            let [b, o, t] = &files;
            for opts in all_opts() {
                merge(b, o, t, &opts);
            }
        }
    }

    #[test]
    fn trivial_sides([b, x, y] in files()) {
        for x in [&x, &y] {
            for opts in all_opts() {
                for (o, t) in [(x, &b), (&b, x), (x, x)] {
                    let m = merge(&b, o, t, &opts);
                    prop_assert!(m.is_clean(), "{:?}", opts);
                    prop_assert_eq!(&m.text, x, "{:?}", opts);
                }
            }
        }
    }

    #[test]
    fn swapping_sides_keeps_the_result([b, o, t] in files()) {
        for opts in all_opts() {
            let (m, s) = (merge(&b, &o, &t, &opts), merge(&b, &t, &o, &opts));
            // Ties in the diff of ours and theirs may group conflicts
            // differently, so only clean text has to be the same.
            prop_assert_eq!(m.is_clean(), s.is_clean(), "{:?}\n{}\n{}", opts, m.text, s.text);
            if m.is_clean() {
                prop_assert_eq!(m.text, s.text, "{:?}", opts);
            }
        }
    }

    #[test]
    fn competing_edit_conflicts([b, o, t] in competing()) {
        for opts in all_opts() {
            for (o, t) in [(&o, &t), (&t, &o)] {
                let m = merge(&b, o, t, &opts);
                prop_assert!(!m.is_clean(), "{:?} merged clean: {:?}", opts, m.text);
            }
        }
    }

    #[test]
    fn keeps_added_lines(files in files()) {
        for opts in all_opts() {
            check_keeps_added(&files, &opts)?;
        }
    }

    #[test]
    fn markers_agree(files in files()) {
        for opts in all_opts() {
            check_markers(&files, &opts)?;
        }
    }
}

/// `zdiff3` can empty both sides of a conflict after an unterminated last
/// line; its marker was glued to that line. Random files rarely hit it.
#[test]
fn pinned_unterminated_zdiff3() {
    let files = [
        "c\n\nb\n\nb\nc\n}\n}\nc",
        "c\n\n\nb\n}\nc\n}",
        "c\n\nb\n\nb\n}\nc\n}",
    ];
    for eol in ["\n", "\r\n"] {
        let files = files.map(|s| s.replace('\n', eol));
        for opts in all_opts() {
            check_markers(&files, &opts).unwrap();
            check_keeps_added(&files, &opts).unwrap();
        }
    }
}

#[test]
fn generator_reaches_the_merge() {
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = files();
    let samples: Vec<_> = (0..512)
        .map(|_| strategy.new_tree(&mut runner).unwrap().current())
        // The merge returns early on these.
        .filter(|[b, o, t]| o != t && o != b && t != b)
        .collect();
    for diff_algorithm in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        let opts = MergeOptions {
            diff_algorithm,
            ..MergeOptions::default()
        };
        // Clean, conflicts, clean with a decorator in base, CRLF, unterminated.
        let mut reached = [0; 5];
        for [b, o, t] in &samples {
            let clean = merge(b, o, t, &opts).is_clean();
            let any = |f: fn(&str) -> bool| [b, o, t].into_iter().any(|s| f(s));
            for (n, hit) in reached.iter_mut().zip([
                clean,
                !clean,
                clean && b.lines().any(|l| l.starts_with('@')),
                any(|s| s.contains("\r\n")),
                any(|s| !s.is_empty() && !s.ends_with('\n')),
            ]) {
                *n += usize::from(hit);
            }
        }
        eprintln!(
            "{diff_algorithm:?}: [clean, conflict, clean with @, CRLF, unterminated] {reached:?}"
        );
        let floors = [40, 140, 30, 95, 70];
        assert!(
            reached.iter().zip(floors).all(|(n, min)| *n >= min),
            "{diff_algorithm:?}: {reached:?} is below {floors:?}"
        );
    }
}
