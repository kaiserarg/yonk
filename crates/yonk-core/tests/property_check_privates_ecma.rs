//! Check private names (`checks/privates_ecma.rs`) against a model of
//! JavaScript's scope rules: a `#x` belongs to the innermost class body around
//! it that declares it. One side removes declarations of private names, the
//! other adds uses of them. The merged text comes from the model, not from the
//! merge engine (bead yonk-vvpkb).
use std::collections::{BTreeMap, BTreeSet};

use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::Language;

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

/// `#k` starts two of the others, so a prefix must not count as the name.
const NAMES: [&str; 4] = ["#k", "#k2", "#key", "#$é"];

const FILES: [(&str, Language); 5] = [
    ("src/a.js", Language::JavaScript),
    ("src/b.ts", Language::TypeScript),
    ("src/c.tsx", Language::Tsx),
    ("src/d.jsx", Language::JavaScript),
    ("src/e.mjs", Language::JavaScript),
];

/// The files a row of the tables below can be written in.
#[derive(Clone, Copy, Debug, PartialEq)]
enum In {
    Any,
    Types,
    Jsx,
}
use In::*;

type Row = (In, &'static str);

/// The rows of `table` that `lang` can hold, indexed by `sel`.
fn pick(table: &[Row], sel: usize, lang: Language) -> &'static str {
    let ok = |on: In| match on {
        Any => true,
        Types => lang != Language::JavaScript,
        Jsx => lang != Language::TypeScript,
    };
    let rows: Vec<&'static str> = table.iter().filter(|r| ok(r.0)).map(|r| r.1).collect();
    rows[sel % rows.len()]
}

/// Members that declare `#k`.
const DECLS: [Row; 14] = [
    (Any, PAIR),
    (Any, "#k;"),
    (Any, "#k = 1;"),
    (Any, "static #k = 1;"),
    (Any, "#k() { return 1; }"),
    (Any, "static #k() {}"),
    (Any, "get #k() { return 1; }"),
    (Any, "set #k(v) {}"),
    (Any, "async #k() {}"),
    (Any, "*#k() {}"),
    (Any, "#k = () => { return 1; };"),
    (Types, "readonly #k: number = 1;"),
    (Types, "#k?: string;"),
    (Types, "#k<T>(v: T): T { return v; }"),
];
const PAIR: &str = "get #k() { return 1; } set #k(v) {}";
/// What is left of `PAIR` when only its getter goes.
const HALF: &str = "set #k(v) {}";

/// Expressions that use `#k` once per occurrence of it.
const USES: [Row; 20] = [
    (Any, "this.#k"),
    (Any, "o.#k"),
    (Any, "#k in o"),
    (Any, "this.#k()"),
    (Any, "o?.#k"),
    (Any, "(o.#k = 1)"),
    (Any, "o.a.#k.b"),
    (Any, "`this.x ${this.#k}`"),
    (Any, "!(#k in o)"),
    (Any, "o.#k++"),
    (Any, "[...o.#k]"),
    (Any, "(#k in o && o.#k)"),
    (Any, "new o.#k()"),
    (Any, "o.#k`x`"),
    (Any, "({ a: o.#k }).a"),
    (Any, "([o.#k] = [1])"),
    (Any, "(o.a && #k in o)"),
    (Types, "(o as any).#k"),
    (Types, "o.#k!"),
    (Jsx, "<p>{o.#k}</p>"),
];

/// Expressions that only spell `#k` in text.
const TEXTS: [Row; 10] = [
    (Any, "'this.#k'"),
    (Any, "\"#k in o\""),
    (Any, "`this.#k`"),
    (Any, "`${o.a} o.#k()`"),
    (Any, "`\\${this.#k}`"),
    (Any, "/o.#k/"),
    (Any, "(/* this.#k() */ 1)"),
    (Any, "o['#k']"),
    (Any, "[ // #k in o\n1]"),
    (Jsx, "<p>this.#k</p>"),
];

/// Class members that hold an expression (`E`), with a name of their own
/// (`M`).
const PLACES: [&str; 9] = [
    "M(o) { return E; }",
    "M = (o) => E;",
    "static { const o = f(); f(E); }",
    "[f((o) => E)]() {}",
    "get M() { const o = this; return E; }",
    "M() { function g(o) { return E; } return g; }",
    "M(o, v = E) {}",
    "M = { a(o) { return E; } };",
    "static async *M(o) { yield E; }",
];
/// The place after `PLACES`: an argument of the `extends` clause, which the
/// class body is not around.
const HERITAGE: usize = PLACES.len();

/// How a class (`C`) stands at the top level: its text and its name. `N` is
/// unique to the class, `K` is not. The default export
/// must come last.
const TOP: [(&str, &str); 10] = [
    ("C", "N"),
    ("export C", "N"),
    ("const cN = C;", ""),
    ("const cN = C;", "K"),
    ("function fN() { C return K; }", "K"),
    ("f(C);", ""),
    ("const fN = () => C;", ""),
    ("if (f) { C }", "K"),
    ("const oN = { a: C };", ""),
    ("export default C", ""),
];
/// How a class stands in the body of another one.
const NESTED: [(&str, &str); 7] = [
    ("nN = C;", ""),
    ("static nN = C;", "K"),
    ("nN() { return C; }", ""),
    ("nN() { C return K; }", "K"),
    ("static { C }", "K"),
    ("[f(C)]() {}", ""),
    ("nN() { return () => { C f(N); }; }", "N"),
];
/// The place after `NESTED`: in the `extends` clause of the other class.
const IN_HERITAGE: usize = NESTED.len();

#[derive(Clone, Debug)]
struct Class {
    file: usize,
    /// The class this one is written in.
    parent: Option<usize>,
    /// Index into `TOP` or `NESTED`.
    shape: usize,
    /// Base's declarations: index into `NAMES`, and into `DECLS`.
    decls: BTreeMap<usize, usize>,
    /// Whether nested classes and declarations stand after the other members.
    late: bool,
}

/// A member with an expression that a side adds, or that base has.
#[derive(Clone, Debug)]
struct Member {
    class: usize,
    /// Index into `NAMES`.
    name: usize,
    /// Only text, or a use.
    text: bool,
    expr: usize,
    place: usize,
    /// The expression stands in a new class of its own, which may declare the
    /// name again (index into `DECLS`).
    wrap: Option<Option<usize>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    Remover,
    User,
    Merged,
}
use Version::*;

#[derive(Clone, Debug)]
struct Case {
    /// Index into `FILES` of each file.
    files: Vec<usize>,
    classes: Vec<Class>,
    remover: MergeSide,
    /// The (class, name) pairs the remover deletes; `true`: only the getter
    /// of an accessor pair.
    removed: BTreeMap<(usize, usize), bool>,
    /// The remover also declares the name in this class. At most one: with two
    /// moves of a name the check can report it once per side it blames.
    moved: Option<(usize, usize, usize)>,
    /// The remover also renames this class.
    renamed: Option<usize>,
    /// The user also declares the name in this class.
    redeclared: Option<(usize, usize, usize)>,
    /// Members of base. The remover drops those it breaks.
    existing: Vec<Member>,
    /// Members the user adds.
    added: Vec<Member>,
}

impl Case {
    fn lang(&self, class: usize) -> Language {
        FILES[self.files[self.classes[class].file]].1
    }

    /// The text that declares `name` in the body of `class`, if any does.
    fn decl(&self, version: Version, class: usize, name: usize) -> Option<&'static str> {
        let removes = matches!(version, Remover | Merged);
        let adds = matches!(version, User | Merged);
        let extra = |on: bool, d: Option<(usize, usize, usize)>| {
            d.filter(|d| on && (d.0, d.1) == (class, name))
                .map(|d| pick(&DECLS, d.2, self.lang(class)))
        };
        let base = self.classes[class]
            .decls
            .get(&name)
            .map(|&d| pick(&DECLS, d, self.lang(class)));
        let kept = match self.removed.get(&(class, name)) {
            Some(half) if removes => base.filter(|d| *half && *d == PAIR).map(|_| HALF),
            _ => base,
        };
        kept.or_else(|| extra(adds, self.redeclared))
            .or_else(|| extra(removes, self.moved))
    }

    /// The class whose body is the next one around `class`.
    fn around(&self, class: usize) -> Option<usize> {
        let c = &self.classes[class];
        match c.parent {
            Some(p) if c.shape == IN_HERITAGE => self.around(p),
            parent => parent,
        }
    }

    /// The classes whose bodies are around `m`, innermost first.
    fn scopes(&self, m: &Member) -> Vec<usize> {
        let first = if m.place == HERITAGE {
            self.around(m.class)
        } else {
            Some(m.class)
        };
        std::iter::successors(first, |&c| self.around(c)).collect()
    }

    /// The model: whether a class around `m` declares its name.
    fn resolves(&self, version: Version, m: &Member) -> bool {
        matches!(m.wrap, Some(Some(_)))
            || self
                .scopes(m)
                .iter()
                .any(|&c| self.decl(version, c, m.name).is_some())
    }

    /// Whether the remover declares `name` in another class of the file `path`.
    fn moves(&self, path: &str, name: &str) -> bool {
        self.moved.is_some_and(|(class, n, _)| {
            NAMES[n] == name && FILES[self.files[self.classes[class].file]].0 == path
        })
    }

    fn members(&self, version: Version) -> Vec<&Member> {
        // The remover cleaned up after itself, so the merge has too.
        let keep = |m: &&Member| {
            matches!(version, Base | User) || m.text || self.resolves(Remover, m)
        };
        let mut out: Vec<&Member> = self.existing.iter().filter(keep).collect();
        if matches!(version, User | Merged) {
            out.extend(&self.added);
        }
        out
    }

    /// The uses that no class around them declares, by file and name.
    fn broken(&self, version: Version) -> BTreeMap<(usize, usize), usize> {
        let mut out = BTreeMap::new();
        for m in self.members(version) {
            if !m.text && !self.resolves(version, m) {
                let expr = pick(&USES, m.expr, self.lang(m.class));
                *out.entry((self.classes[m.class].file, m.name)).or_insert(0) +=
                    expr.matches("#k").count();
            }
        }
        out
    }

    /// The expression of `m`, with its new class if it has one.
    fn expr(&self, m: &Member) -> String {
        let lang = self.lang(m.class);
        let table: &[Row] = if m.text { &TEXTS } else { &USES };
        let mut e = pick(table, m.expr, lang).to_string();
        if let Some(decl) = m.wrap {
            let decl = decl.map_or("", |d| pick(&DECLS, d, lang));
            e = format!("class {{ {decl} w(o) {{ return {e}; }} }}");
        }
        e.replace("#k", NAMES[m.name])
    }

    fn render_class(&self, version: Version, i: usize) -> String {
        let c = &self.classes[i];
        let (wrapper, name) = match c.parent {
            None => TOP[c.shape],
            Some(_) if c.shape == IN_HERITAGE => ("C", ""),
            Some(_) => NESTED[c.shape],
        };
        let renamed = self.renamed == Some(i) && matches!(version, Remover | Merged);
        let unique = format!("{}{i}", if renamed { "J" } else { "N" });
        let mut heritage = Vec::new();
        let mut decls: Vec<String> = (0..NAMES.len())
            .filter_map(|n| Some(self.decl(version, i, n)?.replace("#k", NAMES[n])))
            .collect();
        for (j, child) in self.classes.iter().enumerate() {
            if child.parent == Some(i) {
                let text = self.render_class(version, j);
                if child.shape == IN_HERITAGE {
                    heritage.push(text);
                } else {
                    decls.push(text);
                }
            }
        }
        let mut members = Vec::new();
        for (j, m) in self.members(version).into_iter().enumerate() {
            if m.class != i {
                continue;
            }
            let e = self.expr(m);
            match PLACES.get(m.place) {
                Some(place) => {
                    members.push(place.replace('M', &format!("m{j}")).replace('E', &e));
                }
                None => heritage.push(format!("(o) => {e}")),
            }
        }
        let (first, last) = if c.late {
            (members, decls)
        } else {
            (decls, members)
        };
        let body: String = first
            .iter()
            .chain(&last)
            .map(|m| format!("  {m}\n"))
            .collect();
        let extends = if heritage.is_empty() {
            String::new()
        } else {
            format!(" extends f({})", heritage.join(", "))
        };
        let class = format!("class {name}{extends} {{\n{body}}}");
        // The class goes in last: its text may hold the placeholders.
        let (before, after) = wrapper.split_once('C').expect("a place for the class");
        let class = if name == "N" {
            class.replacen('N', &unique, 1)
        } else {
            class
        };
        let own = |s: &str| s.replace('N', &unique);
        own(before) + &class + &own(after)
    }

    fn render(&self, version: Version, file: usize) -> String {
        let mut s = String::from("import { f } from './f';\n");
        for (i, c) in self.classes.iter().enumerate() {
            if c.file == file && c.parent.is_none() {
                s += &self.render_class(version, i);
                s.push('\n');
            }
        }
        s
    }

    /// Each file's base, ours, theirs and merged text.
    fn texts(&self) -> Vec<[String; 4]> {
        let versions = match self.remover {
            MergeSide::Ours => [Base, Remover, User, Merged],
            MergeSide::Theirs => [Base, User, Remover, Merged],
        };
        (0..self.files.len())
            .map(|i| versions.map(|v| self.render(v, i)))
            .collect()
    }

    /// How the user's members come close to a break without being one: they
    /// name something the remover deleted from a class around them.
    fn near_misses(&self) -> BTreeSet<&'static str> {
        let mut out = BTreeSet::new();
        for m in &self.added {
            let mut scopes = self.scopes(m);
            let Some(at) = scopes
                .iter()
                .position(|&c| self.removed.contains_key(&(c, m.name)))
            else {
                continue;
            };
            let class = scopes[at];
            let outer = scopes.split_off(at + 1);
            let declares = |c: &usize| self.decl(Merged, *c, m.name).is_some();
            if m.text {
                out.insert("text");
            } else if matches!(m.wrap, Some(Some(_))) || scopes[..at].iter().any(declares) {
                out.insert("declared again");
            } else if declares(&class) {
                out.insert("half a pair");
            } else if outer.iter().any(declares) {
                out.insert("outer class");
            }
        }
        out
    }
}

fn members() -> impl Strategy<Value = (Member, bool)> {
    (
        any::<usize>(),
        any::<usize>(),
        prop::bool::weighted(0.25),
        any::<usize>(),
        0..=HERITAGE,
        prop::option::weighted(0.25, prop::option::of(any::<usize>())),
        prop::bool::weighted(0.8),
    )
        .prop_map(|(class, name, text, expr, place, wrap, aim)| {
            let m = Member {
                class,
                name,
                text,
                expr,
                place,
                wrap,
            };
            (m, aim)
        })
}

#[derive(Clone, Debug)]
struct RawClass {
    second_file: bool,
    parent: Option<usize>,
    shape: usize,
    decls: BTreeMap<usize, usize>,
    late: bool,
}

fn raw_classes() -> impl Strategy<Value = RawClass> {
    (
        any::<bool>(),
        prop::option::weighted(0.65, any::<usize>()),
        any::<usize>(),
        // The first name most often, so that classes share it.
        prop::collection::btree_map(
            prop_oneof![3 => Just(0), 2 => 0..NAMES.len()],
            prop_oneof![1 => Just(0), 4 => any::<usize>()],
            0..3,
        ),
        any::<bool>(),
    )
        .prop_map(|(second_file, parent, shape, decls, late)| RawClass {
            second_file,
            parent,
            shape,
            decls,
            late,
        })
}

/// Point `m` at a class and at a name that `version` declares around it: at
/// a removed one if `aim` is set and there is one. Without any, a use becomes
/// text.
fn settle(case: &Case, version: Version, (mut m, aim): (Member, bool)) -> Member {
    let targets: Vec<&(usize, usize)> = case.removed.keys().collect();
    let below = |m: &Member, class| case.scopes(m).contains(&class);
    let n = case.classes.len();
    let (class, name) = (m.class, m.name);
    m.class = class % n;
    if aim {
        // A class with the removed declaration around it.
        let &(target, removed) = targets[name % targets.len()];
        let mut ok = Vec::new();
        for c in 0..n {
            m.class = c;
            if below(&m, target) {
                ok.push(c);
            }
        }
        if ok.is_empty() {
            m.place = 0;
            ok.push(target);
        }
        m.class = ok[class % ok.len()];
        m.name = removed;
        return m;
    }
    let visible: Vec<usize> = (0..NAMES.len())
        .filter(|&name| case.resolves(version, &Member { name, ..m.clone() }))
        .collect();
    if visible.is_empty() {
        m.text = true;
        m.name = name % NAMES.len();
    } else {
        m.name = visible[name % visible.len()];
    }
    m
}

fn cases() -> impl Strategy<Value = Case> {
    let extra = || {
        prop::option::weighted(0.25, (any::<usize>(), 0..NAMES.len(), any::<usize>()))
    };
    (
        (0..FILES.len(), prop::option::weighted(0.3, 1..FILES.len())),
        prop::collection::vec(raw_classes(), 1..7),
        any::<bool>(),
        prop::collection::vec((any::<usize>(), any::<bool>()), 1..4),
        (extra(), extra()),
        prop::option::weighted(0.2, any::<usize>()),
        prop::collection::vec(members(), 0..3),
        prop::collection::vec(members(), 1..4),
    )
        .prop_map(
            |((file, second), raw, ours, removed, (moved, redeclared), renamed, existing, added)| {
                let mut files = vec![file];
                files.extend(second.map(|d| (file + d) % FILES.len()));
                let mut classes: Vec<Class> = Vec::new();
                let mut has_default = [false; 2];
                for r in raw {
                    let parent = r.parent.filter(|_| !classes.is_empty());
                    let parent = parent.map(|p| p % classes.len());
                    let file = match parent {
                        Some(p) => classes[p].file,
                        None => usize::from(r.second_file && files.len() > 1),
                    };
                    let shape = if parent.is_some() {
                        r.shape % (NESTED.len() + 1)
                    } else {
                        // A module has one default export.
                        let n = TOP.len() - usize::from(has_default[file]);
                        let shape = r.shape % n;
                        has_default[file] |= shape == TOP.len() - 1;
                        shape
                    };
                    classes.push(Class {
                        file,
                        parent,
                        shape,
                        decls: r.decls,
                        late: r.late,
                    });
                }
                if classes.iter().all(|c| c.decls.is_empty()) {
                    classes[0].decls.insert(0, 0);
                }
                let declared: Vec<(usize, usize)> = classes
                    .iter()
                    .enumerate()
                    .flat_map(|(i, c)| c.decls.keys().map(move |&n| (i, n)))
                    .collect();
                let free = |d: Option<(usize, usize, usize)>| {
                    d.map(|(c, n, d)| (c % classes.len(), n, d))
                        .filter(|&(c, n, _)| !declared.contains(&(c, n)))
                };
                let (moved, redeclared) = (free(moved), free(redeclared));
                let mut case = Case {
                    files,
                    remover: if ours {
                        MergeSide::Ours
                    } else {
                        MergeSide::Theirs
                    },
                    removed: removed
                        .iter()
                        .map(|&(at, half)| (declared[at % declared.len()], half))
                        .collect(),
                    moved,
                    renamed: renamed.map(|c| c % classes.len()),
                    redeclared,
                    classes,
                    existing: Vec::new(),
                    added: Vec::new(),
                };
                case.existing = existing.into_iter().map(|m| settle(&case, Base, m)).collect();
                case.added = added.into_iter().map(|m| settle(&case, User, m)).collect();
                case
            },
        )
}

/// The findings of this check, sorted: private names in references.
fn private(mut found: Vec<Finding>) -> Vec<Finding> {
    found.retain(|f| f.kind == FindingKind::BrokenReference && f.symbol.starts_with('#'));
    found.sort_by(|a, b| (&a.path, &a.symbol, &a.message).cmp(&(&b.path, &b.symbol, &b.message)));
    found
}

fn check_files(files: &[usize], texts: &[[String; 4]]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(texts)
        .map(|(&file, [base, ours, theirs, merged])| FileVersions {
            path: FILES[file].0,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    private(check_merge(&versions))
}

/// `found` as it reads when ours and theirs trade places.
fn swapped(mut found: Vec<Finding>) -> Vec<Finding> {
    for f in &mut found {
        f.side = f.side.map(|s| match s {
            MergeSide::Ours => MergeSide::Theirs,
            MergeSide::Theirs => MergeSide::Ours,
        });
        f.message = f
            .message
            .replace("ours", "\0")
            .replace("theirs", "ours")
            .replace('\0', "theirs");
    }
    private(found)
}

fn context(c: &Case, texts: &[[String; 4]], found: &[Finding]) -> String {
    let mut ctx = format!("{found:#?}\n");
    for (&file, versions) in c.files.iter().zip(texts) {
        for (label, text) in ["base", "ours", "theirs", "merged"].iter().zip(versions) {
            ctx += &format!("--- {} {label}\n{text}", FILES[file].0);
        }
    }
    ctx
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn undeclared_uses_are_reported_and_declared_ones_never(c in cases()) {
        for v in [Base, Remover, User] {
            prop_assert!(c.broken(v).is_empty(), "the generator broke {:?}: {:#?}", v, c);
        }
        let texts = c.texts();
        let found = check_files(&c.files, &texts);
        let ctx = context(&c, &texts, &found);
        let mut expected: Vec<(&str, &str, usize)> = c
            .broken(Merged)
            .into_iter()
            .map(|((file, name), n)| (FILES[c.files[file]].0, NAMES[name], n))
            .collect();
        expected.sort_unstable();
        // One finding per file and name; the message counts the uses.
        let got: Vec<(&str, &str)> = found
            .iter()
            .map(|f| (f.path.as_deref().unwrap_or(""), f.symbol.as_str()))
            .collect();
        let want: Vec<(&str, &str)> = expected.iter().map(|e| (e.0, e.1)).collect();
        prop_assert_eq!(got, want, "expected {:?}\n{}", expected, ctx);
        for (f, (path, name, n)) in found.iter().zip(&expected) {
            let s = if *n == 1 { "" } else { "s" };
            // With the declaration moved to another class of its file, the
            // check may not know which side removed it: it goes by class
            // names, and then by how many classes declare the name.
            let unsure = f.side.is_none() && c.moves(path, name);
            let count = if unsure {
                format!("has {n} more use{s} of it")
            } else {
                format!("added {n} use{s} of it")
            };
            prop_assert!(
                (unsure || f.side == Some(c.remover))
                    && f.message.contains(&count)
                    && f.message.contains(&format!("`{name}`")),
                "expected {:?}\n{}", expected, ctx
            );
        }

        // `check` on each file alone finds the same.
        for (&file, [base, ours, theirs, merged]) in c.files.iter().zip(&texts) {
            let (path, lang) = FILES[file];
            let mut alone = private(check(lang, base, ours, theirs, merged));
            alone.iter_mut().for_each(|f| f.path = Some(path.into()));
            let here: Vec<Finding> =
                found.iter().filter(|f| f.path.as_deref() == Some(path)).cloned().collect();
            prop_assert_eq!(alone, here, "{}", ctx);
        }

        let mut other = texts.clone();
        other.iter_mut().for_each(|t| t.swap(1, 2));
        prop_assert_eq!(swapped(check_files(&c.files, &other)), found, "swapped\n{}", ctx);
    }

    #[test]
    fn a_one_sided_merge_has_no_finding(c in cases()) {
        for [base, ours, theirs, merged] in c.texts() {
            // The broken text too: a side that is already broken is not the
            // merge's doing.
            for side in [&ours, &theirs, &merged] {
                for [o, t] in [[side, &base], [&base, side]] {
                    let texts = [[base.clone(), o.clone(), t.clone(), side.clone()]];
                    let found = check_files(&c.files[..1], &texts);
                    prop_assert!(found.is_empty(), "{}", context(&c, &texts, &found));
                }
            }
        }
    }
}

/// Whether tree-sitter reads `text` without an error, so that the check sees
/// what the model wrote.
fn parses(lang: Language, text: &str) -> bool {
    let grammar = match lang {
        Language::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
        Language::Tsx => tree_sitter_typescript::LANGUAGE_TSX,
        _ => tree_sitter_javascript::LANGUAGE,
    };
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&grammar.into()).unwrap();
    !parser.parse(text, None).unwrap().root_node().has_error()
}

#[test]
fn generator_reaches_the_check() {
    const CASES: usize = 512;
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    let mut broken = 0;
    let mut near = 0;
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    // What the broken uses look like, and where they stand.
    let mut exprs = BTreeSet::new();
    let mut places = BTreeSet::new();
    let mut top = BTreeSet::new();
    let mut nested = BTreeSet::new();
    let mut langs = BTreeSet::new();
    let mut count = |kind, on: bool| *kinds.entry(kind).or_insert(0) += usize::from(on);
    for _ in 0..CASES {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        for (&file, versions) in c.files.iter().zip(c.texts()) {
            for text in &versions {
                assert!(parses(FILES[file].1, text), "{}\n{text}", FILES[file].0);
            }
        }
        let expected = c.broken(Merged);
        let misses = c.near_misses();
        broken += usize::from(!expected.is_empty());
        near += usize::from(expected.is_empty() && !misses.is_empty());
        for kind in ["text", "declared again", "half a pair", "outer class"] {
            count(kind, misses.contains(kind));
        }
        count("two names or files broken", expected.len() > 1);
        count("two uses of one name", expected.values().any(|n| *n > 1));
        for m in c.added.iter().filter(|m| !m.text && !c.resolves(Merged, m)) {
            exprs.insert(pick(&USES, m.expr, c.lang(m.class)));
            places.insert(m.place);
            langs.insert(FILES[c.files[c.classes[m.class].file]].0);
            let class = &c.classes[m.class];
            match class.parent {
                Some(_) => nested.insert(class.shape),
                None => top.insert(class.shape),
            };
            count("broken in a new class", m.wrap == Some(None));
            count("moved elsewhere", c.moved.is_some_and(|d| d.1 == m.name));
            count("declared elsewhere", c.redeclared.is_some_and(|d| d.1 == m.name));
            count("class renamed", c.renamed == Some(m.class));
        }
    }
    eprintln!("of {CASES}: broken {broken}, near misses {near}, {kinds:?}");
    assert!(broken * 10 >= CASES && near * 10 >= CASES);
    assert!(kinds.values().all(|n| *n >= 5), "{kinds:?}");
    assert_eq!(exprs.len(), USES.len(), "{exprs:?}");
    assert_eq!(places.len(), HERITAGE + 1, "{places:?}");
    assert_eq!(top.len(), TOP.len(), "{top:?}");
    assert_eq!(nested.len(), IN_HERITAGE + 1, "{nested:?}");
    assert_eq!(langs.len(), FILES.len(), "{langs:?}");
}
