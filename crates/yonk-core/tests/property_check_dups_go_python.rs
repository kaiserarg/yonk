//! Check duplicate names in Go literals, structs and imports and in Python
//! calls and signatures (`checks/dups_go.rs`, `checks/dups_python.rs`)
//! against a model of what each language accepts: both sides add, move or
//! remove entries at different places of one file. The merged text is built
//! by the model, not by the merge engine.
//!
//! Not generated, because the check does not see them: one key spelled in two
//! ways (`"a"` and `` `a` ``), an import without an alias that repeats a path
//! or has the name of another's alias, and a repeated index in a slice or
//! array literal.
use std::collections::{BTreeMap, BTreeSet};

use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind};
use yonk_core::{parse::parse_entities, Language};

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

/// `_` is a name like any other in Python and as a string key. A Go field or
/// import named `_` can repeat.
const NAMES: [&str; 6] = ["a", "b", "size", "kind", "z", "_"];
const BLANK: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Str,
    Raw,
    Int,
    Float,
    Rune,
    /// A variable, whose value the compiler doesn't know: never a repeat.
    Var,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Map(Key),
    Struct,
    /// One import declaration. All of a file's share one scope.
    Import,
    Call,
    Method,
    Decorator,
    Class,
    Def,
    AsyncDef,
    Lambda,
}
use Kind::*;

const GO_KINDS: [Kind; 12] = [
    Map(Key::Str),
    Map(Key::Raw),
    Map(Key::Int),
    Map(Key::Float),
    Map(Key::Rune),
    Map(Key::Var),
    Struct,
    Struct,
    Import,
    Import,
    Import,
    Import,
];
const PY_KINDS: [Kind; 7] = [Call, Method, Decorator, Class, Def, AsyncDef, Lambda];

impl Kind {
    /// How a finding calls a name repeated here.
    fn label(self) -> &'static str {
        match self {
            Map(_) => "map key",
            Struct => "field",
            Import => "import name",
            Call | Method | Decorator | Class => "keyword argument",
            Def | AsyncDef | Lambda => "parameter",
        }
    }

    fn is_signature(self) -> bool {
        matches!(self, Def | AsyncDef | Lambda)
    }

    /// Whether a place of this kind can be written inside one of `parent`.
    fn nests_in(self, parent: Kind) -> bool {
        match self {
            Map(_) => matches!(parent, Map(_)),
            Struct => parent == Struct,
            Import | Decorator | Class => false,
            // The value of an argument or the default of a parameter.
            Call | Method | Lambda => true,
            // In the body.
            Def | AsyncDef => matches!(parent, Class | Def | AsyncDef),
        }
    }
}

/// One entry of a place: a key, field, import, argument or parameter.
#[derive(Clone, Copy, Debug)]
struct Item {
    /// Index into `NAMES`.
    name: usize,
    /// How it is written; each kind has its own forms.
    form: usize,
    /// Unique in the file, but a moved entry keeps it.
    id: usize,
    /// Unique in the file, also for a moved entry.
    copy: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    Ours,
    Theirs,
    Merged,
}
use Version::*;

const SIDES: [Version; 2] = [Ours, Theirs];

impl Version {
    /// Whether this version has what `by` brought.
    fn has(self, by: Version) -> bool {
        by == Base || self == by || self == Merged
    }
}

#[derive(Clone, Debug)]
struct Place {
    kind: Kind,
    /// The place it is written in.
    parent: Option<usize>,
    base: Vec<Item>,
    /// Who added it, before which entry of `base`, and the entry. The two
    /// sides never add at the same position.
    added: Vec<(Version, usize, Item)>,
    /// Who removed it, and its index in `base`.
    removed: Vec<(Version, usize)>,
    /// Whether ours adds at even positions and theirs at odd ones.
    ours_even: bool,
    /// A second way to write the whole place.
    alt: bool,
    /// Python signatures: who added `*name` and `**name`.
    star: Option<(Version, usize)>,
    kwargs: Option<(Version, usize)>,
}

impl Place {
    fn items(&self, v: Version) -> Vec<Item> {
        let mut out = Vec::new();
        for at in 0..=self.base.len() {
            let here = |(by, gap, _): &&(Version, usize, Item)| v.has(*by) && *gap == at;
            out.extend(self.added.iter().filter(here).map(|(_, _, item)| *item));
            if let Some(item) = self.base.get(at) {
                if !self.removed.iter().any(|(by, i)| v.has(*by) && *i == at) {
                    out.push(*item);
                }
            }
        }
        out
    }

    /// The text of an entry, and the names that can't repeat in the place.
    fn write(&self, item: Item) -> (String, Vec<String>) {
        let Item { form, id, copy, .. } = item;
        let name = NAMES[item.name];
        // An entry of another name that only mentions this one.
        let other = format!("q{id}");
        match self.kind {
            Map(key) => {
                let mention = form % 6 == 0 && key == Key::Str;
                let key = if mention {
                    format!("\"{other}\"")
                } else {
                    write_key(key, item.name)
                };
                let text = format!("{key}: \"{name}\"");
                let constant = self.kind != Map(Key::Var);
                (text, constant.then_some(key).into_iter().collect())
            }
            Struct if item.name == BLANK => ("_ int".into(), vec![]),
            Struct => match form % 8 {
                0 => (format!("{other} {name}"), vec![other]),
                1 => (format!("{other}, {name} int"), vec![other, name.into()]),
                2 => (name.into(), vec![name.into()]),
                3 => (format!("*{name}"), vec![name.into()]),
                4 => (format!("*pkg.{name}"), vec![name.into()]),
                5 => (format!("{name}[int]"), vec![name.into()]),
                6 => (format!("{name} string `json:\"x\"`"), vec![name.into()]),
                _ => (format!("{name} int"), vec![name.into()]),
            },
            Import => match form % 6 {
                0 => (format!("\"x/{name}/p{copy}\""), vec![]),
                1 => (format!(". \"x/{name}/p{copy}\""), vec![]),
                2 => (format!("{other} \"x{id}/{name}\""), vec![other]),
                _ if item.name == BLANK => (format!("_ \"x{id}\""), vec![]),
                _ => (format!("{name} \"x{id}\""), vec![name.into()]),
            },
            Call | Method | Decorator | Class => match form % 6 {
                0 => (format!("**{name}"), vec![]),
                1 => (format!("{other}={name}"), vec![other]),
                _ => (format!("{name}={id}"), vec![name.into()]),
            },
            Def | AsyncDef | Lambda => match form % 6 {
                0 => (format!("{other}={name}"), vec![other]),
                1 => (format!("{name}={id}"), vec![name.into()]),
                2 if self.kind != Lambda => (format!("{name}: int"), vec![name.into()]),
                3 if self.kind != Lambda => (format!("{name}: int = {id}"), vec![name.into()]),
                _ => (name.into(), vec![name.into()]),
            },
        }
    }
}

fn write_key(key: Key, name: usize) -> String {
    match key {
        Key::Str => format!("\"{}\"", NAMES[name]),
        Key::Raw => format!("`{}`", NAMES[name]),
        Key::Int => format!("{name}"),
        Key::Float => format!("{name}.5"),
        Key::Rune => format!("'{}'", (b'a' + name as u8) as char),
        Key::Var => format!("v{name}"),
    }
}

/// Label and name to the highest count in one place.
type Repeats = BTreeMap<(&'static str, String), usize>;

#[derive(Clone, Debug)]
struct File {
    lang: Language,
    /// Keeps the definitions of two files apart.
    index: usize,
    places: Vec<Place>,
}

impl File {
    fn path(&self) -> String {
        let ext = if self.lang == Language::Go { "go" } else { "py" };
        format!("p/f{}.{ext}", self.index)
    }

    /// The places that share a scope have the same number.
    fn scope(&self, i: usize) -> usize {
        match self.places[i].kind {
            Import => usize::MAX,
            _ => i,
        }
    }

    /// The model: the names one place has twice.
    fn repeats(&self, v: Version) -> Repeats {
        let mut counts: BTreeMap<(usize, &'static str, String), usize> = BTreeMap::new();
        for (i, p) in self.places.iter().enumerate() {
            let mut names: Vec<String> = p
                .items(v)
                .into_iter()
                .flat_map(|item| p.write(item).1)
                .collect();
            for (by, name) in p.star.iter().chain(&p.kwargs) {
                if v.has(*by) {
                    names.push(NAMES[*name].into());
                }
            }
            for name in names {
                *counts
                    .entry((self.scope(i), p.kind.label(), name))
                    .or_default() += 1;
            }
        }
        let mut out = Repeats::new();
        for ((_, label, name), n) in counts.into_iter().filter(|(_, n)| *n > 1) {
            let most = out.entry((label, name)).or_default();
            *most = n.max(*most);
        }
        out
    }

    /// The model: what the check must report. A version that already repeats
    /// a name excuses that name in Go, and the whole file in Python.
    fn expected(&self) -> Repeats {
        let mut out = self.repeats(Merged);
        for v in [Base, Ours, Theirs] {
            let before = self.repeats(v);
            match self.lang {
                Language::Go => out.retain(|k, _| !before.contains_key(k)),
                _ if !before.is_empty() => out.clear(),
                _ => {}
            }
        }
        out
    }

    fn inputs_are_clean(&self) -> bool {
        [Base, Ours, Theirs]
            .into_iter()
            .all(|v| self.repeats(v).is_empty())
    }

    /// Make `change`, unless it leaves a repeat in base or a side.
    fn change(&mut self, keep_repeats: bool, change: impl FnOnce(&mut File)) {
        let before = self.clone();
        change(self);
        if !keep_repeats && !self.inputs_are_clean() {
            *self = before;
        }
    }

    fn children(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        (0..self.places.len()).filter(move |c| self.places[*c].parent == Some(i))
    }

    fn render(&self, v: Version) -> String {
        let roots = || (0..self.places.len()).filter(|i| self.places[*i].parent.is_none());
        if self.lang != Language::Go {
            return roots().map(|i| self.py_statement(v, i, "")).collect();
        }
        let is_import = |i: &usize| self.places[*i].kind == Import;
        let mut s = String::from("package p\n");
        for i in roots().filter(is_import) {
            let lines = self.places[i].items(v).into_iter();
            let lines = lines.map(|item| self.places[i].write(item).0);
            if self.places[i].alt {
                s.push('\n');
                s.extend(lines.map(|l| format!("import {l}\n")));
            } else {
                let lines: String = lines.map(|l| format!("\t{l}\n")).collect();
                s += &format!("\nimport (\n{lines})\n");
            }
        }
        for i in roots().filter(|i| !is_import(i)) {
            let name = format!("K{}x{i}", self.index);
            let body = self.go_body(v, i);
            s += &match self.places[i].kind {
                Struct => format!("\ntype {name} struct {{\n{body}}}\n"),
                _ if self.places[i].alt => {
                    let ty = self.go_type(i);
                    format!("\nvar {name} = []{ty}{{{{\n{body}}}}}\n")
                }
                _ => format!("\nvar {name} = {}{{\n{body}}}\n", self.go_type(i)),
            };
        }
        s
    }

    fn go_type(&self, i: usize) -> String {
        let key = match self.places[i].kind {
            Map(Key::Int) => "int",
            Map(Key::Float) => "float64",
            Map(Key::Rune) => "rune",
            _ => "string",
        };
        format!("map[{key}]any")
    }

    fn go_body(&self, v: Version, i: usize) -> String {
        let p = &self.places[i];
        let end = if p.kind == Struct { "\n" } else { ",\n" };
        let mut s: String = p
            .items(v)
            .into_iter()
            .map(|item| format!("\t{}{end}", p.write(item).0))
            .collect();
        for c in self.children(i) {
            let body = self.go_body(v, c);
            s += &match p.kind {
                Map(key) => {
                    let key = match key {
                        Key::Str | Key::Raw => format!("\"n{c}\""),
                        Key::Int => format!("{}", 100 + c),
                        Key::Float => format!("{}.5", 100 + c),
                        Key::Rune => format!("'{c}'"),
                        Key::Var => format!("n{c}"),
                    };
                    // Without its type, as in a map of maps. It parses, though
                    // Go wants the type inside `any`.
                    let ty = if self.places[c].alt {
                        String::new()
                    } else {
                        self.go_type(c)
                    };
                    format!("\t{key}: {ty}{{\n{body}\t}},\n")
                }
                _ => format!("\tN{c} struct {{\n{body}\t}}\n"),
            };
        }
        s
    }

    /// The arguments or parameters of place `i`, in an order Python accepts.
    fn py_entries(&self, v: Version, i: usize) -> String {
        let p = &self.places[i];
        let of = |extra: Option<(Version, usize)>| {
            extra
                .filter(|(by, _)| v.has(*by))
                .map_or("", |(_, name)| NAMES[name])
        };
        let mut out: Vec<String> = Vec::new();
        if p.kind.is_signature() {
            // Behind the star, a parameter with a default can come first.
            out.push("self".into());
            out.push(format!("*{}", of(p.star)));
        } else if p.alt {
            // A positional argument is no keyword.
            out.push("z".into());
        }
        out.extend(p.items(v).into_iter().map(|item| p.write(item).0));
        for c in self.children(i) {
            if matches!(self.places[c].kind, Call | Method | Lambda) {
                out.push(format!("n{c}={}", self.py_expression(v, c)));
            }
        }
        if p.kind.is_signature() {
            out.push(format!("k{i}")); // A bare star needs one behind it.
            if !of(p.kwargs).is_empty() {
                out.push(format!("**{}", of(p.kwargs)));
            }
        }
        out.join(",\n        ")
    }

    fn py_expression(&self, v: Version, i: usize) -> String {
        let entries = self.py_entries(v, i);
        match self.places[i].kind {
            Lambda => format!("(\n        lambda {entries}: 0\n    )"),
            Method => format!("o.m{i}(\n        {entries}\n    )"),
            _ => format!("g{i}(\n        {entries}\n    )"),
        }
    }

    fn py_statement(&self, v: Version, i: usize, indent: &str) -> String {
        let name = format!("k{}x{i}", self.index);
        let head = match self.places[i].kind {
            Call | Method | Lambda => {
                return format!("{indent}{name} = {}\n", self.py_expression(v, i));
            }
            Decorator => {
                let entries = self.py_entries(v, i);
                format!("{indent}@deco(\n        {entries}\n    )\n{indent}def {name}():\n")
            }
            kind => {
                let keyword = match kind {
                    Class => "class",
                    Def => "def",
                    _ => "async def",
                };
                let entries = self.py_entries(v, i);
                format!("{indent}{keyword} {name}(\n        {entries}\n    ):\n")
            }
        };
        let inner = format!("{indent}    ");
        let body: String = self
            .children(i)
            .filter(|c| matches!(self.places[*c].kind, Def | AsyncDef))
            .map(|c| self.py_statement(v, c, &inner))
            .collect();
        format!("{head}{body}{inner}pass\n")
    }

    fn versions(&self) -> [String; 4] {
        [Base, Ours, Theirs, Merged].map(|v| self.render(v))
    }

    /// Whether one of the two places is written somewhere inside the other.
    fn nested(&self, a: usize, b: usize) -> bool {
        let inside = |mut i: usize, outer: usize| {
            while let Some(parent) = self.places[i].parent {
                if parent == outer {
                    return true;
                }
                i = parent;
            }
            false
        };
        inside(a, b) || inside(b, a)
    }

    /// How a file without a finding comes close to one.
    fn near_misses(&self) -> BTreeSet<Near> {
        let mut out = BTreeSet::new();
        if !self.expected().is_empty() {
            return out;
        }
        if !self.repeats(Merged).is_empty() {
            return BTreeSet::from([Near::OldRepeat]);
        }
        let brought = |side: Version| {
            let places = self.places.iter().enumerate();
            places.flat_map(move |(i, p)| {
                let by_side = p.added.iter().filter(move |(by, _, _)| *by == side);
                by_side.map(move |(_, _, item)| (i, *item))
            })
        };
        for (i, a) in brought(Ours) {
            for (j, b) in brought(Theirs).filter(|(_, b)| b.name == a.name) {
                let names = |i: usize, item: Item| self.places[i].write(item).1;
                if self.scope(i) == self.scope(j) {
                    out.insert(Near::SamePlace);
                } else if self.places[i].kind.label() == self.places[j].kind.label()
                    && names(i, a).iter().any(|n| names(j, b).contains(n))
                {
                    out.insert(if self.nested(i, j) {
                        Near::Nested
                    } else {
                        Near::TwoPlaces
                    });
                }
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Near {
    /// Both sides brought one name to two places, neither inside the other.
    TwoPlaces,
    /// The same, one place inside the other.
    Nested,
    /// Both sides brought it to one place, where one only mentions it or it
    /// can repeat (`_`, `**z`).
    SamePlace,
    /// Base or a side already has the repeat.
    OldRepeat,
}

/// Every number is taken modulo what it picks from.
#[derive(Clone, Debug)]
enum Op {
    Add {
        place: usize,
        gap: usize,
        name: usize,
        form: usize,
    },
    Remove {
        place: usize,
        at: usize,
    },
    Move {
        place: usize,
        at: usize,
        to: usize,
        gap: usize,
    },
}

fn apply(file: &mut File, side: Version, op: &Op, copy: usize) {
    let count = file.places.len();
    let add = |file: &mut File, to: usize, gap: usize, item: Item| {
        let p = &mut file.places[to % count];
        let even = p.ours_even == (side == Ours);
        let gaps: Vec<usize> = (0..=p.base.len())
            .filter(|g| (g % 2 == 0) == even)
            .collect();
        if gaps.is_empty() {
            return false;
        }
        p.added.push((side, gaps[gap % gaps.len()], item));
        true
    };
    match *op {
        Op::Add {
            place,
            gap,
            name,
            form,
        } => {
            let item = Item {
                name,
                form,
                id: copy,
                copy,
            };
            add(file, place, gap, item);
        }
        Op::Remove { place, at } | Op::Move { place, at, .. } => {
            let p = &file.places[place % count];
            if p.base.is_empty() {
                return;
            }
            let at = at % p.base.len();
            if p.removed.contains(&(side, at)) {
                return;
            }
            let item = Item { copy, ..p.base[at] };
            let gone = match *op {
                Op::Move { to, gap, .. } => add(file, to, gap, item),
                _ => true,
            };
            if gone {
                file.places[place % count].removed.push((side, at));
            }
        }
    }
}

#[derive(Clone, Debug)]
struct RawPlace {
    kind: usize,
    /// Of the same kind as the file's first place, so names can meet.
    like_first: bool,
    parent: Option<usize>,
    /// Name and form.
    items: Vec<(usize, usize)>,
    ours_even: bool,
    alt: bool,
    star: Option<(Version, usize)>,
    kwargs: Option<(Version, usize)>,
}

fn raw_places() -> impl Strategy<Value = RawPlace> {
    let extra = || {
        let by = prop::sample::select(vec![Base, Ours, Theirs]);
        prop::option::weighted(0.25, (by, 0..NAMES.len()))
    };
    (
        0usize..84, // A multiple of both languages' kind counts.
        any::<bool>(),
        prop::option::of(any::<usize>()),
        prop::collection::vec((0..NAMES.len(), 0usize..24), 1..5),
        any::<bool>(),
        any::<bool>(),
        extra(),
        extra(),
    )
        .prop_map(
            |(kind, like_first, parent, items, ours_even, alt, star, kwargs)| RawPlace {
                kind,
                like_first,
                parent,
                items,
                ours_even,
                alt,
                star,
                kwargs,
            },
        )
}

fn ops() -> impl Strategy<Value = Op> {
    let n = any::<usize>;
    // `_` more often: whether it can repeat depends on the place.
    let name = prop_oneof![2 => 0..NAMES.len(), 1 => Just(BLANK)];
    prop_oneof![
        4 => (n(), n(), name, 0usize..24)
            .prop_map(|(place, gap, name, form)| Op::Add { place, gap, name, form }),
        1 => (n(), n()).prop_map(|(place, at)| Op::Remove { place, at }),
        2 => (n(), n(), n(), n())
            .prop_map(|(place, at, to, gap)| Op::Move { place, at, to, gap }),
    ]
}

fn files() -> impl Strategy<Value = File> {
    (
        any::<bool>(),
        prop::collection::vec(raw_places(), 1..4),
        prop::collection::vec(ops(), 1..5),
        prop::collection::vec(ops(), 1..5),
        prop::bool::weighted(0.15),
    )
        .prop_map(|(go, raw, ours, theirs, keep_repeats)| {
            let mut file = File {
                lang: if go { Language::Go } else { Language::Python },
                index: 0,
                places: Vec::new(),
            };
            let mut next = 0;
            let mut fresh = || {
                next += 1;
                next
            };
            for r in &raw {
                let kind = if r.like_first && !file.places.is_empty() {
                    file.places[0].kind
                } else if go {
                    GO_KINDS[r.kind % GO_KINDS.len()]
                } else {
                    PY_KINDS[r.kind % PY_KINDS.len()]
                };
                let parents: Vec<usize> = (0..file.places.len())
                    .filter(|p| kind.nests_in(file.places[*p].kind))
                    .collect();
                let i = file.places.len();
                file.places.push(Place {
                    kind,
                    parent: r
                        .parent
                        .filter(|_| !parents.is_empty())
                        .map(|p| parents[p % parents.len()]),
                    base: Vec::new(),
                    added: Vec::new(),
                    removed: Vec::new(),
                    ours_even: r.ours_even,
                    alt: r.alt,
                    star: None,
                    kwargs: None,
                });
                if kind.is_signature() {
                    file.change(keep_repeats, |f| f.places[i].star = r.star);
                    file.change(keep_repeats, |f| f.places[i].kwargs = r.kwargs);
                }
                for &(name, form) in &r.items {
                    let id = fresh();
                    let item = Item {
                        name,
                        form,
                        id,
                        copy: id,
                    };
                    file.change(keep_repeats, |f| f.places[i].base.push(item));
                }
            }
            for (side, ops) in SIDES.into_iter().zip([&ours, &theirs]) {
                for op in ops {
                    let copy = fresh();
                    file.change(keep_repeats, |f| apply(f, side, op, copy));
                }
            }
            file
        })
}

/// The files of one merge.
fn cases() -> impl Strategy<Value = Vec<File>> {
    prop::collection::vec(files(), 1..3).prop_map(|mut files| {
        for (index, f) in files.iter_mut().enumerate() {
            f.index = index;
        }
        files
    })
}

fn duplicates(mut found: Vec<Finding>) -> Vec<Finding> {
    found.retain(|f| f.kind == FindingKind::DuplicateDefinition);
    found
}

/// The findings of one merge; `order` picks base, ours, theirs and merged.
fn check_files(files: &[(String, [String; 4])], order: [usize; 4]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|(path, texts)| {
            let [base, ours, theirs, merged] = order.map(|v| texts[v].as_str());
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    duplicates(check_merge(&versions))
}

fn texts(files: &[File]) -> Vec<(String, [String; 4])> {
    files.iter().map(|f| (f.path(), f.versions())).collect()
}

/// Whether `found` has exactly one finding for each of `expected`.
fn matches(found: &[&Finding], expected: &Repeats) -> bool {
    found.len() == expected.len()
        && expected.iter().all(|((label, name), n)| {
            let text = format!("the {label} `{name}` {n} times");
            let one = |f: &&&Finding| f.symbol == *name && f.message.contains(&text);
            found.iter().filter(one).count() == 1
        })
}

fn context(files: &[(String, [String; 4])]) -> String {
    let mut s = String::new();
    for (path, versions) in files {
        for (label, text) in ["base", "ours", "theirs", "merged"].iter().zip(versions) {
            s += &format!("--- {path} {label}\n{text}");
        }
    }
    s
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn repeats_the_merge_made_are_reported_once_and_others_never(files in cases()) {
        let texts = texts(&files);
        for (f, (_, versions)) in files.iter().zip(&texts) {
            // A text that doesn't parse is never checked.
            for text in versions {
                let parsed = parse_entities(f.lang, text);
                prop_assert!(parsed.is_ok(), "{:?}\n{}", parsed, text);
            }
        }
        let found = check_files(&texts, [0, 1, 2, 3]);
        for (f, (path, [base, ours, theirs, merged])) in files.iter().zip(&texts) {
            let expected = f.expected();
            let here: Vec<&Finding> = found
                .iter()
                .filter(|o| o.path.as_deref() == Some(path))
                .collect();
            prop_assert!(
                matches(&here, &expected),
                "expected {:?}\n{:#?}\n{}", expected, here, context(&texts)
            );
            // One file alone gives the same.
            let alone = duplicates(check(f.lang, base, ours, theirs, merged));
            prop_assert!(
                matches(&alone.iter().collect::<Vec<_>>(), &expected),
                "expected {:?}\n{:#?}\n{}", expected, alone, context(&texts)
            );
        }
        let paths: BTreeSet<_> = texts.iter().map(|(path, _)| Some(path.as_str())).collect();
        prop_assert!(found.iter().all(|f| paths.contains(&f.path.as_deref())), "{:#?}", found);
        let swapped = check_files(&texts, [0, 2, 1, 3]);
        prop_assert_eq!(&found, &swapped, "{}", context(&texts));
    }

    #[test]
    fn a_one_sided_merge_has_no_finding(files in cases()) {
        let texts = texts(&files);
        // Each side alone, and the merged text as the only change.
        for changed in [1, 2, 3] {
            for order in [[0, changed, 0, changed], [0, 0, changed, changed]] {
                let found = check_files(&texts, order);
                prop_assert!(found.is_empty(), "{:?} {:#?}\n{}", order, found, context(&texts));
            }
        }
    }
}

#[test]
fn generator_reaches_the_check() {
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    const CASES: usize = 2048;
    let (mut broken, mut near, mut several) = (0, 0, 0);
    // Files with a finding, by the kind of the place that has the repeat.
    let mut kinds: BTreeMap<Kind, usize> = BTreeMap::new();
    // By language: a repeat in a nested place, one that a move made, and one
    // beside another name that a version already repeats.
    let mut nested = [0; 2];
    let mut moved = [0; 2];
    let mut beside_old = [0; 2];
    let mut two_blocks = 0;
    // Go structs that both sides gave a `_` field.
    let mut blank_fields = 0;
    let mut nears: BTreeMap<(bool, Near), usize> = BTreeMap::new();
    for _ in 0..CASES {
        let files = strategy.new_tree(&mut runner).unwrap().current();
        let is_broken = files.iter().any(|f| !f.expected().is_empty());
        broken += usize::from(is_broken);
        near += usize::from(!is_broken && files.iter().any(|f| !f.near_misses().is_empty()));
        several += usize::from(files.len() > 1);
        for f in &files {
            let go = f.lang == Language::Go;
            let both_blank = |p: &Place| {
                let has = |side| {
                    let mut added = p.added.iter();
                    added.any(|(by, _, item)| *by == side && item.name == BLANK)
                };
                p.kind == Struct && has(Ours) && has(Theirs)
            };
            blank_fields += usize::from(f.places.iter().any(both_blank));
            for miss in f.near_misses() {
                *nears.entry((go, miss)).or_default() += 1;
            }
            let expected = f.expected();
            if expected.is_empty() {
                continue;
            }
            beside_old[usize::from(go)] += usize::from(!f.inputs_are_clean());
            let mut in_nested = false;
            let mut by_move = false;
            let mut import_blocks = BTreeSet::new();
            let mut file_kinds = BTreeSet::new();
            for (i, p) in f.places.iter().enumerate() {
                // The entries of a repeated name that are new in this place.
                let brought = p.added.iter().filter(|(_, _, item)| {
                    let names = p.write(*item).1;
                    names
                        .into_iter()
                        .any(|n| expected.contains_key(&(p.kind.label(), n)))
                });
                for (_, _, item) in brought {
                    if p.kind == Import {
                        import_blocks.insert(i);
                    }
                    by_move |= item.id != item.copy;
                }
                // This place alone has the repeat.
                let mut alone = f.clone();
                for (j, other) in alone.places.iter_mut().enumerate() {
                    if j != i && f.scope(j) != f.scope(i) {
                        other.base.clear();
                        other.added.clear();
                        other.star = None;
                        other.kwargs = None;
                    }
                }
                if alone.repeats(Merged).keys().any(|k| expected.contains_key(k)) {
                    file_kinds.insert(p.kind);
                    in_nested |= p.parent.is_some();
                }
            }
            for kind in file_kinds {
                *kinds.entry(kind).or_default() += 1;
            }
            nested[usize::from(go)] += usize::from(in_nested);
            moved[usize::from(go)] += usize::from(by_move);
            two_blocks += usize::from(import_blocks.len() > 1);
        }
    }
    eprintln!(
        "of {CASES}: broken {broken}, near misses {near}, several files {several}, \
         kinds {kinds:?}, Python and Go: nested {nested:?}, moved {moved:?}, \
         beside an old repeat {beside_old:?}, two import blocks {two_blocks}, \
         blank fields {blank_fields}, \
         near misses by Go {nears:?}"
    );
    assert!(broken * 10 >= CASES && near * 10 >= CASES && several * 10 >= CASES);
    for kind in GO_KINDS.into_iter().chain(PY_KINDS) {
        let n = kinds.get(&kind).copied().unwrap_or(0);
        // A variable can be a key twice.
        assert!((n >= 5) == (kind != Map(Key::Var)), "{kind:?}: {n}");
    }
    assert!(nested.iter().chain(&moved).all(|n| *n >= 10));
    // An old repeat excuses the whole file in Python.
    assert!(beside_old[0] == 0 && beside_old[1] >= 3);
    assert!(two_blocks >= 3 && blank_fields >= 10);
    for go in [false, true] {
        for miss in [
            Near::TwoPlaces,
            Near::Nested,
            Near::SamePlace,
            Near::OldRepeat,
        ] {
            let n = nears.get(&(go, miss)).copied().unwrap_or(0);
            assert!(n >= 10, "{miss:?} in Go {go}: {n}");
        }
    }
}
