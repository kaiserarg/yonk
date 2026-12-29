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
        } else if !style.layout.suite() || kids.len() > 1 {
            kids.remove(at);
        }
    });
}

#[derive(Clone, Copy, Debug)]
enum Both {
    /// One operation per side, or the same insertion on both.
    Shared,
    /// Two different definitions of one name at one place.
    Rival,
    /// One to three operations per side, and maybe a shared insertion.
    Many,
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
    let op = (0u8..6, any::<bool>(), any::<usize>());
    let most = if matches!(both, Both::Many) { 3 } else { 1 };
    let ops = prop::collection::vec(op, 1..=most);

    // One root: the leaves at each level, and a leaf after the root.
    let root = (
        prop::collection::vec(1usize..3, 1..4),
        prop::bool::weighted(0.4),
    );
    let extra = (any::<bool>(), any::<bool>(), any::<usize>());
    let with_extra = match both {
        Both::Shared | Both::Many => prop::option::weighted(0.25, extra).boxed(),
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
            let [mut o, mut t] = [(ours, 100, 'o'), (theirs, 200, 't')].map(|(ops, id, ver)| {
                let mut side = base.clone();
                if extra.is_some() && !matches!(both, Both::Many) {
                    return side;
                }
                for (n, (kind, block, sel)) in ops.into_iter().enumerate() {
                    let id = id + 10 * n;
                    match kind {
                        0 | 1 => add(layout, &base, &mut side, (false, block, sel), id, ver),
                        2 | 3 => add(layout, &base, &mut side, (true, block, sel), id, ver),
                        kind => change(style, &base, &mut side, kind == 5, sel, ver),
                    }
                }
                side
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
    fn many_edits_stay_in_their_block(c in cases(Both::Many)) {
        check_many(c)?;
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
        for (ours, theirs) in [(x, &b), (&b, x), (x, x)] {
            let r = yonk_core::merge_files(
                c.style.layout.path(),
                &b,
                ours,
                theirs,
                &MergeOptions::default(),
            )
            .unwrap();
            prop_assert!(r.conflicts() == 0 && r.text() == x, "{b}\n{x}\n{r:?}");
        }
    }
    Ok(())
}

fn check_members(c: Case) -> Result<(), TestCaseError> {
    let [b, o, t] = c.files();
    let [vb, vo, vt] = &c.versions;
    let want = expected(vb, vo, vt).map(|v| model_facts(c.style, &v).0);
    let closers = expected(vb, vo, vt).map(|v| model_facts(c.style, &v).1);
    let runs = [(&o, &t), (&t, &o)].map(|(o, t)| merge(c.style.layout, &b, o, t));
    let ctx = format!(
        "{:?}\nbase\n{b}\nours\n{o}\ntheirs\n{t}\nmerged {:?}\n{}\nswapped {:?}\n{}",
        c.style,
        runs[0].strategy,
        runs[0].outcome.text(),
        runs[1].strategy,
        runs[1].outcome.text()
    );
    prop_assert_eq!(
        runs[0].outcome.conflicts() == 0,
        runs[1].outcome.conflicts() == 0,
        "{}",
        ctx
    );
    for r in &runs {
        if r.outcome.conflicts() > 0 {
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

/// Whether `text` is git's own clean line merge, by either of its diffs.
fn is_git_text([b, o, t]: [&str; 3], text: &str) -> bool {
    [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram]
        .into_iter()
        .any(|diff_algorithm| {
            let opts = line::MergeOptions {
                diff_algorithm,
                ..Default::default()
            };
            let git = line::merge_lines_with_options(b, o, t, &line::Labels::default(), &opts);
            git.is_clean() && git.text == text
        })
}

/// What [`check_many`] found in one side order.
#[derive(Debug, PartialEq)]
enum Found {
    Conflict,
    Right,
    /// The one exclusion left: git's line merge itself is clean and wrong
    /// here. With several edits per side it can line up unrelated closers and
    /// insert twice what both sides added. A line fallback returns git's text
    /// byte for byte; the entity merge must never make this mistake.
    WrongInGitToo,
    Wrong,
}

fn many(c: &Case) -> [(Found, String); 2] {
    let [b, o, t] = c.files();
    let [vb, vo, vt] = &c.versions;
    let want = expected(vb, vo, vt).map(|v| model_facts(c.style, &v));
    [(&o, &t), (&t, &o)].map(|(o, t)| {
        let r = merge(c.style.layout, &b, o, t);
        let text = r.outcome.text();
        let found = if r.outcome.conflicts() > 0 {
            Found::Conflict
        } else if want.is_some() && facts(text) == want {
            Found::Right
        } else if r.strategy != MergeStrategy::Entity && is_git_text([&b, o, t], text) {
            Found::WrongInGitToo
        } else {
            Found::Wrong
        };
        let ctx = format!(
            "{:?}\nbase\n{b}\nours\n{o}\ntheirs\n{t}\nmerged {:?}\n{text}\nwant {want:?}",
            c.style, r.strategy
        );
        (found, ctx)
    })
}

fn check_many(c: Case) -> Result<(), TestCaseError> {
    for (found, ctx) in many(&c) {
        prop_assert!(found != Found::Wrong, "{}", ctx);
    }
    Ok(())
}

fn check_rivals(c: Case) -> Result<(), TestCaseError> {
    let [b, o, t] = c.files();
    for (o, t) in [(&o, &t), (&t, &o)] {
        let r = merge(c.style.layout, &b, o, t);
        prop_assert!(
            r.outcome.conflicts() > 0,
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
    for _ in 0..1024 {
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
    // Fixed sample gives [41, 32, 3] and [31, 32, 8, 23, 24].
    let at_least = |got: &[usize], min: &[usize]| got.iter().zip(min).all(|(g, m)| g >= m);
    assert!(at_least(&layouts, &[16, 12, 5, 4, 11]), "{layouts:?}");
    assert!(at_least(&rescued, &[13, 12, 2]), "{rescued:?}");
}

/// Merge in both side orders. Neither may be clean with `m200` in a block.
/// Returns whether each came out clean.
fn follower_stays_out(layout: Layout, what: &str, [base, ours, theirs]: [&str; 3]) -> [bool; 2] {
    [(ours, theirs), (theirs, ours)].map(|(o, t)| {
        let r =
            yonk_core::merge_files(layout.path(), base, o, t, &MergeOptions::default()).unwrap();
        let clean = r.conflicts() == 0;
        if clean {
            let text = r.text();
            let (records, _) = facts(text).unwrap_or_else(|| panic!("{what}: unbalanced\n{text}"));
            let at: Vec<_> = records.iter().filter(|(n, _)| n == "m200").collect();
            assert!(
                at.len() == 1 && at[0].1.is_empty(),
                "{what}: {at:?}\n{text}"
            );
        }
        clean
    })
}

const RUST_BASE: &str = "mod K1 {\n  fn m2() {\n    run(m2_b);\n  }}\n";
const RUST_NEW: &str = "fn m200() {\n  run(m200_t);\n}\n";

#[test]
fn emptied_block_on_a_shared_closer_line() {
    let java = "class K1 {\n  static class K2 {\n    void m3() {\n      run(m3_b);\n    }}}\n";
    let java_new = "class m200 {\n  void f() {\n    run(m200_t);\n  }\n}\n";
    let cases = [
        ("rust", Layout::Rust, RUST_BASE, "mod K1 {\n}\n", RUST_NEW),
        (
            "java, nested",
            Layout::Java,
            java,
            "class K1 {\n  static class K2 {\n  }}\n",
            java_new,
        ),
        (
            "closer moved to its own line",
            Layout::Rust,
            RUST_BASE,
            "mod K1 {\n  fn m2() {\n    run(m2_b);\n  }\n}\n",
            RUST_NEW,
        ),
        (
            "renamed and emptied",
            Layout::Rust,
            RUST_BASE,
            "mod K9 {\n}\n",
            RUST_NEW,
        ),
    ];
    for (what, layout, base, ours, new) in cases {
        follower_stays_out(layout, what, [base, ours, &format!("{base}{new}")]);
    }
}

#[test]
fn emptied_block_on_a_shared_closer_line_same_status_in_ts() {
    let base = "class K1 {\n  m2() {\n    run(m2_b);\n  }}\n";
    let theirs = format!("{base}function m200() {{\n  run(m200_t);\n}}\n");
    let [a, b] = follower_stays_out(Layout::Ts, "ts", [base, "class K1 {\n}\n", &theirs]);
    assert_eq!(a, b);
}

/// Every version has the shared closer line, so the entity merge still works.
#[test]
fn emptied_block_on_a_shared_closer_line_kept_member() {
    let base = "mod K1 {\n  fn m1() {\n    run(m1_b);\n  }\n  fn m2() {\n    run(m2_b);\n  }}\n";
    let ours = "mod K1 {\n  fn m1() {\n    run(m1_b);\n  }}\n";
    let theirs = format!("{base}{RUST_NEW}");
    let clean = follower_stays_out(Layout::Rust, "kept member", [base, ours, &theirs]);
    assert_eq!(clean, [true; 2]);
}

/// A type with two `impl` blocks: every closer layout, edit and place for the
/// new function. The blocks share a name, so one's `}}` must not hide that the
/// other's closer moved.
#[test]
fn emptied_block_on_a_shared_closer_line_repeated_blocks() {
    let blocks = |ids: [usize; 2]| {
        let [own, joined] = ["\n", ""].map(|sep| {
            ids.map(|i| {
                let gap = if sep.is_empty() { "  }}\n" } else { "  }\n}\n" };
                format!("impl K1 {{\n  fn m{i}() {{\n    run(m{i}_b);\n{gap}")
            })
        });
        [joined, own]
    };
    let layouts = blocks([10, 20]);
    let file = |parts: &[&str]| format!("struct K1;\n{}", parts.concat());
    let mut wrong = Vec::new();
    for bits in 0..4 {
        let layout = [bits & 1, bits >> 1];
        let [first, second] = [0, 1].map(|i| layouts[layout[i]][i].as_str());
        let base = file(&[first, second]);
        for edited in 0..2 {
            let moved = layouts[1 - layout[edited]][edited].as_str();
            for (edit, block) in [
                ("empty", "impl K1 {\n}\n"),
                ("move closer", moved),
                ("delete", ""),
                ("rename and empty", "impl K9 {\n}\n"),
            ] {
                let mut parts = [first, second];
                parts[edited] = block;
                let ours = file(&parts);
                for at in 0..3 {
                    let mut parts = vec![first, second];
                    parts.insert(at, RUST_NEW);
                    let theirs = file(&parts);
                    let what = format!("{edit} {edited}, layout {layout:?}, m200 at {at}");
                    let run = || follower_stays_out(Layout::Rust, &what, [&base, &ours, &theirs]);
                    if std::panic::catch_unwind(run).is_err() {
                        wrong.push(what);
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Deleting a whole block that ends in `}}` moves the closer of the block
/// before it to another unit: the new function must not land in that one.
#[test]
fn deleted_block_on_a_shared_closer_line() {
    let first = "impl K1 {\n  fn m10() {\n    run(m10_b);\n  }\n}\n";
    let second = "impl K2 {\n  fn m20() {\n    run(m20_b);\n  }}\n";
    for types in ["", "struct K1;\nstruct K2;\n"] {
        let ours = format!("{types}{first}");
        let base = format!("{ours}{second}");
        let theirs = format!("{base}{RUST_NEW}");
        follower_stays_out(Layout::Rust, "deleted block", [&base, &ours, &theirs]);
    }
}

/// A nested class ending in `}}` between siblings is one member, but only its
/// header is once a side empties it.
#[test]
fn emptied_nested_class_with_a_sibling_after_it() {
    let head = "class K1 {\n  void m1() {\n    run(m1_b);\n  }\n";
    let base =
        format!("{head}  static class K2 {{\n    void m3() {{\n      run(m3_b);\n    }}}}\n}}\n");
    let ours = format!("{head}  static class K2 {{\n  }}\n}}\n");
    let new = "  void m200() {\n    run(m200_t);\n  }\n}\n";
    let theirs = format!("{}{new}", base.strip_suffix("}\n").unwrap());
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let path = Layout::Java.path();
        let r = yonk_core::merge_files(path, &base, o, t, &MergeOptions::default()).unwrap();
        if r.conflicts() == 0 {
            let (records, _) = facts(r.text()).unwrap();
            let at = records.iter().find(|(n, _)| n == "m200").unwrap();
            assert_eq!(at.1, "K1", "{}", r.text());
        }
    }
}

/// The exclusion in [`many`] stays rare, so `many_edits_stay_in_their_block`
/// can't pass by skipping.
#[test]
fn many_edits_rarely_excluded() {
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases(Both::Many);
    let (mut right, mut excluded) = (0, 0);
    for _ in 0..512 {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        for (found, ctx) in many(&c) {
            assert_ne!(found, Found::Wrong, "{ctx}");
            right += usize::from(found == Found::Right);
            excluded += usize::from(found == Found::WrongInGitToo);
        }
    }
    eprintln!("right {right}, excluded {excluded} of 1024");
    assert!(right >= 300 && excluded <= 100, "{right} {excluded}");
}

fn block(id: usize, ver: char, kids: Vec<Node>) -> Node {
    Node {
        id,
        ver,
        kids: Some(kids),
    }
}

/// A new leaf, or a new block with one leaf.
fn new_node(id: usize, ver: char, nested: bool) -> Node {
    if nested {
        block(id, ver, vec![leaf(id + 1, ver)])
    } else {
        leaf(id, ver)
    }
}

/// Both side orders, checked against the model.
fn both_orders(c: Case) -> [bool; 2] {
    let [b, o, t] = c.files();
    let path = c.style.layout.path();
    let clean = [(&o, &t), (&t, &o)].map(|(o, t)| {
        let opts = MergeOptions::default();
        let r = yonk_core::merge_files(path, &b, o, t, &opts).unwrap();
        r.conflicts() == 0
    });
    check_members(c).unwrap_or_else(|e| panic!("{e}"));
    clean
}

const PLAIN: Style = Style {
    layout: Layout::Java,
    semi: false,
    blank: false,
    trailing: false,
    unterminated: false,
    joined: false,
};

/// One side appends a nested block and the other a leaf at the end of the
/// same block: once a conflict in one side order only (bead yonk-jjwp).
#[test]
fn nested_block_and_leaf_at_one_block_end() {
    for layout in [Layout::Java, Layout::Js, Layout::Spec] {
        for bits in 0..16 {
            let on = |bit: usize| bits >> bit & 1 == 1;
            let style = Style {
                layout,
                semi: on(0),
                blank: on(1),
                unterminated: on(2),
                ..PLAIN
            };
            let file = |new: Option<Node>| {
                let mut kids = vec![leaf(2, 'b')];
                kids.extend(new);
                let mut roots = vec![block(1, 'b', kids)];
                roots.extend(on(3).then(|| leaf(3, 'b')));
                roots
            };
            let ours = file(Some(new_node(100, 'o', false)));
            let theirs = file(Some(new_node(200, 't', true)));
            let versions = [file(None), ours, theirs];
            assert_eq!(both_orders(Case { style, versions }), [true; 2], "{style:?}");
        }
    }
}

/// A side adds a definition after the last block of a file without a final
/// newline, and the other extends that block: the same status in both orders.
#[test]
fn definition_after_an_unterminated_block() {
    for layout in [Layout::Java, Layout::Js, Layout::Spec, Layout::Rust] {
        for bits in 0..16 {
            let on = |bit: usize| bits >> bit & 1 == 1;
            let style = Style {
                layout,
                semi: on(0),
                blank: on(1),
                unterminated: true,
                ..PLAIN
            };
            let (nested_member, nested_follower) = (on(2), on(3));
            let base = vec![block(1, 'b', vec![leaf(2, 'b')])];
            let member = new_node(100, 'o', nested_member);
            let ours = vec![block(1, 'b', vec![leaf(2, 'b'), member])];
            let mut theirs = base.clone();
            theirs.push(new_node(200, 't', nested_follower));
            let versions = [base, ours, theirs];
            // A nested block's closers look like the file's last ones: git
            // conflicts there, and so does Yonk, whichever side is ours.
            let want = !nested_member || layout == Layout::Rust;
            assert_eq!(both_orders(Case { style, versions }), [want; 2], "{style:?}");
        }
    }
}

/// Both sides add one function to a nested Rust `mod`, one also edits the
/// function before it, and the other adds one after the `mod`: the entity
/// merge held the shared function twice (bead yonk-jjwp).
#[test]
fn shared_function_in_a_nested_mod_is_not_doubled() {
    let file = |ver, shared: bool, after: bool| {
        let mut inner = vec![leaf(2, ver)];
        inner.extend(shared.then(|| leaf(300, 's')));
        let mut outer = vec![leaf(4, 'b'), block(1, 'b', inner)];
        outer.extend(after.then(|| leaf(100, 'o')));
        vec![block(3, 'b', outer)]
    };
    let style = Style {
        layout: Layout::Rust,
        ..PLAIN
    };
    let versions = [
        file('b', false, false),
        file('b', true, true),
        file('t', true, false),
    ];
    for (found, ctx) in many(&Case { style, versions }) {
        assert!(matches!(found, Found::Conflict | Found::Right), "{ctx}");
    }
}
