//! Check `dupes::scan::changed_fns` against a model of what a branch did to
//! each function of a file: exactly the added and changed functions count,
//! never one that was only moved, renamed, reformatted or commented.
use std::collections::HashSet;

use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::{
    dupes::{
        cache::{fingerprint_all, CachedFn},
        scan::changed_fns,
    },
    Language,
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

const LANGS: [Language; 3] = [Language::TypeScript, Language::Python, Language::Go];

/// One top-level function.
#[derive(Debug, Clone)]
struct Func {
    name: String,
    /// The operators of the body. Fingerprints ignore names, literals and
    /// comments, so only a different shape is a different function.
    shape: u8,
    /// Whether `changed_fns` must report it.
    expected: bool,
}

/// What the branch does to one base function.
///
/// Left out because the right answer is ambiguous: copying a function that
/// is also renamed or deleted (which of the two is the copy?), and giving
/// new code a name the branch removed (an edit, or a rename plus new code?).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Keep,
    Edit,
    Rename,
    RenameEdit,
    Delete,
    Copy,
}

/// How one function is laid out. Nothing here changes a token.
#[derive(Debug, Clone)]
struct Layout {
    indent: usize,
    blank: usize,
    above: bool,
    /// Body statements with a comment line before them.
    before: u8,
    /// Body statements with a trailing comment.
    after: u8,
}

fn layouts() -> impl Strategy<Value = Vec<Layout>> {
    let layout = (
        1usize..5,
        0usize..3,
        any::<bool>(),
        any::<u8>(),
        any::<u8>(),
    )
        .prop_map(|(indent, blank, above, before, after)| Layout {
            indent,
            blank,
            above,
            before,
            after,
        });
    prop::collection::vec(layout, 1..5)
}

fn render(lang: Language, funcs: &[Func], layouts: &[Layout]) -> String {
    let (comment, end) = match lang {
        Language::Python => ("#", ""),
        Language::Go => ("//", ""),
        _ => ("//", ";"),
    };
    let mut out = String::new();
    if lang == Language::Go {
        out += "package p\n";
    }
    for (f, l) in funcs.iter().zip(layouts.iter().cycle()) {
        let name = &f.name;
        out += &"\n".repeat(l.blank);
        if l.above {
            out += &format!("{comment} About {name}.\n");
        }
        let (head, init) = match lang {
            Language::Python => (format!("def {name}(x):"), "t = 1"),
            Language::Go => (format!("func {name}(x int) int {{"), "t := 1"),
            _ => (format!("function {name}(x) {{"), "let t = 1"),
        };
        let pad = " ".repeat(l.indent);
        out += &format!("{head}\n{pad}{init}{end}\n");
        for bit in 0..8 {
            let on = |mask: u8| mask & (1 << bit) != 0;
            if on(l.before) {
                out += &format!("{pad}{comment} Step {bit}.\n");
            }
            let op = if on(f.shape) { '*' } else { '+' };
            out += &format!("{pad}t = t {op} x{end}");
            if on(l.after) {
                out += &format!(" {comment} then");
            }
            out.push('\n');
        }
        out += &format!("{pad}return t{end}\n");
        if lang != Language::Python {
            out += "}\n";
        }
    }
    out
}

#[derive(Debug, Clone)]
struct Case {
    lang: Language,
    base: Vec<Func>,
    ops: Vec<Op>,
    tip: Vec<Func>,
    base_layout: Vec<Layout>,
    tip_layout: Vec<Layout>,
}

impl Case {
    fn sources(&self) -> [String; 2] {
        [
            render(self.lang, &self.base, &self.base_layout),
            render(self.lang, &self.tip, &self.tip_layout),
        ]
    }

    /// Whether functions sharing a name survive in another order.
    fn swaps_repeated_name(&self) -> bool {
        let shapes = |funcs: &[Func], other: &[Func]| -> Vec<u8> {
            funcs
                .iter()
                .filter(|f| f.name == "init")
                .map(|f| f.shape)
                .filter(|s| other.iter().any(|o| o.name == "init" && o.shape == *s))
                .collect()
        };
        shapes(&self.base, &self.tip) != shapes(&self.tip, &self.base)
    }
}

fn ops() -> impl Strategy<Value = Op> {
    prop_oneof![
        5 => Just(Op::Keep),
        1 => Just(Op::Edit),
        1 => Just(Op::Rename),
        1 => Just(Op::RenameEdit),
        1 => Just(Op::Delete),
        1 => Just(Op::Copy),
    ]
}

fn cases() -> impl Strategy<Value = Case> {
    // Per base function: is its name the repeated one, and what happens.
    let functions = prop::collection::vec((prop::bool::weighted(0.5), ops()), 1..9);
    (functions, 0u8..4)
        .prop_flat_map(|(functions, added)| {
            let mut base = Vec::new();
            let mut tip = Vec::new();
            let func = |name: String, shape: u8, expected: bool| Func {
                name,
                shape,
                expected,
            };
            for (i, (repeated, op)) in (0u8..).zip(&functions) {
                let name = if *repeated {
                    "init".to_string()
                } else {
                    format!("f{i}")
                };
                base.push(func(name.clone(), i, false));
                match op {
                    Op::Keep => tip.push(func(name, i, false)),
                    Op::Edit => tip.push(func(name, 64 + i, true)),
                    Op::Rename => tip.push(func(format!("renamed{i}"), i, false)),
                    Op::RenameEdit => tip.push(func(format!("renamed{i}"), 64 + i, true)),
                    Op::Delete => {}
                    Op::Copy => {
                        tip.push(func(name, i, false));
                        tip.push(func(format!("copy{i}"), i, true));
                    }
                }
            }
            tip.extend((0..added).map(|j| func(format!("added{j}"), 128 + j, true)));
            let ops: Vec<Op> = functions.into_iter().map(|(_, op)| op).collect();
            (
                prop::sample::select(LANGS.to_vec()),
                Just(base),
                Just(ops),
                Just(tip).prop_shuffle(),
                layouts(),
                layouts(),
            )
        })
        .prop_map(|(lang, base, ops, tip, base_layout, tip_layout)| Case {
            lang,
            base,
            ops,
            tip,
            base_layout,
            tip_layout,
        })
}

#[derive(Debug, Clone)]
enum Damage {
    Nothing,
    Truncate(usize),
    Insert(usize, String),
    DeleteLine(usize),
    DuplicateLine(usize),
    Replace(String),
}

fn damages() -> impl Strategy<Value = Damage> {
    let junk = prop::collection::vec(
        prop::sample::select(vec!["{", "}", "(", "\"", "'", "`", "é", "\0", "#", "\n"]),
        1..5,
    );
    prop_oneof![
        1 => Just(Damage::Nothing),
        2 => any::<usize>().prop_map(Damage::Truncate),
        2 => (any::<usize>(), junk).prop_map(|(at, j)| Damage::Insert(at, j.concat())),
        2 => any::<usize>().prop_map(Damage::DeleteLine),
        2 => any::<usize>().prop_map(Damage::DuplicateLine),
        1 => any::<String>().prop_map(Damage::Replace),
    ]
}

impl Damage {
    fn apply(&self, s: &mut String) {
        let boundary = |at: usize| {
            let mut at = at % (s.len() + 1);
            while !s.is_char_boundary(at) {
                at -= 1;
            }
            at
        };
        match self {
            Damage::Nothing => {}
            Damage::Truncate(at) => s.truncate(boundary(*at)),
            Damage::Insert(at, junk) => s.insert_str(boundary(*at), junk),
            Damage::DeleteLine(at) | Damage::DuplicateLine(at) => {
                let mut lines: Vec<&str> = s.split_inclusive('\n').collect();
                if lines.is_empty() {
                    return;
                }
                let at = at % lines.len();
                if matches!(self, Damage::DeleteLine(_)) {
                    lines.remove(at);
                } else {
                    lines.insert(at, lines[at]);
                }
                *s = lines.concat();
            }
            Damage::Replace(text) => s.clone_from(text),
        }
    }
}

fn key(f: &CachedFn) -> (u64, u32) {
    (f.print.exact, f.print.tokens)
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn names_exactly_the_added_and_changed(c in cases()) {
        let [base_src, tip_src] = c.sources();
        let base = fingerprint_all(c.lang, &base_src);
        let tip = fingerprint_all(c.lang, &tip_src);
        // A file that does not parse has no functions: don't pass on that.
        prop_assert_eq!(base.len(), c.base.len(), "base:\n{}", base_src);
        prop_assert_eq!(tip.len(), c.tip.len(), "tip:\n{}", tip_src);
        let want: Vec<usize> = (0..c.tip.len()).filter(|&i| c.tip[i].expected).collect();
        prop_assert_eq!(
            changed_fns(&base, &tip), want,
            "base:\n{}\ntip:\n{}", base_src, tip_src
        );
    }

    #[test]
    fn reorder_comments_and_layout_are_not_changes(
        (c, shuffled) in cases().prop_flat_map(|c| {
            let base = c.base.clone();
            (Just(c), Just(base).prop_shuffle())
        }),
    ) {
        let base_src = render(c.lang, &c.base, &c.base_layout);
        let tip_src = render(c.lang, &shuffled, &c.tip_layout);
        let base = fingerprint_all(c.lang, &base_src);
        let tip = fingerprint_all(c.lang, &tip_src);
        prop_assert_eq!(base.len(), c.base.len(), "base:\n{}", base_src);
        prop_assert_eq!(tip.len(), c.base.len(), "tip:\n{}", tip_src);
        prop_assert_eq!(
            changed_fns(&base, &tip), Vec::<usize>::new(),
            "base:\n{}\ntip:\n{}", base_src, tip_src
        );
    }

    #[test]
    fn invariants_hold_on_damaged_input(c in cases(), damage in [damages(), damages()]) {
        let mut sources = c.sources();
        for (text, d) in sources.iter_mut().zip(&damage) {
            d.apply(text);
        }
        let [base, tip] = sources.each_ref().map(|s| fingerprint_all(c.lang, s));
        let got = changed_fns(&base, &tip);
        prop_assert!(got.windows(2).all(|w| w[0] < w[1]), "not ascending: {:?}", got);
        prop_assert!(got.iter().all(|&i| i < tip.len()), "out of range: {:?}", got);
        let known: HashSet<_> = base.iter().map(key).collect();
        for (i, f) in tip.iter().enumerate() {
            prop_assert!(
                known.contains(&key(f)) || got.contains(&i),
                "missed {} in:\n{}", f.name, sources[1]
            );
        }
        for x in [&base, &tip] {
            prop_assert_eq!(changed_fns(x, x), Vec::<usize>::new());
            prop_assert_eq!(changed_fns(&[], x), (0..x.len()).collect::<Vec<_>>());
        }
    }
}

#[test]
fn generator_reaches_the_code() {
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = (cases(), damages());
    // Per language, in the order of `LANGS`.
    let mut reported = [0; 3];
    let mut renamed = [0; 3];
    let mut copied = [0; 3];
    let mut edited = [0; 3];
    let mut swapped = [0; 3];
    let mut damaged_with_functions = 0;
    let mut damaged_without = 0;
    for _ in 0..256 {
        let (c, damage) = strategy.new_tree(&mut runner).unwrap().current();
        let i = LANGS.iter().position(|l| *l == c.lang).unwrap();
        let [base, mut tip] = c.sources();
        let found = changed_fns(
            &fingerprint_all(c.lang, &base),
            &fingerprint_all(c.lang, &tip),
        );
        reported[i] += usize::from(!found.is_empty());
        renamed[i] += usize::from(c.ops.contains(&Op::Rename));
        copied[i] += usize::from(c.ops.contains(&Op::Copy));
        edited[i] += usize::from(c.ops.contains(&Op::Edit));
        swapped[i] += usize::from(c.swaps_repeated_name());
        if !matches!(damage, Damage::Nothing) {
            damage.apply(&mut tip);
            if fingerprint_all(c.lang, &tip).is_empty() {
                damaged_without += 1;
            } else {
                damaged_with_functions += 1;
            }
        }
    }
    eprintln!(
        "reported {reported:?}, renamed {renamed:?}, copied {copied:?}, edited {edited:?}, \
         swapped {swapped:?}, damaged with functions {damaged_with_functions}, \
         without {damaged_without}"
    );
    for counts in [reported, renamed, copied, edited, swapped] {
        assert!(counts.iter().all(|n| *n >= 10));
    }
    assert!(damaged_with_functions >= 10 && damaged_without >= 10);
}
