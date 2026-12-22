//! Members added, edited and deleted around block closers, checked against an
//! independent three-way merge of the block tree (`merge/split_end.rs`).
//!
//! Go and Python are left out: Go has no nested members and Python no
//! closers, so neither reaches the module.
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::path::Path;
use yonk_core::{
    line,
    merge::{merge_files_report, MergeOptions, MergeReport, MergeStrategy},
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

/// A leaf (`m<id>`, one body line) or a block (`K<id>`).
#[derive(Clone, Debug, PartialEq)]
struct Node {
    id: usize,
    ver: char,
    kids: Option<Vec<Node>>,
}

fn leaf(id: usize, ver: char) -> Node {
    Node {
        id,
        ver,
        kids: None,
    }
}

impl Node {
    fn name(&self) -> String {
        let prefix = if self.kids.is_some() { 'K' } else { 'm' };
        format!("{prefix}{}", self.id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Layout {
    Ts,
    Js,
    Spec,
    Java,
    Rust,
}

impl Layout {
    fn path(self) -> &'static Path {
        Path::new(match self {
            Layout::Ts => "gen.ts",
            Layout::Js => "gen.js",
            Layout::Spec => "gen.spec.ts",
            Layout::Java => "Gen.java",
            Layout::Rust => "gen.rs",
        })
    }
    fn lang(self) -> Language {
        Language::from_path(self.path()).unwrap()
    }
    fn suite(self) -> bool {
        matches!(self, Layout::Js | Layout::Spec)
    }
    fn depth(self) -> usize {
        match self {
            Layout::Ts => 1,
            Layout::Js | Layout::Spec => 3,
            Layout::Java | Layout::Rust => 2,
        }
    }
}

/// How one case is written, the same in all three versions.
#[derive(Clone, Copy, Debug)]
struct Style {
    layout: Layout,
    semi: bool,
    blank: bool,
    trailing: bool,
    unterminated: bool,
    joined: bool,
}

impl Style {
    fn render(self, roots: &[Node]) -> String {
        let mut s = self.list(roots, 0);
        if self.trailing {
            s.push('\n');
        }
        if self.unterminated {
            s.truncate(s.trim_end_matches('\n').len());
        }
        s
    }

    fn list(self, nodes: &[Node], depth: usize) -> String {
        let items: Vec<_> = nodes.iter().map(|n| self.node(n, depth)).collect();
        items.join(if self.blank { "\n" } else { "" })
    }

    fn node(self, n: &Node, depth: usize) -> String {
        let pad = "  ".repeat(depth);
        let name = n.name();
        let semi = if self.semi { ";" } else { "" };
        let closer = if self.layout.suite() && (n.kids.is_some() || depth > 0) {
            format!("}}){semi}")
        } else {
            "}".to_owned()
        };
        let Some(kids) = &n.kids else {
            let token = format!("{name}_{}", n.ver);
            return match self.layout {
                Layout::Java if depth == 0 => {
                    format!("class {name} {{\n  void f() {{\n    run({token});\n  }}\n{closer}\n")
                }
                layout => {
                    let head = match layout {
                        Layout::Ts if depth > 0 => format!("{name}() {{"),
                        Layout::Js | Layout::Spec if depth > 0 => {
                            format!("it('{name}', function () {{")
                        }
                        Layout::Java => format!("void {name}() {{"),
                        Layout::Rust => format!("fn {name}() {{"),
                        _ => format!("function {name}() {{"),
                    };
                    format!("{pad}{head}\n{pad}  run({token});\n{pad}{closer}\n")
                }
            };
        };
        let head = match self.layout {
            Layout::Ts => format!("class {name} {{"),
            Layout::Js | Layout::Spec => format!("describe('{name}', function () {{"),
            Layout::Java if depth == 0 => format!("class {name} {{"),
            Layout::Java => format!("static class {name} {{"),
            Layout::Rust => format!("mod {name} {{"),
        };
        let mut s = format!("{pad}{head}\n{}", self.list(kids, depth + 1));
        if self.joined && !kids.is_empty() {
            s.pop();
            s = s + &closer + "\n";
        } else {
            s = s + &pad + &closer + "\n";
        }
        s
    }
}

/// Every name and token with the blocks around it, sorted, and the numbers of
/// `}` and `)`. `None` if the brackets don't balance.
type Facts = (Vec<(String, String)>, [usize; 2]);

fn facts(text: &str) -> Option<Facts> {
    let mut records = Vec::new();
    let mut closers = [0; 2];
    let mut stack: Vec<(char, String)> = Vec::new();
    let mut last = String::new();
    let mut word = String::new();
    for c in text.chars().chain(['\n']) {
        if c.is_ascii_alphanumeric() || c == '_' {
            word.push(c);
            continue;
        }
        let name = word.split('_').next().unwrap_or_default();
        if name.len() > 1
            && name.starts_with(['K', 'm'])
            && name.chars().skip(1).all(|c| c.is_ascii_digit())
        {
            let path: Vec<_> = stack
                .iter()
                .filter(|(c, _)| *c == '{')
                .map(|(_, n)| n.as_str())
                .collect();
            records.push((word.clone(), path.join("/")));
            if name == word {
                last.clone_from(&word);
            }
        }
        word.clear();
        match c {
            '{' => stack.push((c, std::mem::take(&mut last))),
            '(' => stack.push((c, String::new())),
            '}' | ')' => {
                let (open, i) = if c == '}' { ('{', 0) } else { ('(', 1) };
                if stack.pop()?.0 != open {
                    return None;
                }
                closers[i] += 1;
                if c == '}' {
                    last.clear();
                }
            }
            _ => (),
        }
    }
    records.sort();
    stack.is_empty().then_some((records, closers))
}

/// [`facts`] as the model says they are.
fn model_facts(style: Style, roots: &[Node]) -> Facts {
    fn walk(style: Style, nodes: &[Node], path: &[String], out: &mut Vec<(String, String)>) {
        for n in nodes {
            out.push((n.name(), path.join("/")));
            let mut inner = path.to_vec();
            inner.push(n.name());
            match &n.kids {
                Some(kids) => walk(style, kids, &inner, out),
                None => {
                    // A top-level Java leaf is a class around a method.
                    if style.layout == Layout::Java && path.is_empty() {
                        inner.push(String::new());
                    }
                    out.push((format!("{}_{}", n.name(), n.ver), inner.join("/")));
                }
            }
        }
    }
    let mut records = Vec::new();
    walk(style, roots, &[], &mut records);
    records.sort();
    let text = style.render(roots);
    let count = |c| text.matches(c).count();
    (records, [count('}'), count(')')])
}

/// The three-way merge of the block tree, `None` where it must conflict.
/// Order is not modelled: two different additions may come out either way.
fn expected(base: &[Node], ours: &[Node], theirs: &[Node]) -> Option<Vec<Node>> {
    let find = |v: &[Node], id| v.iter().find(|n| n.id == id).cloned();
    let mut out = Vec::new();
    for b in base {
        match (find(ours, b.id), find(theirs, b.id)) {
            (None, None) => (),
            (Some(x), None) | (None, Some(x)) => {
                if x != *b {
                    return None;
                }
            }
            (Some(o), Some(t)) => out.push(match (&b.kids, o.kids, t.kids) {
                (Some(b_kids), Some(o_kids), Some(t_kids)) => Node {
                    kids: Some(expected(b_kids, &o_kids, &t_kids)?),
                    ..b.clone()
                },
                _ if o.ver == b.ver => leaf(b.id, t.ver),
                _ if t.ver == b.ver || t.ver == o.ver => leaf(b.id, o.ver),
                _ => return None,
            }),
        }
    }
    let new = |n: &&Node| base.iter().all(|b| b.id != n.id);
    for n in ours.iter().filter(new) {
        if find(theirs, n.id).is_some_and(|t| t != *n) {
            return None;
        }
        out.push(n.clone());
    }
    out.extend(
        theirs
            .iter()
            .filter(new)
            .filter(|n| find(ours, n.id).is_none())
            .cloned(),
    );
    Some(out)
}

/// Where an op applies: inside block `id`, or right after it.
fn apply(nodes: &mut Vec<Node>, id: usize, f: &mut dyn FnMut(&mut Vec<Node>, usize)) -> bool {
    for i in 0..nodes.len() {
        if nodes[i].id == id && nodes[i].kids.is_some() {
            f(nodes, i);
            return true;
        }
        if let Some(kids) = &mut nodes[i].kids {
            if apply(kids, id, f) {
                return true;
            }
        }
    }
    false
}

/// The blocks of `nodes`, with their depth.
fn blocks(nodes: &[Node], depth: usize, out: &mut Vec<(usize, usize)>) {
    for n in nodes {
        if let Some(kids) = &n.kids {
            out.push((n.id, depth));
            blocks(kids, depth + 1, out);
        }
    }
}

/// A block of the last root two times in three, else any block.
fn choose(base: &[Node], sel: usize) -> (usize, usize) {
    let mut all = Vec::new();
    blocks(base, 0, &mut all);
    let from = if sel % 3 > 0 {
        all.iter().rposition(|&(_, d)| d == 0).unwrap_or(0)
    } else {
        0
    };
    all[from + sel / 3 % (all.len() - from)]
}

/// A new leaf, or a block with one leaf, at the end of block `sel` or after it.
fn add(
    layout: Layout,
    base: &[Node],
    side: &mut Vec<Node>,
    (follow, block, sel): (bool, bool, usize),
    id: usize,
    ver: char,
) {
    let (target, depth) = choose(base, sel);
    let depth = depth + usize::from(!follow);
    let new = if block && depth < layout.depth() {
        Node {
            id,
            ver,
            kids: Some(vec![leaf(id + 1, ver)]),
        }
    } else {
        leaf(id, ver)
    };
    apply(side, target, &mut |nodes, i| {
        if follow {
            nodes.insert(i + 1, new.clone());
        } else if let Some(kids) = &mut nodes[i].kids {
            kids.push(new.clone());
        }
    });
}

/// Edit or delete the last leaf of block `sel`.
///
/// Known bug in `merge.rs`, so not generated: where the base's closers share
/// a line (`}}`) and a side empties the block, a definition the other side
/// adds after it lands inside it, in a clean result. In Rust, base
/// `mod K {\n  fn a() {\n  }}\n`, ours `mod K {\n}\n`, theirs the base plus
/// `fn b() {}`, gives `mod K {\nfn b() {}\n}\n`.
fn change(style: Style, base: &[Node], side: &mut Vec<Node>, delete: bool, sel: usize, ver: char) {
    let (target, _) = choose(base, sel);
    apply(side, target, &mut |nodes, i| {
        let Some(kids) = &mut nodes[i].kids else {
            return;
        };
        let Some(at) = kids.iter().rposition(|n| n.kids.is_none()) else {
            return;
        };
        // Deleting a suite's only child would change the suite's form.
        if !delete {
            kids[at].ver = ver;
        } else if !(style.layout.suite() || style.joined) || kids.len() > 1 {
            kids.remove(at);
        }
    });
}

#[derive(Clone, Copy, Debug)]
enum Both {
    Shared,
    Rival,
}

#[derive(Debug)]
struct Case {
    style: Style,
    versions: [Vec<Node>; 3],
}

impl Case {
    fn files(&self) -> [String; 3] {
        self.versions.each_ref().map(|v| self.style.render(v))
    }
}

fn styles() -> impl Strategy<Value = Style> {
    use Layout::*;
    (
        prop_oneof![
            Just(Ts),
            Just(Js),
            Just(Spec),
            Just(Js),
            Just(Java),
            Just(Rust)
        ],
        any::<[bool; 2]>(),
        prop::bool::weighted(0.25),
        prop::bool::weighted(0.15),
        prop::bool::weighted(0.15),
    )
        .prop_map(
            |(layout, [semi, blank], trailing, unterminated, joined)| Style {
                layout,
                semi,
                blank,
                trailing,
                unterminated,
                joined,
            },
        )
}

fn cases(both: Both) -> impl Strategy<Value = Case> {
    // Leaves of one block: its kind, then the change.
    let op = (0u8..6, any::<bool>(), any::<usize>());
    let ops = prop::collection::vec(op, 1..4);
    // One root: the leaves at each level, and a leaf after the root.
    let root = (
        prop::collection::vec(1usize..3, 1..4),
        prop::bool::weighted(0.4),
    );
    let extra = (any::<bool>(), any::<bool>(), any::<usize>());
    let with_extra = match both {
        Both::Shared => prop::option::weighted(0.25, extra).boxed(),
        Both::Rival => extra.prop_map(Some).boxed(),
    };
    (
        styles(),
        prop::collection::vec(root, 1..4),
        ops.clone(),
        ops,
        with_extra,
    )
        .prop_map(move |(style, shape, ours, theirs, extra)| {
            let layout = style.layout;
            let mut next = 0;
            let mut id = || {
                next += 1;
                next
            };
            let mut base = Vec::new();
            for (levels, follower) in shape {
                let mut block: Option<Node> = None;
                for &n in levels.iter().take(layout.depth()).rev() {
                    let container = id();
                    let mut kids: Vec<_> = (0..n).map(|_| leaf(id(), 'b')).collect();
                    kids.extend(block.take());
                    block = Some(Node {
                        id: container,
                        ver: 'b',
                        kids: Some(kids),
                    });
                }
                base.extend(block);
                if follower {
                    base.push(leaf(id(), 'b'));
                }
            }
            let [o, t] = [(ours, 100, 'o'), (theirs, 200, 't')].map(|(ops, first, ver)| {
                let mut side = base.clone();
                for (i, (kind, block, sel)) in ops.into_iter().enumerate() {
                    let id = first + 2 * i;
                    match kind {
                        0 | 1 => add(layout, &base, &mut side, (false, block, sel), id, ver),
                        2 | 3 => add(layout, &base, &mut side, (true, block, sel), id, ver),
                        kind => change(style, &base, &mut side, kind == 5, sel, ver),
                    }
                }
                side
            });
            let (mut o, mut t) = (o, t);
            // Known bug outside `split_end.rs`, so not generated: in a
            // nested Rust mod, a name both sides add can come out defined
            // twice in a clean result (`mod A { mod B { fn a() {} } }`, ours
            // edits `a` and adds `fn x() { one() }` to `B`, theirs adds
            // `fn x() { two() }` to `B` and `fn y() {}` after it).
            let extra = extra.filter(|&(follow, _, sel)| {
                let depth = choose(&base, sel).1 + usize::from(!follow);
                layout != Layout::Rust || depth < 2
            });
            if let Some(place) = extra {
                let (id, vers) = match both {
                    Both::Rival => (400, ['o', 't']),
                    _ => (300, ['s', 's']),
                };
                add(layout, &base, &mut o, place, id, vers[0]);
                add(layout, &base, &mut t, place, id, vers[1]);
            }
            Case {
                style,
                versions: [base, o, t],
            }
        })
}

fn merge(layout: Layout, b: &str, o: &str, t: &str) -> MergeReport {
    merge_files_report(layout.path(), b, o, t, &MergeOptions::default()).unwrap()
}

/// Known bug in `merge.rs`, outside the module under test: a line fallback
/// returns git's own clean merge even where it moves a member into another
/// block, or keeps two rival ones. Ours appends `b` to `class A` and adds
/// `class C` after it; theirs appends `d` and `b` to `A`; with another `b`
/// body on each side, theirs' `d` and `b` end up in `C`. Only such a result
/// is excused; every entity merge is held to the model.
fn gits_fallback(r: &MergeReport, b: &str, o: &str, t: &str) -> bool {
    matches!(r.strategy, MergeStrategy::Line(_))
        && [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram]
            .into_iter()
            .any(|diff_algorithm| {
                let opts = line::MergeOptions {
                    diff_algorithm,
                    ..line::MergeOptions::default()
                };
                let git = line::merge_lines_with_options(b, o, t, &line::Labels::default(), &opts);
                git.is_clean() && git.text == r.outcome.text()
            })
}

proptest! {
    #![proptest_config(config())]
    #[test]
    fn generated_files_parse(c in cases(Both::Shared)) {
        check_generated_files_parse(c)?;
    }

    #[test]
    fn one_sided_and_identical(c in cases(Both::Shared)) {
        check_one_sided(c)?;
    }

    #[test]
    fn members_stay_in_their_block(c in cases(Both::Shared)) {
        check_members(c)?;
    }

    #[test]
    fn rival_additions_conflict(c in cases(Both::Rival)) {
        check_rivals(c)?;
    }

    #[test]
    fn damaged_inputs(c in cases(Both::Shared), pos in any::<usize>(), junk in "[(){}\"'\x60:;é✓\\t\\n ]{1,40}") {
        check_damaged_inputs(c, pos, junk)?;
    }
}

fn check_generated_files_parse(c: Case) -> Result<(), TestCaseError> {
    for v in &c.versions {
        let src = c.style.render(v);
        prop_assert!(parse_entities(c.style.layout.lang(), &src).is_ok(), "{src}");
        prop_assert_eq!(facts(&src), Some(model_facts(c.style, v)), "{}", src);
    }
    Ok(())
}

fn check_one_sided(c: Case) -> Result<(), TestCaseError> {
    let [b, o, t] = c.files();
    for x in [&o, &t] {
        for r in [
            merge(c.style.layout, &b, x, &b),
            merge(c.style.layout, &b, &b, x),
            merge(c.style.layout, &b, x, x),
        ] {
            prop_assert!(
                r.outcome.conflicts() == 0 && r.outcome.text() == x,
                "{b}\n{x}\n{r:?}"
            );
        }
    }
    Ok(())
}

fn check_members(c: Case) -> Result<(), TestCaseError> {
    let [b, o, t] = c.files();
    let [vb, vo, vt] = &c.versions;
    let want = expected(vb, vo, vt).map(|v| model_facts(c.style, &v).0);
    let closers = expected(vb, vo, vt).map(|v| model_facts(c.style, &v).1);
    let runs = [(&o, &t), (&t, &o)].map(|(o, t)| {
        let r = merge(c.style.layout, &b, o, t);
        let excused = gits_fallback(&r, &b, o, t);
        (r, excused)
    });
    let ctx = format!(
        "{:?}\nbase\n{b}\nours\n{o}\ntheirs\n{t}\nmerged {:?}\n{}\nswapped {:?}\n{}",
        c.style,
        runs[0].0.strategy,
        runs[0].0.outcome.text(),
        runs[1].0.strategy,
        runs[1].0.outcome.text()
    );
    // git itself is not symmetric, so neither is a result excused above. Nor
    // is a fallback's conflict: known, outside `split_end.rs`, one order can
    // fall back and conflict while the other merges entity by entity (both
    // append to one suite, one of them a nested suite too). The clean one is
    // still held to the model below.
    let ordered = |(r, excused): &(MergeReport, bool)| {
        *excused || matches!(r.strategy, MergeStrategy::Line(_)) && r.outcome.conflicts() > 0
    };
    if !runs.iter().any(ordered) {
        prop_assert_eq!(
            runs[0].0.outcome.conflicts() == 0,
            runs[1].0.outcome.conflicts() == 0,
            "{}",
            ctx
        );
    }
    for (r, excused) in &runs {
        if *excused || r.outcome.conflicts() > 0 {
            continue;
        }
        let text = r.outcome.text();
        let got = facts(text);
        prop_assert!(want.is_some(), "must conflict\n{}", ctx);
        prop_assert_eq!(got.as_ref().map(|g| &g.0), want.as_ref(), "{}", ctx);
        // Closers may share a line in one version only, never change count.
        prop_assert_eq!(got.map(|g| g.1), closers, "{}", ctx);
        prop_assert!(
            parse_entities(c.style.layout.lang(), text).is_ok(),
            "{}",
            ctx
        );
    }
    Ok(())
}

fn check_rivals(c: Case) -> Result<(), TestCaseError> {
    let [vb, vo, vt] = &c.versions;
    if expected(vb, vo, vt).is_some() {
        return Ok(()); // Restricted away: see `cases`.
    }
    let [b, o, t] = c.files();
    for (o, t) in [(&o, &t), (&t, &o)] {
        let r = merge(c.style.layout, &b, o, t);
        prop_assert!(
            r.outcome.conflicts() > 0 || gits_fallback(&r, &b, o, t),
            "base\n{b}\nours\n{o}\ntheirs\n{t}\n{r:?}"
        );
    }
    Ok(())
}

fn check_damaged_inputs(c: Case, pos: usize, junk: String) -> Result<(), TestCaseError> {
    let files = c.files();
    for i in 0..3 {
        let src = &files[i];
        let p = pos % (src.len() + 1);
        let mut inserted = src.clone();
        inserted.insert_str(p, &junk);
        let mut duplicate = src.clone();
        let start = src[..p].rfind('\n').map_or(0, |n| n + 1);
        duplicate.insert_str(
            start,
            src[start..]
                .split_inclusive('\n')
                .next()
                .unwrap_or_default(),
        );
        for bad in [&src[..p], &inserted, &duplicate, &junk] {
            let mut args = files.each_ref().map(String::as_str);
            args[i] = bad;
            let [b, o, t] = args;
            prop_assert!(
                merge_files_report(c.style.layout.path(), b, o, t, &MergeOptions::default())
                    .is_ok(),
                "{args:?}"
            );
        }
    }
    Ok(())
}

/// The shapes `split_end.rs` handles, read off the model: (A) both sides give
/// a base block a new next definition, (B) a side adds a top-level block,
/// (C) such a block is a suite ending in a nested suite, with code after it.
fn shapes(c: &Case) -> [bool; 3] {
    let [b, o, t] = &c.versions;
    let next = |v: &[Node], id| {
        let at = v.iter().position(|n| n.id == id)?;
        v.get(at + 1).map(|n| n.id)
    };
    let roots = || b.iter().filter(|n| n.kids.is_some());
    let both = roots().filter(|r| {
        [o, t]
            .iter()
            .all(|v| next(v, r.id).is_some_and(|n| next(b, r.id) != Some(n)))
    });
    let added: Vec<_> = o
        .iter()
        .chain(t)
        .filter(|n| n.kids.is_some() && b.iter().all(|b| b.id != n.id))
        .collect();
    let both: Vec<_> = both.collect();
    let nested = c.style.layout.suite()
        && !c.style.joined
        && both.iter().chain(&added).any(|r| {
            [o, t].iter().any(|v| {
                v.iter().position(|n| n.id == r.id).is_some_and(|at| {
                    at + 1 < v.len()
                        && v[at]
                            .kids
                            .as_ref()
                            .and_then(|k| k.last())
                            .is_some_and(|k| k.kids.is_some())
                })
            })
        });
    [!both.is_empty(), !added.is_empty(), nested]
}

#[test]
fn generator_reaches_split_end() {
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases(Both::Shared);
    let mut rescued = [0; 3];
    let mut layouts = [0; 5];
    for _ in 0..256 {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let [b, o, t] = c.files();
        let git = line::merge_lines(&b, &o, &t, &line::Labels::default());
        let r = merge(c.style.layout, &b, &o, &t);
        if r.strategy == MergeStrategy::Entity && r.outcome.conflicts() == 0 && !git.is_clean() {
            layouts[c.style.layout as usize] += 1;
            for (n, reached) in rescued.iter_mut().zip(shapes(&c)) {
                *n += usize::from(reached);
            }
        }
    }
    eprintln!("rescued by shape {rescued:?}, by layout {layouts:?}");
    // About half of what the sample gives.
    let at_least = |got: &[usize], min: &[usize]| got.iter().zip(min).all(|(g, m)| g >= m);
    assert!(at_least(&layouts, &[5, 5, 3, 2, 5]), "{layouts:?}");
    assert!(at_least(&rescued, &[6, 6, 2]), "{rescued:?}");
}
