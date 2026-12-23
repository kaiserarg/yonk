//! An edit that `merge/moved.rs` lets git carry along with moved code lands
//! in that code, and nowhere else.
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::path::Path;
use yonk_core::{
    merge::{merge_files_report, FallbackReason, MergeOptions, MergeStrategy},
    merge_files,
    parse::parse_entities,
    Language, MergeOutcome,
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
enum Lang {
    Ts,
    Py,
    Go,
}

impl Lang {
    fn path(self) -> &'static Path {
        Path::new(match self {
            Lang::Ts => "m.ts",
            Lang::Py => "m.py",
            Lang::Go => "m.go",
        })
    }

    fn language(self) -> Language {
        match self {
            Lang::Ts => Language::TypeScript,
            Lang::Py => Language::Python,
            Lang::Go => Language::Go,
        }
    }
}

#[derive(Clone, Debug)]
struct Def {
    name: String,
    body: Vec<String>,
    method: bool,
}

fn def(name: &str, ids: impl IntoIterator<Item = String>) -> Def {
    Def {
        name: name.into(),
        body: ids.into_iter().collect(),
        method: false,
    }
}

fn render(lang: Lang, defs: &[Def]) -> String {
    let mut s = String::new();
    if lang == Lang::Go {
        s.push_str("package p\n\ntype S struct{}\n\n");
    }
    for d in defs {
        let name = &d.name;
        let (head, indent, end, semi) = match lang {
            Lang::Ts => (format!("function {name}() {{"), "  ", "}\n", ";"),
            Lang::Py => (format!("def {name}():"), "    ", "", ""),
            Lang::Go if d.method => (format!("func (s *S) {name}() {{"), "\t", "}\n", ""),
            Lang::Go => (format!("func {name}() {{"), "\t", "}\n", ""),
        };
        s.push_str(&head);
        s.push('\n');
        for l in &d.body {
            s.push_str(&format!("{indent}step(\"{l}\"){semi}\n"));
        }
        s.push_str(end);
        s.push('\n');
    }
    s
}

/// What the moving side does with `f`'s body.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Move {
    /// Into `d0`; `f` is gone.
    Into,
    /// Into a new top-level `p`; `f` is gone, or calls `p`.
    Hoist { stub: bool },
    /// Into `d0`; `f` stays as a stub.
    IntoStub,
    /// Nowhere: `f` is deleted.
    Delete,
}

#[derive(Clone, Debug)]
struct Case {
    lang: Lang,
    mover: Move,
    near: bool,
    base: Vec<Def>,
    moved: Vec<Def>,
    edited: Vec<Def>,
    /// The move and the edit, both applied.
    want: Vec<Def>,
}

impl Case {
    /// Base, the mover's version, the editor's version.
    fn files(&self) -> [String; 3] {
        [&self.base, &self.moved, &self.edited].map(|v| render(self.lang, v))
    }
}

#[derive(Clone, Debug)]
struct Shape {
    lang: Lang,
    len: usize,
    near: Option<Vec<usize>>,
    fillers: usize,
    /// `d0, g, f` in this order, or shuffled by these keys.
    order: Option<Vec<u8>>,
    mover: Move,
    at: usize,
    method: bool,
    /// (replace, insert or delete; line)
    edits: Vec<(u8, usize)>,
}

fn build(mut s: Shape) -> Case {
    // Known false clean merge outside `moved.rs`: a move into a stub adds,
    // deletes and renames nothing, so `merge.rs` returns git's line merge as
    // `GitIdentical`, and git may put the edit in the near-copy.
    if s.mover == Move::IntoStub {
        s.near = None;
    }
    let f = def("f", (0..s.len).map(|i| format!("f{i}")));
    let mut body = f.body.clone();
    for (n, &(op, i)) in s.edits.iter().enumerate() {
        let new = format!("e{n}");
        let j = i % body.len();
        match op {
            0 => body[j] = new,
            1 => body.insert(i % (body.len() + 1), new),
            // Only delete base lines, so two edits never cancel out.
            _ if body.len() > 2 && body[j].starts_with('f') => {
                body.remove(j);
            }
            _ => body[j] = new,
        }
    }

    // Known false clean merge outside `moved.rs`: a Python body has no
    // closer, so after appending to `f` its new text still contains base's,
    // `entity_caught` in `merge.rs` takes it for unchanged, and git may put
    // the line in the near-copy.
    if s.lang == Lang::Py && body.starts_with(&f.body) {
        s.near = None;
    }

    let mut base = vec![def("d0", ["a0".into(), "a1".into()])];
    if let Some(changed) = &s.near {
        let mut g = def("g", f.body.clone());
        for (n, i) in changed.iter().enumerate() {
            g.body[i % s.len] = format!("g{n}");
        }
        base.push(g);
    }
    base.push(f.clone());
    for n in 0..s.fillers {
        let name = format!("d{}", n + 1);
        let filler = def(&name, [format!("{name}a"), format!("{name}b")]);
        let at = if n == 0 { base.len() } else { 0 };
        base.insert(at, filler);
    }
    if let Some(keys) = &s.order {
        let mut keyed: Vec<_> = keys.iter().copied().zip(base).collect();
        keyed.sort_by_key(|k| k.0);
        base = keyed.into_iter().map(|k| k.1).collect();
    }

    let apply = |body: &[String]| {
        let mut v = base.clone();
        let at_f = v.iter().position(|d| d.name == "f").unwrap_or(0);
        let stub = def("f", ["stub".into()]);
        match s.mover {
            Move::Into | Move::IntoStub => {
                if s.mover == Move::Into {
                    v.remove(at_f);
                } else {
                    v[at_f] = stub;
                }
                if let Some(d) = v.iter_mut().find(|d| d.name == "d0") {
                    let at = s.at % (d.body.len() + 1);
                    d.body.splice(at..at, body.iter().cloned());
                }
            }
            Move::Hoist { stub: keep } => {
                if keep {
                    v[at_f] = stub;
                } else {
                    v.remove(at_f);
                }
                let mut p = def("p", body.iter().cloned());
                p.method = s.method;
                v.insert(s.at % (v.len() + 1), p);
            }
            Move::Delete => {
                v.remove(at_f);
            }
        }
        v
    };
    let mut edited = base.clone();
    if let Some(d) = edited.iter_mut().find(|d| d.name == "f") {
        d.body.clone_from(&body);
    }
    Case {
        lang: s.lang,
        mover: s.mover,
        near: s.near.is_some(),
        moved: apply(&f.body),
        want: apply(&body),
        base,
        edited,
    }
}

fn cases() -> impl Strategy<Value = Case> {
    let lang = prop_oneof![Just(Lang::Ts), Just(Lang::Py), Just(Lang::Go)];
    let mover = prop_oneof![
        3 => Just(Move::Into),
        1 => Just(Move::Hoist { stub: false }),
        2 => Just(Move::Hoist { stub: true }),
        2 => Just(Move::IntoStub),
        1 => Just(Move::Delete),
    ];
    (
        lang,
        3usize..=6,
        prop::option::of(prop::collection::vec(0usize..6, 1..=2)),
        0usize..=2,
        prop::option::of(prop::collection::vec(any::<u8>(), 5)),
        mover,
        0usize..6,
        any::<bool>(),
        prop::collection::vec((0u8..3, 0usize..7), 1..=2),
    )
        .prop_map(
            |(lang, len, near, fillers, order, mover, at, method, edits)| {
                build(Shape {
                    lang,
                    len,
                    near,
                    fillers,
                    order,
                    mover,
                    at,
                    method,
                    edits,
                })
            },
        )
}

fn run(lang: Lang, b: &str, o: &str, t: &str) -> Result<MergeOutcome, TestCaseError> {
    merge_files(lang.path(), b, o, t, &MergeOptions::default())
        .map_err(|e| TestCaseError::fail(format!("{e}\nbase\n{b}ours\n{o}theirs\n{t}")))
}

/// The non-blank lines of `text`, trimmed.
fn lines(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect()
}

fn check(c: &Case) -> Result<(), TestCaseError> {
    let [b, m, e] = c.files();
    let want = render(c.lang, &c.want);
    let mut clean = [false; 2];
    for (i, (o, t)) in [(&m, &e), (&e, &m)].into_iter().enumerate() {
        let MergeOutcome::Clean(got) = run(c.lang, &b, o, t)? else {
            continue;
        };
        clean[i] = true;
        let shown = format!("{:?}\nbase\n{b}ours\n{o}theirs\n{t}merged\n{got}", c.mover);
        prop_assert!(c.mover != Move::Delete, "clean delete/edit: {shown}");
        prop_assert!(
            parse_entities(c.lang.language(), &got).is_ok(),
            "does not parse: {shown}"
        );
        // The whole file: the edit is in the moved code and nowhere else.
        prop_assert_eq!(lines(&got), lines(&want), "misplaced edit: {}", &shown);
        for added in lines(&e) {
            if !lines(&b).contains(&added) {
                let n = lines(&got).iter().filter(|l| **l == added).count();
                prop_assert_eq!(n, 1, "{} occurs {} times: {}", added, n, &shown);
            }
        }
    }
    prop_assert_eq!(clean[0], clean[1], "swapping sides: base\n{}{}{}", b, m, e);
    for x in [&m, &e] {
        for (o, t) in [(x, &b), (&b, x), (x, x)] {
            prop_assert_eq!(run(c.lang, &b, o, t)?, MergeOutcome::Clean(x.clone()));
        }
    }
    Ok(())
}

/// `text` cut short, with garbage inserted, or with a line doubled.
fn damage(text: &str, kind: u8, at: usize, junk: &str) -> String {
    let mut i = at % (text.len() + 1);
    while !text.is_char_boundary(i) {
        i -= 1;
    }
    match kind {
        0 => text[..i].to_owned(),
        1 => format!("{}{junk}{}", &text[..i], &text[i..]),
        _ => {
            let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
            if !lines.is_empty() {
                let n = at % lines.len();
                lines.insert(n, lines[n]);
            }
            lines.concat()
        }
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn moved_code_takes_the_edit(c in cases()) {
        check(&c)?;
    }

    #[test]
    fn damaged_input_never_errors(
        c in cases(),
        kind in 0u8..3,
        at in any::<usize>(),
        junk in prop_oneof!["[{}()\\[\\]\"'`/*#:\n\t é]{1,12}", "\\PC{0,12}"],
    ) {
        let files = c.files();
        for i in 0..3 {
            let mut v = files.clone();
            v[i] = damage(&v[i], kind, at, &junk);
            let [b, m, e] = v;
            run(c.lang, &b, &m, &e)?;
            run(c.lang, &b, &e, &m)?;
        }
    }
}

#[test]
fn generator_reaches_moved_edit() {
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    let mut taken = [0; 3];
    let mut near = 0;
    for _ in 0..512 {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let [b, m, e] = c.files();
        let r = merge_files_report(c.lang.path(), &b, &m, &e, &MergeOptions::default()).unwrap();
        // Git's clean result, accepted after the entity merge conflicted.
        if r.outcome.conflicts() == 0
            && r.strategy == MergeStrategy::Line(FallbackReason::EntityConflict)
        {
            taken[c.lang as usize] += 1;
            near += usize::from(c.near);
        }
    }
    eprintln!("taken {taken:?}, with a near-copy {near}");
    assert!(taken.into_iter().all(|n| n >= 10) && near >= 8);
}
