//! Every entity merge starts from `match_entities`: check its pairs on
//! generated TypeScript, Python and Go files. A definition paired twice, or
//! an edited one called unchanged, would make the merge drop code silently.
//!
//! Names and bodies come from small pools, so overloads (`f0`, `f0#2`),
//! same-named methods of two classes, look-alikes and reused names are common.
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::matching::{
    match_entities, match_entities_with, Change, EntityChange, MatchOptions, Side, Sources,
};
use yonk_core::parse::parse_entities;
use yonk_core::{Entity, EntityKind, Language};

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
const NAMES: u8 = 6;
const VALUES: u8 = 4;

/// A function, or a method of class slot `class`.
#[derive(Clone, Debug)]
struct Def {
    /// Follows the definition through every op but add and duplicate.
    id: usize,
    class: Option<usize>,
    name: u8,
    body: Vec<u8>,
}

#[derive(Clone, Debug)]
struct Version {
    defs: Vec<Def>,
    classes: [String; 2],
}

impl Version {
    /// The definition's entity name, without any `#n`.
    fn key(&self, d: &Def) -> String {
        match d.class {
            Some(c) => format!("{}.f{}", self.classes[c], d.name),
            None => format!("f{}", d.name),
        }
    }

    fn is_only(&self, key: &str) -> bool {
        self.defs.iter().filter(|d| self.key(d) == key).count() == 1
    }

    fn has_class(&self, slot: usize) -> bool {
        self.defs.iter().any(|d| d.class == Some(slot))
    }

    /// Each class stands where its first member is and holds all its members.
    fn render(&self, lang: Language) -> String {
        let mut blocks = Vec::new();
        if lang == Language::Go {
            blocks.push("package p\n".to_owned());
        }
        let mut done = [false; 2];
        for d in &self.defs {
            let Some(c) = d.class else {
                blocks.push(render_def(lang, None, d));
                continue;
            };
            if std::mem::replace(&mut done[c], true) {
                continue;
            }
            let class = self.classes[c].as_str();
            let members: Vec<String> = self
                .defs
                .iter()
                .filter(|m| m.class == Some(c))
                .map(|m| render_def(lang, Some(class), m))
                .collect();
            let members = members.join("\n");
            blocks.push(match lang {
                Language::TypeScript => format!("class {class} {{\n{members}}}\n"),
                Language::Python => format!("class {class}:\n{members}"),
                _ => format!("type {class} struct{{}}\n\n{members}"),
            });
        }
        blocks.join("\n")
    }
}

fn render_def(lang: Language, class: Option<&str>, d: &Def) -> String {
    let n = d.name;
    // Go methods stand at the top level.
    let pad = match (lang, class) {
        (Language::TypeScript, Some(_)) => "  ",
        (Language::Python, Some(_)) => "    ",
        _ => "",
    };
    let (head, tail) = match (lang, class) {
        (Language::TypeScript, None) => (format!("function f{n}() {{"), "}"),
        (Language::TypeScript, Some(_)) => (format!("f{n}() {{"), "}"),
        (Language::Python, None) => (format!("def f{n}():"), ""),
        (Language::Python, Some(_)) => (format!("def f{n}(self):"), ""),
        (_, None) => (format!("func f{n}() {{"), "}"),
        (_, Some(class)) => (format!("func (r *{class}) f{n}() {{"), "}"),
    };
    let mut s = format!("{pad}{head}\n");
    for v in &d.body {
        s += &match lang {
            Language::TypeScript => format!("{pad}  const v{v} = step({v});\n"),
            Language::Python => format!("{pad}    v{v} = step({v})\n"),
            _ => format!("\tv{v} := step({v})\n"),
        };
    }
    if !tail.is_empty() {
        s += &format!("{pad}{tail}\n");
    }
    s
}

#[derive(Clone, Debug)]
enum Op {
    Edit {
        at: usize,
        line: usize,
        by: u8,
    },
    Delete {
        at: usize,
    },
    Add {
        to: usize,
        def: Def,
    },
    Move {
        at: usize,
        to: usize,
    },
    Rename {
        at: usize,
        name: u8,
        edit: Option<(usize, u8)>,
    },
    Duplicate {
        at: usize,
        to: usize,
        name: Option<u8>,
    },
    RenameClass {
        slot: usize,
    },
}

/// Change one body line to another value.
fn edit(d: &mut Def, line: usize, by: u8) {
    let i = line % d.body.len();
    d.body[i] = (d.body[i] + by) % VALUES;
}

fn apply(base: &Version, ops: Vec<Op>) -> Version {
    let mut v = base.clone();
    let mut next = base.defs.len();
    for op in ops {
        let len = v.defs.len();
        match op {
            Op::Add { to, mut def } => {
                def.id = next;
                next += 1;
                v.defs.insert(to % (len + 1), def);
            }
            Op::RenameClass { slot } => v.classes[slot] = format!("B{slot}"),
            // The rest need a definition to work on.
            _ if len == 0 => {}
            Op::Edit { at, line, by } => edit(&mut v.defs[at % len], line, by),
            Op::Delete { at } => {
                v.defs.remove(at % len);
            }
            Op::Move { at, to } => {
                let d = v.defs.remove(at % len);
                v.defs.insert(to % len, d);
            }
            Op::Rename { at, name, edit: e } => {
                let d = &mut v.defs[at % len];
                d.name = name;
                if let Some((line, by)) = e {
                    edit(d, line, by);
                }
            }
            Op::Duplicate { at, to, name } => {
                let mut d = v.defs[at % len].clone();
                d.id = next;
                next += 1;
                d.name = name.unwrap_or(d.name);
                v.defs.insert(to % (len + 1), d);
            }
        }
    }
    v
}

fn def() -> impl Strategy<Value = Def> {
    (
        prop::option::of(0usize..2),
        0..NAMES,
        prop::collection::vec(0..VALUES, 5..=8),
    )
        .prop_map(|(class, name, body)| Def {
            id: 0,
            class,
            name,
            body,
        })
}

fn op() -> impl Strategy<Value = Op> {
    let at = 0usize..64;
    let line = (0usize..64, 1..VALUES);
    prop_oneof![
        (at.clone(), line.clone()).prop_map(|(at, (line, by))| Op::Edit { at, line, by }),
        at.clone().prop_map(|at| Op::Delete { at }),
        (at.clone(), def()).prop_map(|(to, def)| Op::Add { to, def }),
        (at.clone(), at.clone()).prop_map(|(at, to)| Op::Move { at, to }),
        (at.clone(), 0..NAMES, prop::option::of(line)).prop_map(|(at, name, edit)| Op::Rename {
            at,
            name,
            edit
        }),
        (at.clone(), at, prop::option::of(0..NAMES)).prop_map(|(at, to, name)| Op::Duplicate {
            at,
            to,
            name
        }),
        (0usize..2).prop_map(|slot| Op::RenameClass { slot }),
    ]
}

/// Base, ours and theirs.
fn case() -> impl Strategy<Value = [Version; 3]> {
    let ops = || prop::collection::vec(op(), 0..5);
    (prop::collection::vec(def(), 1..=8), ops(), ops()).prop_map(|(mut defs, ours, theirs)| {
        for (id, d) in defs.iter_mut().enumerate() {
            d.id = id;
        }
        let base = Version {
            defs,
            classes: ["A0".to_owned(), "A1".to_owned()],
        };
        let ours = apply(&base, ours);
        let theirs = apply(&base, theirs);
        [base, ours, theirs]
    })
}

/// One version as the matcher sees it. In the damaged runs `src` may not be
/// the text the entities were parsed from.
#[derive(Clone, Copy)]
struct File<'a> {
    entities: &'a [Entity],
    src: &'a str,
}

impl<'a> File<'a> {
    /// An entity's text, or "" where the span doesn't fit the source.
    fn text(&self, i: usize) -> &'a str {
        self.src
            .get(self.entities[i].span.clone())
            .unwrap_or_default()
    }

    fn find(&self, kind: EntityKind, name: &str) -> Option<usize> {
        self.entities
            .iter()
            .position(|e| e.kind == kind && e.name == name)
    }
}

/// One version's entity index in a change.
type PickIndex = fn(&EntityChange) -> Option<usize>;

/// `match_entities`, or with the language's options as the merge calls it.
fn run(opts: Option<&MatchOptions>, [b, o, t]: [File; 3]) -> Vec<EntityChange> {
    let src = Sources {
        base: b.src,
        ours: o.src,
        theirs: t.src,
    };
    match opts {
        None => match_entities(b.entities, o.entities, t.entities, src),
        Some(opts) => match_entities_with(b.entities, o.entities, t.entities, src, opts),
    }
}

fn exactly_once(files: [File; 3], out: &[EntityChange], ctx: &str) -> Result<(), TestCaseError> {
    let picks: [PickIndex; 3] = [|c| c.base, |c| c.ours.index, |c| c.theirs.index];
    for (file, (pick, version)) in files
        .iter()
        .zip(picks.into_iter().zip(["base", "ours", "theirs"]))
    {
        let mut seen: Vec<usize> = out.iter().filter_map(pick).collect();
        seen.sort_unstable();
        let all: Vec<usize> = (0..file.entities.len()).collect();
        prop_assert_eq!(seen, all, "{} indexes\n{:#?}\n{}", version, out, ctx);
    }
    Ok(())
}

fn unchanged_is_identical(
    [b, o, t]: [File; 3],
    out: &[EntityChange],
    ctx: &str,
) -> Result<(), TestCaseError> {
    for c in out {
        for (file, side) in [(o, &c.ours), (t, &c.theirs)] {
            let same = match side.change {
                Change::Unchanged | Change::Moved => true,
                Change::Modified => false,
                _ => continue,
            };
            let (Some(bi), Some(si)) = (c.base, side.index) else {
                prop_assert!(false, "a version is missing in {c:?}\n{ctx}");
                continue;
            };
            prop_assert_eq!(b.text(bi) == file.text(si), same, "{:?}\n{}", c, ctx);
        }
    }
    Ok(())
}

/// Output order and `name` follow ours by design, so they are left out.
fn swap_symmetric(
    opts: Option<&MatchOptions>,
    [b, o, t]: [File; 3],
    out: &[EntityChange],
    ctx: &str,
) -> Result<(), TestCaseError> {
    fn view<'a>(
        out: &'a [EntityChange],
        sides: impl Fn(&'a EntityChange) -> [&'a Side; 2],
    ) -> Vec<(Option<usize>, EntityKind, [&'a Side; 2])> {
        let mut v: Vec<_> = out.iter().map(|c| (c.base, c.kind, sides(c))).collect();
        v.sort_by_key(|(base, _, [x, y])| (*base, x.index, y.index));
        v
    }
    let swapped = run(opts, [b, t, o]);
    prop_assert_eq!(
        view(out, |c| [&c.ours, &c.theirs]),
        view(&swapped, |c| [&c.theirs, &c.ours]),
        "swapping the sides changes the pairs\n{}",
        ctx
    );
    Ok(())
}

/// A side that is base itself has only unchanged entities. What the other
/// side added is `Absent` there.
fn side_equal_to_base(
    opts: Option<&MatchOptions>,
    [b, o, t]: [File; 3],
    ctx: &str,
) -> Result<(), TestCaseError> {
    for x in [o, t] {
        let ours = run(opts, [b, b, x]);
        let theirs = run(opts, [b, x, b]);
        let sides = ours
            .iter()
            .map(|c| (c, &c.ours))
            .chain(theirs.iter().map(|c| (c, &c.theirs)));
        for (c, side) in sides {
            let want = Side {
                index: c.base,
                change: match c.base {
                    Some(_) => Change::Unchanged,
                    None => Change::Absent,
                },
            };
            prop_assert_eq!(side, &want, "{:?}\n{}", c, ctx);
        }
    }
    Ok(())
}

/// The definitions and classes `side` keeps from `base` under the same name,
/// kind and container, with no same-named sibling in either version.
fn kept(lang: Language, base: &Version, side: &Version) -> Vec<(EntityKind, String)> {
    let mut out = Vec::new();
    for b in &base.defs {
        let key = base.key(b);
        let same = side.defs.iter().any(|s| s.id == b.id && side.key(s) == key);
        if same && base.is_only(&key) && side.is_only(&key) {
            let kind = match b.class {
                Some(_) => EntityKind::Method,
                None => EntityKind::Function,
            };
            out.push((kind, key));
        }
    }
    let class_kind = match lang {
        Language::Go => EntityKind::Type,
        _ => EntityKind::Class,
    };
    for slot in 0..2 {
        let name = &base.classes[slot];
        if base.has_class(slot) && side.has_class(slot) && side.classes[slot] == *name {
            out.push((class_kind, name.clone()));
        }
    }
    out
}

fn kept_pairs_with_itself(
    lang: Language,
    versions: &[Version; 3],
    [b, o, t]: [File; 3],
    out: &[EntityChange],
    ctx: &str,
) -> Result<(), TestCaseError> {
    let sides: [(&Version, File, PickIndex); 2] = [
        (&versions[1], o, |c| c.ours.index),
        (&versions[2], t, |c| c.theirs.index),
    ];
    for (version, file, index) in sides {
        for (kind, name) in kept(lang, &versions[0], version) {
            let (bi, si) = (b.find(kind, &name), file.find(kind, &name));
            prop_assert!(
                bi.is_some() && si.is_some(),
                "{kind:?} {name} was not parsed\n{ctx}"
            );
            prop_assert!(
                out.iter().any(|c| c.base == bi && index(c) == si),
                "{kind:?} {name} is not paired with itself\n{out:#?}\n{ctx}"
            );
        }
    }
    Ok(())
}

fn context(lang: Language, [b, o, t]: [&str; 3]) -> String {
    format!("{lang:?}\n--- base\n{b}\n--- ours\n{o}\n--- theirs\n{t}")
}

/// The checks that hold for any entities and any sources.
fn check_any(lang: Language, files: [File; 3], ctx: &str) -> Result<(), TestCaseError> {
    let for_language = MatchOptions::for_language(lang);
    for opts in [None, Some(&for_language)] {
        let out = run(opts, files);
        exactly_once(files, &out, ctx)?;
        unchanged_is_identical(files, &out, ctx)?;
        swap_symmetric(opts, files, &out, ctx)?;
    }
    Ok(())
}

/// Undamaged files always parse.
fn parse(lang: Language, src: &str) -> Vec<Entity> {
    parse_entities(lang, src).unwrap_or_else(|e| panic!("{lang:?}: {e}\n{src}"))
}

/// Cut `text` at a character boundary and put garbage there.
fn damage(text: &str, at: usize, garbage: &str, truncate: bool) -> String {
    let mut at = at % (text.len() + 1);
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let rest = if truncate { "" } else { &text[at..] };
    format!("{}{garbage}{rest}", &text[..at])
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn pairs_are_exact(versions in case()) {
        for lang in LANGS {
            let texts = versions.each_ref().map(|v| v.render(lang));
            let entities = texts.each_ref().map(|s| parse(lang, s));
            let files = [0, 1, 2].map(|k| File { entities: &entities[k], src: &texts[k] });
            let ctx = context(lang, texts.each_ref().map(String::as_str));
            check_any(lang, files, &ctx)?;
            let for_language = MatchOptions::for_language(lang);
            for opts in [None, Some(&for_language)] {
                side_equal_to_base(opts, files, &ctx)?;
                kept_pairs_with_itself(lang, &versions, files, &run(opts, files), &ctx)?;
            }
        }
    }

    #[test]
    fn damaged_inputs(
        versions in case(),
        damage_at in prop::collection::vec(
            (
                0usize..10_000,
                prop::sample::select(vec!["", "\"", "/*", "{", "é", "\r\n"]),
                any::<bool>(),
            ),
            3,
        ),
    ) {
        for lang in LANGS {
            let texts = versions.each_ref().map(|v| v.render(lang));
            let broken = [0, 1, 2].map(|k| {
                let (at, garbage, truncate) = damage_at[k];
                damage(&texts[k], at, garbage, truncate)
            });
            let entities = texts.each_ref().map(|s| parse(lang, s));
            let broken_entities = broken.each_ref().map(|s| parse_entities(lang, s).ok());
            // Each one damaged alone, then all three.
            for only in [Some(0), Some(1), Some(2), None] {
                let hit = |k: usize| only.map_or(true, |j| j == k);
                let srcs = [0, 1, 2].map(|k| if hit(k) { &broken[k] } else { &texts[k] });
                let ctx = context(lang, srcs.map(String::as_str));
                // Most damage doesn't parse. The intact entities still reach
                // the matcher, with spans that don't fit the damaged text.
                let files = [0, 1, 2].map(|k| File { entities: &entities[k], src: srcs[k] });
                check_any(lang, files, &ctx)?;

                let parsed = [0, 1, 2].map(|k| {
                    if hit(k) { broken_entities[k].as_deref() } else { Some(&entities[k][..]) }
                });
                if let [Some(b), Some(o), Some(t)] = parsed {
                    let files = [(b, srcs[0]), (o, srcs[1]), (t, srcs[2])]
                        .map(|(entities, src)| File { entities, src });
                    check_any(lang, files, &ctx)?;
                }
            }
        }
    }
}

/// Whether a definition `side` kept has another one of its kind with the
/// same body beside it, which a match by body alone could take for it.
fn has_look_alike(lang: Language, base: &Version, side: &Version) -> bool {
    kept(lang, base, side).iter().any(|(_, key)| {
        side.defs.iter().any(|d| {
            side.key(d) == *key
                && side.defs.iter().any(|x| {
                    side.key(x) != *key
                        && x.class.is_some() == d.class.is_some()
                        && x.body == d.body
                })
        })
    })
}

/// Not vacuous: every kind of change, overloads and look-alikes all occur.
#[test]
fn generator_reaches_every_change() {
    const WHAT: [&str; 7] = [
        "renamed",
        "moved",
        "modified",
        "deleted",
        "added",
        "overload",
        "look-alike",
    ];
    let mut runner = TestRunner::new(config());
    let strategy = case();
    let mut counts = [[0; WHAT.len()]; LANGS.len()];
    for _ in 0..runner.config().cases {
        let versions = strategy.new_tree(&mut runner).expect("a case").current();
        for (lang, counts) in LANGS.into_iter().zip(&mut counts) {
            let texts = versions.each_ref().map(|v| v.render(lang));
            let entities = texts.each_ref().map(|s| parse(lang, s));
            let files = [0, 1, 2].map(|k| File {
                entities: &entities[k],
                src: &texts[k],
            });
            let out = run(None, files);
            let named = |kind: EntityKind| kind != EntityKind::Interstitial;
            let any = |f: fn(&Change) -> bool| {
                out.iter()
                    .filter(|c| named(c.kind))
                    .any(|c| f(&c.ours.change) || f(&c.theirs.change))
            };
            let [base, ours, theirs] = &versions;
            let seen = [
                any(|c| matches!(c, Change::Renamed { .. })),
                any(|c| *c == Change::Moved),
                any(|c| *c == Change::Modified),
                any(|c| *c == Change::Deleted),
                any(|c| *c == Change::Added),
                entities
                    .iter()
                    .flatten()
                    .any(|e| named(e.kind) && e.name.ends_with("#2")),
                has_look_alike(lang, base, ours) || has_look_alike(lang, base, theirs),
            ];
            for (count, seen) in counts.iter_mut().zip(seen) {
                *count += usize::from(seen);
            }
        }
    }
    for (lang, counts) in LANGS.into_iter().zip(counts) {
        println!(
            "{lang:?}: {:?}",
            WHAT.iter().zip(counts).collect::<Vec<_>>()
        );
        for (what, n) in WHAT.iter().zip(counts) {
            assert!(n >= 10, "{lang:?}: {what} in only {n} cases");
        }
    }
}
