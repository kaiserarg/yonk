//! Definitions that share a line, edited, added, deleted, renamed, split and
//! joined on each side, checked against an independent three-way merge of the
//! list of definitions (`merge/shared_line.rs`).
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::path::Path;
use yonk_core::{
    merge::{merge_files_report, FallbackReason, MergeOptions, MergeReport, MergeStrategy},
    merge_files,
    parse::parse_entities,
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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// `function f0() { return 10; }`
    Function,
    /// `class C0 extends B10 {}`
    Class,
    /// `class C0 { v = 10; }`
    Holder,
    /// `x0 = 10;`, in a class
    Field,
    /// `m0() { return 10; }`, in a class
    Method,
}

#[derive(Clone, Debug, PartialEq)]
struct Def {
    id: usize,
    kind: Kind,
    /// Who named it and who wrote its value: `b`, `o` or `t`.
    name: char,
    val: char,
    /// Written over three lines (functions and methods only).
    block: bool,
    /// On the line the previous definition ends on.
    same_line: bool,
}

impl Def {
    fn render(&self, pad: &str) -> String {
        let id = self.id;
        let name = match self.name {
            'b' => id.to_string(),
            side => format!("{id}{side}"),
        };
        let val = 1000 + id * 10 + "bot".find(self.val).unwrap();
        let body = if self.block {
            format!("{{\n{pad}  return {val};\n{pad}}}")
        } else {
            format!("{{ return {val}; }}")
        };
        match self.kind {
            Kind::Function => format!("function f{name}() {body}"),
            Kind::Class => format!("class C{name} extends B{val} {{}}"),
            Kind::Holder => format!("class C{name} {{ v = {val}; }}"),
            Kind::Field => format!("x{name} = {val};"),
            Kind::Method => format!("m{name}() {body}"),
        }
    }
}

#[derive(Clone, Debug)]
struct Case {
    ts: bool,
    /// The definitions are members of one class.
    members: bool,
    /// A blank line between lines of definitions.
    blank: bool,
    versions: [Vec<Def>; 3],
    /// The base index each side's new definition goes in front of.
    gaps: [Option<usize>; 2],
}

impl Case {
    fn path(&self) -> &'static Path {
        Path::new(if self.ts { "gen.ts" } else { "gen.js" })
    }

    fn lang(&self) -> Language {
        Language::from_path(self.path()).unwrap()
    }

    fn render(&self, defs: &[Def]) -> String {
        let pad = if self.members { "  " } else { "" };
        let mut s = String::new();
        for (i, d) in defs.iter().enumerate() {
            if i > 0 {
                s.push_str(match (d.same_line, self.blank) {
                    (true, _) => " ",
                    (_, true) => "\n\n",
                    _ => "\n",
                });
            }
            if i == 0 || !d.same_line {
                s.push_str(pad);
            }
            s.push_str(&d.render(pad));
        }
        if !defs.is_empty() {
            s.push('\n');
        }
        if self.members {
            s = format!("class Box {{\n{s}}}\nfunction tail() {{ return 9; }}\n");
        }
        s
    }

    fn files(&self) -> [String; 3] {
        self.versions.each_ref().map(|v| self.render(v))
    }

    /// Every text a clean merge may have, without whitespace: layout may come
    /// from either side. Empty where the merge must conflict.
    fn expected(&self) -> Vec<String> {
        let [b, o, t] = &self.versions;
        let find = |v: &[Def], id| v.iter().find(|d| d.id == id).cloned();
        let mut kept = Vec::new();
        for d in b {
            kept.push(match (find(o, d.id), find(t, d.id)) {
                (None, None) => None,
                (Some(x), None) | (None, Some(x)) => {
                    if (x.name, x.val) != (d.name, d.val) {
                        return Vec::new();
                    }
                    None
                }
                (Some(x), Some(y)) => {
                    let (Some(name), Some(val)) =
                        (pick(d.name, x.name, y.name), pick(d.val, x.val, y.val))
                    else {
                        return Vec::new();
                    };
                    Some(Def {
                        name,
                        val,
                        ..d.clone()
                    })
                }
            });
        }
        [[0, 1], [1, 0]]
            .into_iter()
            .map(|order| {
                let mut out = Vec::new();
                for at in 0..=b.len() {
                    for side in order {
                        if self.gaps[side] == Some(at) {
                            out.extend(find(&self.versions[side + 1], ADDED[side]));
                        }
                    }
                    out.extend(kept.get(at).cloned().flatten());
                }
                squeeze(&self.render(&out))
            })
            .collect()
    }
}

/// The ids of the definitions ours and theirs add.
const ADDED: [usize; 2] = [50, 60];

/// The three-way merge of one value, `None` where both sides changed it.
fn pick(b: char, o: char, t: char) -> Option<char> {
    match () {
        () if o == b || o == t => Some(t),
        () if t == b => Some(o),
        () => None,
    }
}

fn squeeze(s: &str) -> String {
    s.split_whitespace().collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Edit,
    Add,
    Delete,
    Rename,
    /// Split the line in front of a definition, or join it.
    Toggle,
}

fn delete(defs: &mut Vec<Def>, at: usize) {
    let gone = defs.remove(at);
    if let Some(next) = defs.get_mut(at) {
        next.same_line &= gone.same_line;
    }
}

fn bases() -> impl Strategy<Value = Case> {
    let def = (
        any::<u8>(),
        prop::bool::weighted(0.25),
        prop::bool::weighted(0.5),
    );
    (
        any::<[bool; 3]>(),
        any::<u8>(),
        prop::bool::weighted(0.2),
        prop::collection::vec(def, 2..=6),
        any::<usize>(),
    )
        .prop_map(|([ts, members, blank], kind, mixed, defs, shared)| {
            let kinds: &[Kind] = if members {
                &[Kind::Field, Kind::Method]
            } else {
                &[Kind::Function, Kind::Class, Kind::Holder]
            };
            // At least one line is shared.
            let shared = 1 + shared % (defs.len() - 1);
            let base: Vec<_> = defs
                .into_iter()
                .enumerate()
                .map(|(id, (own, block, same_line))| {
                    let kind = kinds[usize::from(if mixed { own } else { kind }) % kinds.len()];
                    Def {
                        id,
                        kind,
                        name: 'b',
                        val: 'b',
                        block: block && matches!(kind, Kind::Function | Kind::Method),
                        same_line: id > 0 && (same_line || id == shared),
                    }
                })
                .collect();
            Case {
                ts,
                members,
                blank,
                versions: [base.clone(), base.clone(), base],
                gaps: [None; 2],
            }
        })
}

fn cases() -> impl Strategy<Value = Case> {
    let op = (
        prop_oneof![
            5 => Just(Op::Edit),
            2 => Just(Op::Add),
            2 => Just(Op::Delete),
            2 => Just(Op::Rename),
            2 => Just(Op::Toggle),
        ],
        // How far from the definition both sides aim at.
        prop_oneof![4 => Just(0usize), 3 => Just(1), 2 => 2usize..6],
        any::<bool>(),
    );
    (bases(), any::<usize>(), op.clone(), op).prop_map(|(mut c, focus, ours, theirs)| {
        let n = c.versions[0].len();
        for (side, (op, off, flag)) in [ours, theirs].into_iter().enumerate() {
            let ver = ['o', 't'][side];
            let at = (focus % n + off) % n;
            let defs = &mut c.versions[side + 1];
            match op {
                Op::Edit => defs[at].val = ver,
                Op::Rename => defs[at].name = ver,
                Op::Delete => delete(defs, at),
                Op::Toggle => {
                    let at = at.max(1);
                    defs[at].same_line = !defs[at].same_line;
                }
                Op::Add => {
                    let gap = (focus % n + off) % (n + 1);
                    let new = Def {
                        id: ADDED[side],
                        name: 'b',
                        val: ver,
                        same_line: gap > 0 && flag,
                        ..defs[at].clone()
                    };
                    defs.insert(gap, new);
                    if gap == 0 {
                        // The new first definition shares the line, or not.
                        defs[1].same_line = flag;
                    }
                    c.gaps[side] = Some(gap);
                }
            }
        }
        c
    })
}

/// Both sides give one definition on a shared line another value; one side
/// may also split or join a line.
fn rivals() -> impl Strategy<Value = Case> {
    (
        bases(),
        any::<usize>(),
        prop::option::weighted(0.25, (0usize..2, any::<usize>())),
    )
        .prop_map(|(mut c, sel, toggle)| {
            let base = &c.versions[0];
            let shared: Vec<_> = (0..base.len())
                .filter(|&i| base[i].same_line || base.get(i + 1).is_some_and(|d| d.same_line))
                .collect();
            let at = shared[sel % shared.len()];
            let n = base.len();
            c.versions[1][at].val = 'o';
            c.versions[2][at].val = 't';
            if let Some((side, at)) = toggle {
                let d = &mut c.versions[side + 1][1 + at % (n - 1)];
                d.same_line = !d.same_line;
            }
            c
        })
}

fn merge(c: &Case, b: &str, o: &str, t: &str) -> MergeReport {
    merge_files_report(c.path(), b, o, t, &MergeOptions::default()).unwrap()
}

/// The merge in both side orders, and everything needed to debug it.
fn both_orders(c: &Case) -> ([MergeReport; 2], String) {
    let [b, o, t] = c.files();
    let runs = [(&o, &t), (&t, &o)].map(|(o, t)| merge(c, &b, o, t));
    let ctx = format!(
        "{}\nbase\n{b}\nours\n{o}\ntheirs\n{t}\nmerged {:?}\n{}\nswapped {:?}\n{}",
        c.path().display(),
        runs[0].strategy,
        runs[0].outcome.text(),
        runs[1].strategy,
        runs[1].outcome.text()
    );
    (runs, ctx)
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn generated_files_parse(c in cases(), r in rivals()) {
        for c in [c, r] {
            for src in c.files() {
                prop_assert!(parse_entities(c.lang(), &src).is_ok(), "{src}");
            }
        }
    }

    #[test]
    fn one_sided_and_identical(c in cases()) {
        let [b, o, t] = c.files();
        for x in [&o, &t] {
            for (ours, theirs) in [(x, &b), (&b, x), (x, x)] {
                let r = merge_files(c.path(), &b, ours, theirs, &MergeOptions::default()).unwrap();
                prop_assert!(r.conflicts() == 0 && r.text() == x, "{b}\n{x}\n{r:?}");
            }
        }
    }

    #[test]
    fn definitions_survive(c in cases()) {
        let want = c.expected();
        let (runs, ctx) = both_orders(&c);
        prop_assert_eq!(
            runs[0].outcome.conflicts() == 0,
            runs[1].outcome.conflicts() == 0,
            "swapping changes the status\n{}",
            ctx
        );
        for r in runs.iter().filter(|r| r.outcome.conflicts() == 0) {
            let text = r.outcome.text();
            prop_assert!(!want.is_empty(), "must conflict\n{}", ctx);
            prop_assert!(want.contains(&squeeze(text)), "want one of {:?}\n{}", want, ctx);
            prop_assert!(parse_entities(c.lang(), text).is_ok(), "{}", ctx);
        }
    }

    #[test]
    fn rival_edits_conflict(c in rivals()) {
        let (runs, ctx) = both_orders(&c);
        prop_assert!(runs.iter().all(|r| r.outcome.conflicts() > 0), "{}", ctx);
    }

    #[test]
    fn damaged_inputs(
        c in cases(),
        pos in any::<usize>(),
        junk in "[(){}\"'\x60:;é✓\\t\\n ]{1,40}",
    ) {
        let files = c.files();
        for i in 0..3 {
            // Generated files are ASCII, so every offset is a char boundary.
            let src = &files[i];
            let p = pos % (src.len() + 1);
            let mut inserted = src.clone();
            inserted.insert_str(p, &junk);
            let start = src[..p].rfind('\n').map_or(0, |n| n + 1);
            let line = src[start..].split_inclusive('\n').next().unwrap_or_default();
            let duplicate = format!("{}{line}{}", &src[..start], &src[start..]);
            for bad in [&src[..p], &inserted, &duplicate, &junk] {
                let mut args = files.each_ref().map(String::as_str);
                args[i] = bad;
                let [b, o, t] = args;
                prop_assert!(
                    merge_files(c.path(), b, o, t, &MergeOptions::default()).is_ok(),
                    "{args:?}"
                );
            }
        }
    }
}

/// The names on each shared line.
fn shared_lines(defs: &[Def]) -> Vec<Vec<(usize, char)>> {
    let mut lines: Vec<Vec<_>> = Vec::new();
    for d in defs {
        match lines.last_mut().filter(|_| d.same_line) {
            Some(line) => line.push((d.id, d.name)),
            None => lines.push(vec![(d.id, d.name)]),
        }
    }
    lines.retain(|line| line.len() > 1);
    lines
}

/// `join` ran on real shared lines, both ways: an entity merge means it joined
/// them (what it declines always goes to the line merge as `Ambiguous`).
#[test]
fn generator_reaches_shared_line() {
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    let [mut joined, mut declined, mut clean, mut conflict] = [0; 4];
    let [mut ts, mut js, mut top, mut members] = [0; 4];
    for _ in 0..1024 {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        if !c.versions.iter().all(|v| v.iter().any(|d| d.same_line)) {
            continue;
        }
        let [b, o, t] = c.files();
        let r = merge(&c, &b, &o, &t);
        match r.strategy {
            MergeStrategy::Entity | MergeStrategy::GitIdentical => {
                joined += 1;
                // Lines with one first name have the same members everywhere,
                // or a member could vanish from the checks by name.
                let lines: Vec<_> = c.versions.iter().flat_map(|v| shared_lines(v)).collect();
                for (x, y) in lines.iter().flat_map(|x| lines.iter().map(move |y| (x, y))) {
                    assert!(x[0] != y[0] || x == y, "{b}\n{o}\n{t}\n{r:?}");
                }
                *(if c.ts { &mut ts } else { &mut js }) += 1;
                *(if c.members { &mut members } else { &mut top }) += 1;
                if r.strategy == MergeStrategy::Entity {
                    *(if r.outcome.conflicts() == 0 {
                        &mut clean
                    } else {
                        &mut conflict
                    }) += 1;
                }
            }
            MergeStrategy::Line(FallbackReason::Ambiguous) => declined += 1,
            _ => (),
        }
    }
    let got = [joined, declined, clean, conflict, ts, js, top, members];
    eprintln!("joined, declined, clean, conflict, ts, js, top, members: {got:?}");
    // The fixed sample gives [186, 652, 63, 104, 98, 88, 76, 110].
    let min = [90, 320, 30, 50, 45, 40, 35, 55];
    assert!(got.iter().zip(min).all(|(g, m)| *g >= m), "{got:?}");
}
