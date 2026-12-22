//! Narrowed conflict blocks (`merge/narrow.rs`) are lossless in every
//! conflict style, checked through `merge_files` (bead yonk-92vy).

use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::path::Path;
use yonk_core::{
    line::{self, ConflictStyle, DiffAlgorithm, MergeLevel},
    merge::{merge_files_report, MergeOptions, MergeStrategy},
    merge_files, MergeOutcome,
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

const STYLES: [ConflictStyle; 3] = [
    ConflictStyle::Merge,
    ConflictStyle::Diff3,
    ConflictStyle::Zdiff3,
];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Lang {
    Ts,
    Py,
    Go,
}

impl Lang {
    fn path(self) -> &'static Path {
        Path::new(match self {
            Lang::Ts => "gen.ts",
            Lang::Py => "gen.py",
            Lang::Go => "gen.go",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Shape {
    /// Both sides add `added()` with different bodies at the same slot.
    Add,
    /// Ours bumps the major version constant, theirs the minor one.
    Version,
    /// Both sides replace the same unique line of one function.
    Modify,
}

#[derive(Debug, Clone, Copy)]
struct Opts {
    /// 0 means the default.
    marker_size: usize,
    /// The merge driver's setup, else `git merge-file`'s.
    driver: bool,
}

impl Opts {
    fn size(self) -> usize {
        match self.marker_size {
            0 => line::DEFAULT_MARKER_SIZE,
            n => n,
        }
    }

    fn merge(self, style: ConflictStyle) -> MergeOptions {
        let (diff_algorithm, level) = if self.driver {
            (DiffAlgorithm::Histogram, MergeLevel::Zealous)
        } else {
            (DiffAlgorithm::Myers, MergeLevel::ZealousAlnum)
        };
        MergeOptions {
            line: line::MergeOptions {
                style,
                marker_size: self.marker_size,
                diff_algorithm,
                level,
            },
            ..MergeOptions::default()
        }
    }
}

#[derive(Debug, Clone)]
struct Case {
    lang: Lang,
    shape: Shape,
    opts: Opts,
    base: String,
    ours: String,
    theirs: String,
}

/// One line of a function body.
#[derive(Debug, Clone, Copy)]
enum Stmt {
    Step(u8),
    Blank,
    /// A multi-line string holding a line that looks like a marker: its
    /// character, and whether it is one longer or one shorter than the
    /// markers (the same length would make the output ambiguous).
    Marker(u8, bool),
}

fn stmt() -> impl Strategy<Value = Stmt> {
    prop_oneof![
        6 => (0u8..3).prop_map(Stmt::Step),
        2 => Just(Stmt::Blank),
        1 => (0u8..4, any::<bool>()).prop_map(|(c, l)| Stmt::Marker(c, l)),
    ]
}

fn call(lang: Lang, name: &str) -> String {
    match lang {
        Lang::Ts => format!("  {name};\n"),
        Lang::Py => format!("    {name}\n"),
        Lang::Go => format!("\t{name}\n"),
    }
}

fn body(lang: Lang, size: usize, stmts: &[Stmt]) -> String {
    let mut s = String::new();
    for &st in stmts {
        match st {
            Stmt::Step(n) => s.push_str(&call(lang, &format!("step({n})"))),
            Stmt::Blank => s.push('\n'),
            Stmt::Marker(c, longer) => {
                let (ch, label) =
                    [('<', " ours"), ('|', " base"), ('=', ""), ('>', " theirs")][usize::from(c)];
                let n = if longer { size + 1 } else { size - 1 };
                let m = format!("{}{label}", String::from(ch).repeat(n));
                s.push_str(&match lang {
                    Lang::Ts => format!("  log(`\n{m}\n`);\n"),
                    Lang::Py => format!("    log(\"\"\"\n{m}\n\"\"\")\n"),
                    Lang::Go => format!("\tlog(`\n{m}\n`)\n"),
                });
            }
        }
    }
    s
}

fn func(lang: Lang, name: &str, body: &str) -> String {
    // No trailing blank lines: they are text outside the unit, so one that
    // only one side has would rightly be merged into both.
    let body = format!("{}\n", body.trim_end_matches('\n'));
    match lang {
        Lang::Ts => format!("function {name}() {{\n{body}}}\n"),
        Lang::Py => format!("def {name}():\n{body}"),
        Lang::Go => format!("func {name}() {{\n{body}}}\n"),
    }
}

/// A multi-line constant whose versions differ in the middle line only.
fn version(lang: Lang, name: &str, n: u8) -> String {
    match lang {
        Lang::Ts => format!("export const {name} = Number(\n  {n}\n);\n"),
        Lang::Py => format!("{name} = (\n    {n}\n)\n"),
        Lang::Go => format!("const {name} = 0 +\n\t{n} +\n\t0\n"),
    }
}

/// Units with the same separator throughout and no trailing blank lines.
fn file(lang: Lang, units: &[String]) -> String {
    let (header, sep) = match lang {
        Lang::Ts => ("", "\n"),
        Lang::Py => ("", "\n\n"),
        Lang::Go => ("package m\n\n", "\n"),
    };
    format!("{header}{}", units.join(sep))
}

fn finish(text: &str, crlf: bool, newline: bool) -> String {
    let text = if newline {
        text
    } else {
        text.strip_suffix('\n').unwrap_or(text)
    };
    if crlf {
        text.replace('\n', "\r\n")
    } else {
        text.to_owned()
    }
}

fn cases() -> impl Strategy<Value = Case> {
    let kind = (
        prop_oneof![Just(Lang::Ts), Just(Lang::Py), Just(Lang::Go)],
        prop_oneof![3 => Just(Shape::Add), 2 => Just(Shape::Version), 1 => Just(Shape::Modify)],
        (prop::sample::select(vec![0usize, 3, 7, 12]), any::<bool>()),
    );
    let part = |max| prop::collection::vec(stmt(), 0..max);
    let funcs = prop::collection::vec(part(5), 2..4);
    // Prefix, middle and suffix of the added body (or around a Modify line).
    let parts = (part(5), part(9), part(5));
    // Slot, second clash, CRLF, final newline of ours and of theirs.
    let layout = (
        0usize..4,
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
    );
    (kind, funcs, parts, layout).prop_map(
        |((lang, shape, (marker_size, driver)), funcs, (pre, mid, post), layout)| {
            let (slot, second, crlf, nl_ours, nl_theirs) = layout;
            let opts = Opts {
                marker_size,
                driver,
            };
            let body = |s: &[Stmt]| body(lang, opts.size(), s);
            let mut units: Vec<String> = funcs
                .iter()
                .enumerate()
                .map(|(i, stmts)| {
                    let b = call(lang, "step(9)") + &body(stmts);
                    func(lang, &format!("f{i}"), &b)
                })
                .collect();
            let at = slot % (units.len() + 1);
            // The final newline is one flag for all, except for a unit added
            // at the end, where each version has its own.
            let mut newlines = [nl_ours; 3];
            let [base, ours, theirs] = match shape {
                Shape::Add => {
                    let added = |clash: &str, clash2: &str| {
                        let mut b = call(lang, "step(8)") + &body(&pre);
                        b += &call(lang, clash);
                        b += &body(&mid);
                        if second {
                            b += &call(lang, clash2);
                        }
                        b += &body(&post);
                        func(lang, "added", &b)
                    };
                    let with = |unit: String| {
                        let mut v = units.clone();
                        v.insert(at, unit);
                        file(lang, &v)
                    };
                    if at == units.len() {
                        newlines[2] = nl_theirs;
                    }
                    [
                        file(lang, &units),
                        with(added("only_ours()", "ours_too()")),
                        with(added("only_theirs()", "theirs_too()")),
                    ]
                }
                Shape::Version => {
                    let with = |major, minor| {
                        let mut v = vec![version(lang, "MAJOR_VERSION", major)];
                        v.push(units[0].clone());
                        v.push(version(lang, "MINOR_VERSION", minor));
                        v.extend_from_slice(&units[1..]);
                        file(lang, &v)
                    };
                    [with(1, 1), with(2, 1), with(1, 2)]
                }
                Shape::Modify => {
                    let target = at.min(units.len() - 1);
                    let mut with = |line: &str| {
                        let b = body(&pre) + &call(lang, line) + &body(&post);
                        units[target] = func(lang, &format!("f{target}"), &b);
                        file(lang, &units)
                    };
                    [with("unique()"), with("only_ours()"), with("only_theirs()")]
                }
            };
            Case {
                lang,
                shape,
                opts,
                base: finish(&base, crlf, newlines[0]),
                ours: finish(&ours, crlf, newlines[1]),
                theirs: finish(&theirs, crlf, newlines[2]),
            }
        },
    )
}

/// Damage to one version: truncation, dropped, shuffled and re-ended lines,
/// non-ASCII text.
#[derive(Debug, Clone)]
struct Damage(Vec<(u8, prop::sample::Index, prop::sample::Index)>);

impl Damage {
    fn apply(&self, text: &str) -> String {
        let mut s = text.to_owned();
        for (kind, i, j) in &self.0 {
            if *kind == 0 {
                let mut at = i.index(s.len() + 1);
                while !s.is_char_boundary(at) {
                    at -= 1;
                }
                s.truncate(at);
                continue;
            }
            let mut lines: Vec<String> = s.split_inclusive('\n').map(str::to_owned).collect();
            if lines.is_empty() {
                continue;
            }
            let (i, j) = (i.index(lines.len()), j.index(lines.len()));
            match kind {
                1 => drop(lines.remove(i)),
                2 => lines.swap(i, j),
                3 => {
                    lines[i] = if lines[i].ends_with("\r\n") {
                        lines[i].replace("\r\n", "\n")
                    } else {
                        lines[i].replace('\n', "\r\n")
                    }
                }
                4 => lines.insert(i, "é ☃ 𝔘 {([\"\n".to_owned()),
                _ => lines.insert(i, lines[j].clone()),
            }
            s = lines.concat();
        }
        s
    }
}

fn damage() -> impl Strategy<Value = Damage> {
    let one = (
        0u8..6,
        any::<prop::sample::Index>(),
        any::<prop::sample::Index>(),
    );
    prop::collection::vec(one, 0..4).prop_map(Damage)
}

/// Generated cases, with every version possibly damaged.
fn garbage() -> impl Strategy<Value = Case> {
    (cases(), damage(), damage(), damage()).prop_map(|(mut c, b, o, t)| {
        c.base = b.apply(&c.base);
        c.ours = o.apply(&c.ours);
        c.theirs = t.apply(&c.theirs);
        c
    })
}

#[derive(Debug)]
enum Piece {
    Shared(String),
    Block {
        ours: String,
        base: String,
        theirs: String,
    },
}

#[derive(Clone, Copy)]
enum Side {
    Ours,
    Base,
    Theirs,
}

/// Split a merged text into shared runs and conflict blocks, checking that
/// the markers are well formed for `size` and `style`.
fn parse(text: &str, size: usize, style: ConflictStyle) -> Result<Vec<Piece>, String> {
    // Which marker a line is: 0 `<`, 1 `|`, 2 `=`, 3 `>`.
    let marker = |l: &str| {
        let m = l.strip_suffix('\n')?;
        let m = m.strip_suffix('\r').unwrap_or(m);
        [('<', " ours"), ('|', " base"), ('=', ""), ('>', " theirs")]
            .iter()
            .position(|&(ch, label)| {
                m.strip_suffix(label)
                    .is_some_and(|run| run.len() == size && run.chars().all(|c| c == ch))
            })
    };
    let with_base = style != ConflictStyle::Merge;
    let mut pieces = Vec::new();
    let mut shared = String::new();
    let mut sections: [String; 3] = Default::default();
    // The section being read, if inside a block.
    let mut at: Option<usize> = None;
    for l in text.split_inclusive('\n') {
        match (at, marker(l)) {
            (None, Some(0)) => {
                pieces.push(Piece::Shared(std::mem::take(&mut shared)));
                at = Some(0);
            }
            (Some(0), Some(1)) if with_base => at = Some(1),
            (Some(0), Some(2)) if !with_base => at = Some(2),
            (Some(1), Some(2)) => at = Some(2),
            (Some(2), Some(3)) => {
                let [ours, base, theirs] = std::mem::take(&mut sections);
                pieces.push(Piece::Block { ours, base, theirs });
                at = None;
            }
            (_, Some(n)) => return Err(format!("marker {n} out of order: {l:?}")),
            (None, None) => shared.push_str(l),
            (Some(s), None) => sections[s].push_str(l),
        }
    }
    if at.is_some() {
        return Err("unclosed block".to_owned());
    }
    pieces.push(Piece::Shared(shared));
    Ok(pieces)
}

/// The file with every block resolved to `side`.
fn pick(pieces: &[Piece], side: Side) -> String {
    pieces
        .iter()
        .map(|p| match p {
            Piece::Shared(s) => s,
            Piece::Block { ours, base, theirs } => match side {
                Side::Ours => ours,
                Side::Base => base,
                Side::Theirs => theirs,
            },
        })
        .map(String::as_str)
        .collect()
}

/// Byte equality, except that a text without a final newline may gain one:
/// a marker has to start on its own line.
fn same(got: &str, want: &str) -> bool {
    got == want
        || (!want.ends_with('\n')
            && got
                .strip_prefix(want)
                .is_some_and(|rest| rest == "\n" || rest == "\r\n"))
}

fn merge(c: &Case, style: ConflictStyle, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files(c.lang.path(), &c.base, ours, theirs, &c.opts.merge(style))
        .unwrap_or_else(|e| panic!("{e}: {style:?} {c:?}"))
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn narrowed_blocks_are_lossless(c in cases()) {
        for style in STYLES {
            for (ours, theirs) in [(&c.ours, &c.theirs), (&c.theirs, &c.ours)] {
                let r = merge_files_report(
                    c.lang.path(), &c.base, ours, theirs, &c.opts.merge(style),
                ).expect("never errors");
                let text = r.outcome.text();
                let ctx = format!("{style:?} {c:?}\n{ours}-- merged\n{text}");
                prop_assert!(r.outcome.conflicts() > 0, "false clean merge: {ctx}");
                let pieces = parse(text, c.opts.size(), style)
                    .map_err(|e| TestCaseError::fail(format!("{e}: {ctx}")))?;
                let blocks = pieces.iter().filter(|p| matches!(p, Piece::Block { .. })).count();
                prop_assert_eq!(blocks, r.outcome.conflicts(), "{}", ctx);
                prop_assert!(same(&pick(&pieces, Side::Ours), ours), "ours: {}", ctx);
                prop_assert!(same(&pick(&pieces, Side::Theirs), theirs), "theirs: {}", ctx);
                // zdiff3 also moves out lines the base lacks, as git does.
                if style != ConflictStyle::Diff3 {
                    continue;
                }
                if c.shape == Shape::Add && r.strategy == MergeStrategy::Entity {
                    // A unit both sides added has no base; the lines they
                    // share are outside the blocks (see `narrow.rs`).
                    for p in &pieces {
                        if let Piece::Block { base, .. } = p {
                            prop_assert_eq!(base.as_str(), "", "{}", ctx);
                        }
                    }
                } else {
                    prop_assert!(same(&pick(&pieces, Side::Base), &c.base), "base: {}", ctx);
                }
            }
        }
    }

    #[test]
    fn trivial_merges_are_exact(c in prop_oneof![cases(), garbage()]) {
        let (b, x) = (&c.base, &c.ours);
        for style in STYLES {
            for (ours, theirs) in [(x, b), (b, x), (x, x)] {
                let out = merge(&c, style, ours, theirs);
                prop_assert_eq!(out, MergeOutcome::Clean(x.clone()), "{:?} {:?}", style, c);
            }
        }
    }

    #[test]
    fn garbage_never_panics_or_hides_a_conflict(c in garbage()) {
        let mut conflicted = [false; 3];
        let mut outputs = Vec::new();
        for (i, style) in STYLES.into_iter().enumerate() {
            let out = merge(&c, style, &c.ours, &c.theirs);
            let swapped = merge(&c, style, &c.theirs, &c.ours);
            conflicted[i] = out.conflicts() > 0;
            prop_assert_eq!(
                conflicted[i], swapped.conflicts() > 0,
                "swap: {:?} {:?}\n{}\n-- swapped\n{}", style, c, out.text(), swapped.text()
            );
            outputs.push(out);
        }
        for i in [1, 2] {
            let ctx = format!("{:?} {c:?}\n{}", STYLES[i], outputs[i].text());
            prop_assert!(!conflicted[0] || conflicted[i], "clean: {}", ctx);
            // The other way round is allowed only for blocks whose sides are
            // the same text: the merge style's refinement drops those, as git
            // does (`refine_conflicts` in `line.rs`), while diff3 and zdiff3
            // must show the base and so keep them.
            if conflicted[i] && !conflicted[0] {
                let pieces = parse(outputs[i].text(), c.opts.size(), STYLES[i])
                    .map_err(|e| TestCaseError::fail(format!("{e}: {ctx}")))?;
                for p in &pieces {
                    if let Piece::Block { ours, theirs, .. } = p {
                        prop_assert_eq!(ours, theirs, "merge style is clean: {}", ctx);
                    }
                }
            }
        }
    }
}

/// The properties above would hold for whole-unit blocks too: require cases
/// where the blocks are smaller, for each language, style and shape.
#[test]
fn generator_reaches_narrowing() {
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    let mut narrowed = [[[0; 2]; 3]; 3];
    for _ in 0..256 {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        // Lines of ours' whole conflicted units (for Add, at most: the line
        // count it adds less its one or two separator lines).
        let (shape, whole) = match c.shape {
            Shape::Add => {
                let added = c.ours.lines().count() - c.base.lines().count();
                (0, added.saturating_sub(2))
            }
            Shape::Version => (1, 6),
            Shape::Modify => continue,
        };
        for (s, style) in STYLES.into_iter().enumerate() {
            let r = merge_files_report(
                c.lang.path(),
                &c.base,
                &c.ours,
                &c.theirs,
                &c.opts.merge(style),
            )
            .expect("never errors");
            let pieces = parse(r.outcome.text(), c.opts.size(), style).unwrap();
            let inside: usize = pieces
                .iter()
                .map(|p| match p {
                    Piece::Block { ours, .. } => ours.lines().count(),
                    Piece::Shared(_) => 0,
                })
                .sum();
            if r.strategy == MergeStrategy::Entity && inside < whole {
                narrowed[c.lang as usize][s][shape] += 1;
            }
        }
    }
    eprintln!("narrowed [lang][style][add, version]: {narrowed:?}");
    assert!(
        narrowed.iter().flatten().flatten().all(|&n| n > 0),
        "{narrowed:?}"
    );
}
