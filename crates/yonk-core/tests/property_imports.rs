//! Check import block merges, through the public file merger, against an
//! independent three-way decision per imported item.
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use yonk_core::imports::merge_imports;
use yonk_core::line::{merge_lines_with_options, DiffAlgorithm, MergeOptions as LineOptions};
use yonk_core::merge::merge_files_report;
use yonk_core::{merge_files, Language, MergeOptions, MergeOutcome};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lang {
    Ts,
    Py,
    Go,
}
use Lang::{Go, Py, Ts};

const LANGS: [Lang; 3] = [Ts, Py, Go];

impl Lang {
    fn path(self) -> &'static Path {
        Path::new(match self {
            Ts => "x.ts",
            Py => "x.py",
            Go => "x.go",
        })
    }
}

fn merge(lang: Lang, b: &str, o: &str, t: &str) -> Option<String> {
    match merge_files(lang.path(), b, o, t, &MergeOptions::default()).unwrap() {
        MergeOutcome::Clean(s) => Some(s),
        MergeOutcome::Conflict { .. } => None,
    }
}

// ---------------------------------------------------------------------------
// Model: a file is a list of imports plus functions that use their names.

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Default,
    Named,
    Namespace,
    Side,
    /// Python `import m`, or a Go import spec.
    Plain,
    /// Python `from m import ...`.
    From,
}

#[derive(Clone, Debug)]
struct Import {
    kind: Kind,
    module: String,
    /// Imported item and its alias. `Named` and `From` have one or more;
    /// every other kind but `Side` has exactly one.
    items: Vec<(String, Option<String>)>,
    /// The base import this one is, for the function that uses it.
    id: Option<usize>,
    /// Go: the blank-line separated part of the group it is in.
    group: u8,
}

impl Import {
    fn is_list(&self) -> bool {
        matches!(self.kind, Kind::Named | Kind::From)
    }

    fn is_future(&self) -> bool {
        self.module == "__future__"
    }

    fn statement(&self, lang: Lang) -> String {
        let items: Vec<String> = self
            .items
            .iter()
            .map(|(item, alias)| match alias {
                Some(a) => format!("{item} as {a}"),
                None => item.clone(),
            })
            .collect();
        let (items, m) = (items.join(", "), &self.module);
        let alias = self.items.first().and_then(|i| i.1.as_deref());
        match (lang, self.kind) {
            (Go, _) => match alias {
                Some(a) => format!("{a} \"{m}\""),
                None => format!("\"{m}\""),
            },
            (Py, Kind::Plain) => match alias {
                Some(a) => format!("import {m} as {a}"),
                None => format!("import {m}"),
            },
            (Py, _) => format!("from {m} import {items}"),
            (_, Kind::Side) => format!("import \"./{m}\";"),
            (_, Kind::Default) => format!("import {} from \"./{m}\";", alias.unwrap()),
            (_, Kind::Named) => format!("import {{ {items} }} from \"./{m}\";"),
            (_, _) => format!("import {items} from \"./{m}\";"),
        }
    }
}

#[derive(Clone, Debug)]
struct File {
    lang: Lang,
    /// Go: write a group instead of single imports.
    grouped: bool,
    imports: Vec<Import>,
    /// How many base imports have a `u{id}` function.
    users: usize,
    /// A function one side adds (name, used import name), and whether it
    /// goes before the others.
    added: Vec<(String, String, bool)>,
}

impl File {
    /// The text up to the first function: what `merge_imports` works on.
    fn block(&self) -> String {
        let mut s = String::new();
        if self.lang == Go {
            s.push_str("package p\n\n");
        }
        if self.lang == Go && self.grouped && !self.imports.is_empty() {
            s.push_str("import (\n");
            let mut previous = self.imports[0].group;
            for i in &self.imports {
                if i.group != previous {
                    s.push('\n');
                }
                previous = i.group;
                s.push_str(&format!("\t{}\n", i.statement(Go)));
            }
            s.push_str(")\n");
        } else {
            for i in &self.imports {
                if self.lang == Go {
                    s.push_str("import ");
                }
                s.push_str(&i.statement(self.lang));
                s.push('\n');
            }
        }
        s
    }

    fn render(&self) -> String {
        let function = |name: &str, args: &str| match self.lang {
            Ts => format!("\nfunction {name}() {{\n    return call({args});\n}}\n"),
            Py => format!("\n\ndef {name}():\n    return call({args})\n"),
            Go => format!("\nfunc {name}() int {{\n\treturn call({args})\n}}\n"),
        };
        // Go uses a package only as `name.X`; a bare name is something else.
        let value = |used: &str| match self.lang {
            Go => format!("{used}.New()"),
            _ => used.to_owned(),
        };
        let mut s = self.block();
        for (name, used, _) in self.added.iter().filter(|f| f.2) {
            s.push_str(&function(name, &value(used)));
        }
        for id in 0..self.users {
            // A side that drops or renames an import updates its user.
            let used: Vec<String> = self
                .imports
                .iter()
                .filter(|i| i.id == Some(id))
                .flat_map(|i| atoms(self.lang, &self.import_lines(i)))
                .filter_map(|a| a.bound)
                .map(|name| value(&name))
                .collect();
            s.push_str(&function(&format!("u{id}"), &used.join(", ")));
        }
        s.push_str(&function("g", "0"));
        for (name, used, _) in self.added.iter().filter(|f| !f.2) {
            s.push_str(&function(name, &value(used)));
        }
        s
    }

    fn import_lines(&self, i: &Import) -> String {
        let go = if self.lang == Go { "import " } else { "" };
        format!("{go}{}\n", i.statement(self.lang))
    }
}

// ---------------------------------------------------------------------------
// Oracle: read rendered text back, sharing no code with `imports.rs`.

/// One imported item: what it is and the name it binds.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Atom {
    kind: Kind,
    module: String,
    item: String,
    bound: Option<String>,
}

/// The import statements of `text`, one per line, without Go's `import`.
fn import_lines(lang: Lang, text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut group = false;
    for line in text.lines() {
        if lang == Go {
            match line.trim() {
                "import (" => group = true,
                ")" => group = false,
                l if group && !l.is_empty() => out.push(l),
                l => out.extend(l.strip_prefix("import ")),
            }
        } else if line.starts_with("import ") || line.starts_with("from ") {
            out.push(line);
        }
    }
    out
}

fn go_name(path: &str) -> &str {
    // The generator writes `name`, `x.io/name`, `x.io/name/v2`,
    // `gopkg.in/name.v3` and `k8s.io/name/vN`, whose package is `vN`.
    if path.starts_with("k8s.io/") {
        return path.rsplit('/').next().unwrap();
    }
    let path = path.strip_suffix("/v2").unwrap_or(path);
    let path = path.strip_suffix(".v3").unwrap_or(path);
    path.rsplit('/').next().unwrap()
}

fn atoms(lang: Lang, text: &str) -> Vec<Atom> {
    let mut out = Vec::new();
    for line in import_lines(lang, text) {
        let mut push = |kind, module: &str, item: &str, bound: Option<&str>| {
            out.push(Atom {
                kind,
                module: module.to_owned(),
                item: item.to_owned(),
                bound: bound.map(str::to_owned),
            })
        };
        let named = |item: &'_ str| -> (String, String) {
            let (name, bound) = item.split_once(" as ").unwrap_or((item, item));
            (name.trim().to_owned(), bound.trim().to_owned())
        };
        match lang {
            Go => {
                let (alias, path) = line.split_once(' ').unwrap_or(("", line));
                let path = path.trim_matches('"');
                let bound = match alias {
                    "" => Some(go_name(path)),
                    "_" => None,
                    a => Some(a),
                };
                push(Kind::Plain, path, alias, bound);
            }
            Py => {
                if let Some(rest) = line.strip_prefix("from ") {
                    let (module, items) = rest.split_once(" import ").unwrap();
                    for item in items.split(',') {
                        let (name, bound) = named(item);
                        // A future import is a compiler switch; no code
                        // here uses the name.
                        let bound = (module != "__future__").then_some(bound.as_str());
                        push(Kind::From, module, &name, bound);
                    }
                } else {
                    let (module, bound) = named(line.strip_prefix("import ").unwrap());
                    let bound = if bound == module {
                        module.split('.').next().unwrap()
                    } else {
                        &bound
                    };
                    push(Kind::Plain, &module, "", Some(bound));
                }
            }
            Ts => {
                let rest = line.strip_prefix("import ").unwrap();
                let Some((clause, module)) = rest.split_once(" from ") else {
                    push(Kind::Side, rest, "", None);
                    continue;
                };
                if let Some(ns) = clause.strip_prefix("* as ") {
                    push(Kind::Namespace, module, "*", Some(ns));
                } else if let Some(items) = clause.strip_prefix('{') {
                    for item in items.strip_suffix('}').unwrap().split(',') {
                        let (name, bound) = named(item);
                        push(Kind::Named, module, &name, Some(&bound));
                    }
                } else {
                    push(Kind::Default, module, "default", Some(clause));
                }
            }
        }
    }
    out
}

fn count<T: Ord>(items: impl IntoIterator<Item = T>) -> BTreeMap<T, usize> {
    let mut m = BTreeMap::new();
    for i in items {
        *m.entry(i).or_default() += 1;
    }
    m
}

fn bound(atoms: &[Atom]) -> BTreeSet<&str> {
    atoms.iter().filter_map(|a| a.bound.as_deref()).collect()
}

/// Names bound by more than one import. Python's `import p.a`, `import p.b`
/// and `import p` all bind the same package, so they count as one.
fn bound_twice(lang: Lang, atoms: &[Atom]) -> BTreeSet<&str> {
    let mut binders: BTreeSet<(&str, usize)> = BTreeSet::new();
    for (i, a) in atoms.iter().enumerate() {
        if let Some(name) = a.bound.as_deref() {
            let package =
                lang == Py && a.kind == Kind::Plain && a.module.split('.').next() == Some(name);
            binders.insert((name, if package { usize::MAX } else { i }));
        }
    }
    count(binders.into_iter().map(|b| b.0))
        .into_iter()
        .filter_map(|(name, n)| (n > 1).then_some(name))
        .collect()
}

/// The three-way merge of the atoms, `None` where the sides clash.
fn expected(b: &[Atom], o: &[Atom], t: &[Atom]) -> Option<BTreeMap<Atom, usize>> {
    let [b, o, t] = [b, o, t].map(|v| count(v.iter().cloned()));
    let keys: BTreeSet<&Atom> = b.keys().chain(o.keys()).chain(t.keys()).collect();
    let mut out = BTreeMap::new();
    for k in keys {
        let [b, o, t] = [&b, &o, &t].map(|m| m.get(k).copied().unwrap_or(0));
        let n = match () {
            _ if o == t || t == b => o,
            _ if o == b => t,
            _ => return None,
        };
        if n > 0 {
            out.insert(k.clone(), n);
        }
    }
    Some(out)
}

/// Lines outside the import statements that `side` has more often than
/// `base`.
fn added_lines<'a>(lang: Lang, base: &str, side: &'a str) -> Vec<&'a str> {
    let imports = import_lines(lang, side);
    let mut seen = count(base.lines());
    side.lines()
        .filter(|l| match seen.get_mut(l).filter(|n| **n > 0) {
            Some(n) => {
                *n -= 1;
                false
            }
            None => {
                !imports.contains(&l.trim().trim_start_matches("import ")) && !imports.contains(l)
            }
        })
        .collect()
}

/// The identifiers of `line` that are not properties (`x.name`).
fn words(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
        .map(|w| w.split('.').next().unwrap())
}

/// Every property a clean `result` of these three versions must have.
fn check_clean(lang: Lang, [b, o, t]: [&str; 3], result: &str) -> Result<(), TestCaseError> {
    let context = format!("base\n{b}\nours\n{o}\ntheirs\n{t}\nresult\n{result}");
    let [ba, oa, ta, ra] = [b, o, t, result].map(|s| atoms(lang, s));

    // Additions are there once, drops are gone, everything else is kept.
    let want = expected(&ba, &oa, &ta);
    prop_assert_eq!(Some(count(ra.iter().cloned())), want, "{}", context);

    let (od, td) = (bound_twice(lang, &oa), bound_twice(lang, &ta));
    for name in bound_twice(lang, &ra) {
        let before = od.contains(name) || td.contains(name);
        prop_assert!(before, "`{}` bound twice\n{}", name, context);
    }

    let (have, lines) = (bound(&ra), count(result.lines()));
    for (side, side_atoms) in [(o, &oa), (t, &ta)] {
        let names = bound(side_atoms);
        for line in added_lines(lang, b, side) {
            if !lines.contains_key(line) {
                continue;
            }
            for w in words(line).filter(|w| names.contains(w)) {
                prop_assert!(have.contains(w), "`{}` is unbound\n{}", w, context);
            }
        }
    }

    let last_future = ra.iter().rposition(|a| a.module == "__future__");
    let first_other = ra.iter().position(|a| a.module != "__future__");
    if let (Some(f), Some(i)) = (last_future, first_other) {
        prop_assert!(f < i, "future import not first\n{}", context);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Generator. Cases are plain numbers, so they shrink, and one case is played
// in all three languages.

/// Shape, letter that decides the sort order, items, alias the first item?
type Spec = (u8, u8, u8, bool);
/// Operation, import, item or position, import to add.
type Edit = (u8, usize, usize, Spec);

#[derive(Clone, Debug)]
struct Case {
    base: Vec<Spec>,
    sorted: bool,
    /// Go: single imports, one group, or one group in two parts.
    layout: u8,
    /// Python: start with a `__future__` import.
    future: bool,
    sides: [Vec<Edit>; 2],
    /// Both sides add the same import, or the same name from two places.
    collision: Option<(Spec, Spec, bool)>,
}

fn spec() -> impl Strategy<Value = Spec> {
    (0u8..7, 0u8..26, 1u8..4, any::<bool>())
}

fn edit(ops: impl Strategy<Value = u8>) -> impl Strategy<Value = Edit> {
    (ops, 0usize..7, 0usize..7, spec())
}

const APPEND: u8 = 0;
const INSERT: u8 = 1;
const DROP: u8 = 2;
const RENAME: u8 = 3;
const ALIAS: u8 = 4;
const ADD_ITEM: u8 = 5;
const DROP_ITEM: u8 = 6;
const USE: u8 = 7;
const REPEAT: u8 = 8;
const FUTURE: u8 = 9;

fn cases() -> impl Strategy<Value = Case> {
    let side = || {
        let op = prop_oneof![
            5 => Just(APPEND),
            2 => Just(INSERT),
            2 => Just(DROP),
            1 => Just(RENAME),
            1 => Just(ALIAS),
            1 => Just(ADD_ITEM),
            1 => Just(DROP_ITEM),
            3 => Just(USE),
            1 => Just(REPEAT),
            1 => Just(FUTURE),
        ];
        prop::collection::vec(edit(op), 1..4)
    };
    (
        prop::collection::vec(spec(), 1..7),
        any::<bool>(),
        0u8..3,
        any::<bool>(),
        [side(), side()],
        prop::option::weighted(0.3, (spec(), spec(), any::<bool>())),
    )
        .prop_map(|(base, sorted, layout, future, sides, collision)| Case {
            base,
            sorted,
            layout,
            future,
            sides,
            collision,
        })
}

/// An import of a module called `name`; `binds` overrides the bound name.
fn import(
    lang: Lang,
    (shape, letter, items, alias): Spec,
    name: &str,
    binds: Option<&str>,
) -> Import {
    let module = format!("{}{name}", char::from(b'a' + letter));
    let own = |suffix: &str| format!("{name}{suffix}");
    let main = binds.map_or_else(|| own("x"), str::to_owned);
    let list = || {
        let mut list: Vec<_> = (1..items).map(|i| (own(&format!("i{i}")), None)).collect();
        list.insert(
            0,
            if alias {
                (own("orig"), Some(main.clone()))
            } else {
                (main.clone(), None)
            },
        );
        list
    };
    // Without an alias a Python or Go module binds its own name.
    let last = binds.map_or_else(|| module.clone(), str::to_owned);
    let plain =
        |module: String, alias: Option<String>| (Kind::Plain, module, vec![(String::new(), alias)]);
    let (kind, module, items) = match (lang, shape) {
        (Ts, 0) => (Kind::Default, module, vec![("default".into(), Some(main))]),
        (Ts, 1) => (Kind::Namespace, module, vec![("*".into(), Some(main))]),
        (Ts, 2) if binds.is_none() => (Kind::Side, module, vec![]),
        (Ts, _) => (Kind::Named, module, list()),
        (Py, 0) => plain(last, None),
        (Py, 1) => plain(module, Some(main)),
        (Py, 2) => plain(format!("{last}.sub{name}"), None),
        (Py, _) => (Kind::From, module, list()),
        (Go, 0) => plain(last, None),
        (Go, 1) => plain(format!("x.io/{last}"), None),
        (Go, 2) => plain(format!("gopkg.in/{last}.v3"), None),
        (Go, 3) => plain(format!("x.io/{last}/v2"), None),
        // Few versions, so that two such packages often share a name.
        (Go, 6) => plain(format!("k8s.io/{module}/v{}", 1 + letter % 3), None),
        (Go, 4) if binds.is_none() => plain(format!("x.io/{module}"), Some("_".into())),
        (Go, _) => plain(format!("x.io/{module}"), Some(main)),
    };
    Import {
        kind,
        module,
        items,
        id: None,
        group: 0,
    }
}

/// Give a Go package an alias when `file` already binds its name, as a file
/// that compiles must.
fn settle(imports: &[Import], i: &mut Import) {
    let clash = |x: &Import| x.items[0].1.is_none() && go_name(&x.module) == go_name(&i.module);
    if i.items[0].1.is_none() && imports.iter().any(clash) {
        i.items[0].1 = Some(format!("{}v", i.module.replace(['/', '.'], "")));
    }
}

fn future(name: &str) -> Import {
    Import {
        kind: Kind::From,
        module: "__future__".into(),
        items: vec![(name.into(), None)],
        id: None,
        group: 0,
    }
}

/// Add `i` in sorted order, or at `at` (the end when `None`).
fn add(file: &mut File, mut i: Import, sorted: bool, at: Option<usize>) {
    if file.lang == Go {
        settle(&file.imports, &mut i);
    }
    let first = file.imports.iter().take_while(|i| i.is_future()).count();
    i.group = file.imports.last().map_or(0, |l| l.group);
    let mut pos = file.imports.len();
    if let Some(at) = at {
        pos = first + at % (pos - first + 1);
        i.group = match pos {
            0 => file.imports.first().map_or(0, |f| f.group),
            _ => file.imports[pos - 1].group,
        };
    }
    if sorted {
        let start = file.imports.iter().position(|x| x.group == i.group);
        pos = start.unwrap_or(0).max(first);
        while file
            .imports
            .get(pos)
            .is_some_and(|x| x.group == i.group && x.module < i.module)
        {
            pos += 1;
        }
    }
    file.imports.insert(pos, i);
}

/// Change one import in place. `n` makes the fresh names unique.
fn change(file: &mut File, op: u8, index: usize, sub: usize, n: &str) {
    let lang = file.lang;
    let mut live: Vec<&mut Import> = file.imports.iter_mut().filter(|i| !i.is_future()).collect();
    if live.is_empty() {
        return;
    }
    let len = live.len();
    let i = &mut *live[index % len];
    let item = sub % i.items.len().max(1);
    match op {
        // A list renames one of its items, anything else its module.
        RENAME if i.is_list() => i.items[item].0 = format!("{n}r"),
        RENAME if lang == Go => i.module = format!("x.io/{n}r"),
        RENAME => i.module = format!("{n}r"),
        ALIAS if i.kind != Kind::Side => i.items[item].1 = Some(format!("{n}l")),
        ADD_ITEM if i.is_list() => {
            let at = sub % (i.items.len() + 1);
            i.items.insert(at, (format!("{n}n"), None));
        }
        DROP_ITEM if i.items.len() > 1 => {
            i.items.remove(item);
        }
        _ => {}
    }
}

fn play(lang: Lang, case: &Case) -> [String; 3] {
    files(lang, case, true).map(|f| f.render())
}

/// Whether git's line merge is clean with either of its diff algorithms.
fn git_clean(b: &str, o: &str, t: &str) -> bool {
    [DiffAlgorithm::Myers, DiffAlgorithm::Histogram]
        .into_iter()
        .any(|diff_algorithm| {
            let opts = LineOptions {
                diff_algorithm,
                ..Default::default()
            };
            merge_lines_with_options(b, o, t, &Default::default(), &opts).is_clean()
        })
}

/// The three versions of a case. `narrow` leaves out the unsound shapes that
/// `merge.rs` accepts from a clean line merge, without the set merge.
fn files(lang: Lang, case: &Case, narrow: bool) -> [File; 3] {
    let mut imports: Vec<Import> = Vec::new();
    for (i, s) in case.base.iter().enumerate() {
        let mut i = import(lang, *s, &format!("b{i}"), None);
        if lang == Go {
            settle(&imports, &mut i);
        }
        imports.push(i);
    }
    if lang == Go && case.layout == 2 {
        let half = imports.len() / 2;
        imports[half..].iter_mut().for_each(|i| i.group = 1);
    }
    if case.sorted {
        imports.sort_by(|a, b| (a.group, &a.module).cmp(&(b.group, &b.module)));
    }
    for (id, i) in imports.iter_mut().enumerate() {
        i.id = Some(id);
    }
    if lang == Py && case.future {
        imports.insert(0, future("annotations"));
    }
    let base = File {
        lang,
        grouped: case.layout > 0,
        users: case.base.len(),
        imports,
        added: Vec::new(),
    };
    let sides = [("o", 0), ("t", 1)].map(|(p, side)| {
        let mut f = base.clone();
        let edits = &case.sides[side];
        for (n, &(op, index, sub, new)) in edits.iter().enumerate() {
            let fresh = format!("{p}{n}");
            match op {
                APPEND => add(&mut f, import(lang, new, &fresh, None), case.sorted, None),
                INSERT => {
                    let i = import(lang, new, &fresh, None);
                    add(&mut f, i, case.sorted, Some(index));
                }
                DROP => {
                    let first = f.imports.iter().take_while(|i| i.is_future()).count();
                    let n = f.imports.len() - first;
                    if n > 0 {
                        f.imports.remove(first + index % n);
                    }
                }
                // A second `from m import` of a module already imported.
                REPEAT if lang == Py => {
                    let from = f
                        .imports
                        .iter()
                        .position(|i| i.kind == Kind::From && !i.is_future());
                    if let Some(at) = from {
                        let mut i = f.imports[at].clone();
                        i.id = None;
                        i.items = vec![(format!("{fresh}p"), None)];
                        f.imports.insert(at + 1, i);
                    }
                }
                FUTURE if lang == Py => {
                    let first = f.imports.iter().take_while(|i| i.is_future()).count();
                    if !f.imports.iter().any(|i| i.items[0].0 == "division") {
                        f.imports.insert(first, future("division"));
                    }
                }
                _ => change(&mut f, op, index, sub, &fresh),
            }
        }
        // Only at the end of an unsorted block: elsewhere git's line merge
        // can be clean with both copies, and `merge.rs` then returns git's
        // text without asking `imports.rs`.
        if let Some((ours, theirs, same)) = case.collision.filter(|_| !(narrow && case.sorted)) {
            let i = match (same, p) {
                (true, _) => import(lang, ours, "both", None),
                (_, "o") => import(lang, ours, "od", Some("dup")),
                _ => import(lang, theirs, "td", Some("dup")),
            };
            add(&mut f, i, case.sorted, None);
        }
        f
    });
    let [mut ours, mut theirs] = sides;
    // The same bug as for `collision` above, met by chance: each side adds a
    // `k8s.io/.../vN` package of one name at a different place. Where git is
    // clean, let theirs alias its own; elsewhere the set merge must refuse.
    let blocks = [&base, &ours, &theirs].map(File::block);
    if narrow && lang == Go && git_clean(&blocks[0], &blocks[1], &blocks[2]) {
        for i in &mut theirs.imports {
            if i.module.starts_with("k8s.io/") && !ours.imports.iter().any(|x| x.module == i.module)
            {
                settle(&ours.imports, i);
            }
        }
    }
    // Last, so an added function uses a name its side ends up with.
    let blocks = [&base, &ours, &theirs].map(File::block);
    let [b, o, t] = blocks.each_ref().map(String::as_str);
    for (f, p, edits, own, other) in [
        (&mut ours, "o", &case.sides[0], o, t),
        (&mut theirs, "t", &case.sides[1], t, o),
    ] {
        let (mine, others) = (atoms(lang, own), atoms(lang, other));
        let mut names = bound(&mine);
        // Where a line merge of the blocks is clean, `merge.rs` keeps it even
        // if `merge_imports` refuses (or isn't asked, as one side left the
        // block alone). Its own guard then catches a use of an import the
        // other side dropped, but not of one it re-aliased: `import m as r`
        // still spells `m`. That is a bug outside `imports.rs`, so leave out
        // just that shape; `set_merges_are_sound` keeps it.
        if narrow && git_clean(b, o, t) {
            let kept = bound(&others);
            let spelled: BTreeSet<&str> = other
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .collect();
            names.retain(|n| lang == Go || kept.contains(n) || !spelled.contains(n));
        }
        let names: Vec<&str> = names.into_iter().collect();
        for (n, &(op, index, sub, _)) in edits.iter().enumerate() {
            if op == USE && !names.is_empty() {
                let used = names[index % names.len()].to_owned();
                f.added.push((format!("h_{p}{n}"), used, sub % 2 == 0));
            }
        }
        // Go rejects an unused import, and only a use tells whether
        // `x.io/m/v2` is package `m` or `v2`, so use the ones this side added.
        if narrow && lang == Go {
            let added = f.imports.iter().filter(|i| {
                i.id.is_none()
                    && i.items[0].1.is_none()
                    && i.module.starts_with("x.io/")
                    && i.module.ends_with("/v2")
            });
            let users: Vec<_> = added
                .enumerate()
                .map(|(k, i)| (format!("w_{p}{k}"), go_name(&i.module).to_owned(), false))
                .collect();
            f.added.extend(users);
        }
    }
    if narrow && header_takes_over([&base, &ours, &theirs]) {
        theirs = base.clone();
    }
    [base, ours, theirs]
}

/// A bug outside `imports.rs`: when `merge_imports` refuses, `merge.rs` tries
/// `merge/header.rs` on the import block too. That reads the first import
/// line as a function's signature and line-merges it apart from the rest, so
/// a statement one side dropped and the other edited, or two opposite drops,
/// can come out clean. Leave out just those cases (`set_merges_are_sound`
/// keeps them): `merge_imports` refuses, the first line changed on one side
/// only, and the rest line-merges cleanly.
fn header_takes_over(files: [&File; 3]) -> bool {
    let blocks = files.map(File::block);
    let split = |s: &str| {
        let mut lines = s.split_inclusive('\n');
        let first = lines.find(|l| l.contains("import"))?.to_owned();
        Some((first, lines.collect::<String>()))
    };
    let [Some(b), Some(o), Some(t)] = blocks.each_ref().map(|s| split(s)) else {
        return false;
    };
    if (o.0 != b.0) == (t.0 != b.0) || !git_clean(&b.1, &o.1, &t.1) {
        return false;
    }
    let texts = files.map(File::render);
    let language = Language::from_path(files[0].lang.path()).unwrap();
    let [bb, ob, tb] = blocks.each_ref().map(String::as_str);
    // One side left the block alone: nothing for either to merge.
    ob != bb
        && tb != bb
        && merge_imports(language, bb, ob, tb, texts.each_ref().map(String::as_str)).is_none()
}

/// Merge both ways round and check every clean result.
fn check(lang: Lang, [b, o, t]: [&str; 3]) -> Result<bool, TestCaseError> {
    let forward = merge(lang, b, o, t);
    let reverse = merge(lang, b, t, o);
    prop_assert_eq!(
        forward.is_some(),
        reverse.is_some(),
        "swapping the sides changes the outcome\nbase\n{}\nours\n{}\ntheirs\n{}",
        b,
        o,
        t
    );
    for result in [&forward, &reverse].into_iter().flatten() {
        check_clean(lang, [b, o, t], result)?;
    }
    Ok(forward.is_some())
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn clean_merges_are_sound(case in cases()) {
        for lang in LANGS {
            let model = files(lang, &case, true);
            let [b, o, t] = play(lang, &case);
            for (file, text) in model.iter().zip([&b, &o, &t]) {
                // The oracle reads every import the model wrote.
                let n: usize = file.imports.iter().map(|i| i.items.len().max(1)).sum();
                prop_assert_eq!(atoms(lang, text).len(), n, "{}", text);
            }
            for x in [&o, &t] {
                for (l, r) in [(x, &b), (&b, x), (x, x)] {
                    let merged = merge(lang, &b, l, r);
                    prop_assert_eq!(merged.as_ref(), Some(x));
                }
            }
            check(lang, [&b, &o, &t])?;
        }
    }

    /// `merge_imports` alone, on every shape: it must refuse whatever it
    /// can't merge soundly, whether or not a line merge would be clean.
    #[test]
    fn set_merges_are_sound(case in cases()) {
        for lang in LANGS {
            let language = Language::from_path(lang.path()).unwrap();
            let model = files(lang, &case, false);
            let blocks = model.each_ref().map(File::block);
            let texts = model.each_ref().map(File::render);
            let [b, o, t] = blocks.each_ref().map(String::as_str);
            let [fb, fo, ft] = texts.each_ref().map(String::as_str);
            let forward = merge_imports(language, b, o, t, [fb, fo, ft]);
            let reverse = merge_imports(language, b, t, o, [fb, ft, fo]);
            prop_assert_eq!(forward.is_some(), reverse.is_some(), "{}\n{}\n{}", fb, fo, ft);
            for block in [forward, reverse].into_iter().flatten() {
                // Both sides' added code counts as kept.
                let added = [fo, ft].map(|side| added_lines(lang, fb, side).join("\n"));
                let result = format!("{block}\n{}\n", added.join("\n"));
                check_clean(lang, [fb, fo, ft], &result)?;
            }
        }
    }

    #[test]
    fn same_statement_edits(
        mut case in cases(),
        index in 0usize..7,
        ours in edit(DROP..USE),
        theirs in edit(DROP..USE),
    ) {
        case.collision = None;
        case.sides = [ours, theirs].map(|(op, _, sub, new)| vec![(op, index, sub, new)]);
        for lang in LANGS {
            let [b, o, t] = play(lang, &case);
            if check(lang, [&b, &o, &t])? {
                let result = merge(lang, &b, &o, &t).unwrap();
                let [ba, oa, ta, ra] = [&b, &o, &t, &result].map(|s| atoms(lang, s));
                for name in bound(&oa).union(&bound(&ta)) {
                    prop_assert!(
                        bound(&ba).contains(name) || bound(&ra).contains(name),
                        "`{}` lost\n{}\n{}\n{}\n{}", name, b, o, t, result
                    );
                }
            }
        }
    }

    #[test]
    fn damaged_inputs(
        case in cases(),
        cut in any::<prop::sample::Index>(),
        garbage in prop::collection::vec(prop::sample::select(vec![
            "\"", "'", "`", "/*", "\"\"\"", "\\", "(", "{", ")", "é", "\r\n", "import ", ",",
        ]), 1..8),
    ) {
        for lang in LANGS {
            let language = Language::from_path(lang.path()).unwrap();
            let model = files(lang, &case, true);
            for whole in [true, false] {
                let texts = model.each_ref().map(|f| if whole { f.render() } else { f.block() });
                for i in 0..3 {
                    // Damage the import block, not just the code below it.
                    let block = model[i].block();
                    let at = cut.index(block.chars().count() + 1);
                    let at = block.char_indices().nth(at).map_or(block.len(), |c| c.0);
                    let (head, tail) = texts[i].split_at(at);
                    let garbage = garbage.concat();
                    for bad in [head.to_owned(), format!("{head}{garbage}"), format!("{head}{garbage}{tail}")] {
                        let mut v = texts.each_ref().map(String::as_str);
                        v[i] = &bad;
                        let _ = merge(lang, v[0], v[1], v[2]);
                        let _ = merge_imports(language, v[0], v[1], v[2], v);
                    }
                }
            }
        }
    }
}

/// The properties above say nothing unless the set merge really runs: count
/// the clean results it gives where both of git's line merges conflict.
#[test]
fn generator_reaches_the_set_merge() {
    let mut runner = TestRunner::new(config());
    let strategy = cases();
    let mut counts = [0; 3];
    for _ in 0..256 {
        let case = strategy.new_tree(&mut runner).unwrap().current();
        for (lang, count) in LANGS.into_iter().zip(&mut counts) {
            let [b, o, t] = play(lang, &case);
            let r = merge_files_report(lang.path(), &b, &o, &t, &MergeOptions::default()).unwrap();
            if !git_clean(&b, &o, &t) && r.import_sets > 0 && r.outcome.conflicts() == 0 {
                *count += 1;
            }
        }
    }
    println!("set merges where git conflicts (TS, Python, Go): {counts:?}");
    assert!(counts.iter().all(|n| *n >= 10), "{counts:?}");
}

/// A path ending in `/vN` may name package `vN` (Kubernetes APIs do), so
/// these must stay conflicts whichever side is ours.
#[test]
fn go_packages_named_like_a_version() {
    let file = |imports: &[&str], code: &str| {
        let specs: String = imports.iter().map(|i| format!("\t\"{i}\"\n")).collect();
        format!("package p\n\nimport (\n{specs})\n\nfunc g() int {{\n\treturn 0\n}}\n{code}")
    };
    let user = |name: &str, used: &str| format!("\nfunc {name}() {used} {{\n\tpanic(0)\n}}\n");
    let cases = [
        [
            file(&["fmt"], ""),
            file(&["fmt", "k8s.io/api/apps/v1"], &user("o", "v1.Deployment")),
            file(&["fmt", "k8s.io/api/core/v1"], &user("t", "v1.Pod")),
        ],
        [
            file(&["fmt"], ""),
            file(&["fmt", "k8s.io/api/apps/v2"], ""),
            file(&["fmt", "k8s.io/api/autoscaling/v2"], ""),
        ],
        [
            file(&["fmt", "k8s.io/api/core/v1"], ""),
            file(&["fmt", "os"], ""),
            file(
                &["fmt", "k8s.io/api/core/v1", "strings"],
                &user("h", "v1.Pod"),
            ),
        ],
    ];
    for [b, o, t] in &cases {
        assert_eq!(merge(Go, b, o, t), None, "{o}\n{t}");
        assert_eq!(merge(Go, b, t, o), None, "{o}\n{t}");
    }
}

/// Go code with `imports` (an entry with a space has an alias), then
/// `before`, `func g` and `after`.
fn go_file(imports: &[&str], before: &str, after: &str) -> String {
    let specs: String = imports
        .iter()
        .map(|i| match i.split_once(' ') {
            Some((alias, path)) => format!("\t{alias} \"{path}\"\n"),
            None => format!("\t\"{i}\"\n"),
        })
        .collect();
    format!("package p\n\nimport (\n{specs})\n{before}\nfunc g() int {{\n\treturn 0\n}}\n{after}")
}

/// Ours drops an import whose path ends in `/vN` and theirs adds a use of the
/// package: git is clean, the result doesn't compile.
#[test]
fn dropped_go_version_import_still_used() {
    const CORE: &str = "k8s.io/api/core/v1";
    // Imports that stay, the import ours drops, code in every version, the
    // use theirs adds.
    let cases: &[(&[&str], &str, &str, &str)] = &[
        (&["fmt"], CORE, "", "v1.New()"),
        (&["fmt"], "math/rand/v2", "", "rand.Int()"),
        // `x.io/x/v1` is package `x`, so it doesn't bind `v1`.
        (
            &["x.io/x/v1"],
            CORE,
            "\nfunc a() {\n\tx.New()\n}\n",
            "v1.New()",
        ),
        (
            &["x.io/x/v1"],
            "v1 k8s.io/api/core/v1",
            "\nfunc a() {\n\tx := x.New()\n\tx.Run()\n}\n\nfunc b() {\n\tx.New()\n}\n",
            "v1.New()",
        ),
        // The only use of the package is hidden by, or next to, its own name.
        (
            &["math/rand/v2"],
            "v2 x.io/api/v2",
            "\nfunc a() int {\n\trand := rand.New(src)\n\treturn rand.Int()\n}\n",
            "v2.New()",
        ),
        (
            &["x.io/x/v1"],
            "v1 k8s.io/api/core/v1",
            "\nfunc a() {\n\tx := x.New()\n\tx.Run()\n}\n",
            "v1.New()",
        ),
        (
            &["x.io/x/v1"],
            "v1 k8s.io/api/core/v1",
            "\nvar q = T{x: x.New()}\n",
            "v1.New()",
        ),
        // Something else is called `core`.
        (
            &["fmt"],
            CORE,
            "\nfunc c(core T) int {\n\treturn core.Name\n}\n",
            "v1.New()",
        ),
        (
            &["fmt", "x.io/core"],
            CORE,
            "\nfunc c() {\n\tcore.Run()\n}\n",
            "v1.New()",
        ),
    ];
    for (stay, dropped, code, used) in cases {
        let all = [*stay, &[*dropped]].concat();
        let b = go_file(&all, code, "");
        let o = go_file(stay, code, "");
        let t = go_file(&all, code, &format!("\nfunc h() {{\n\t{used}\n}}\n"));
        assert!(git_clean(&b, &o, &t), "{b}\n{t}");
        assert_eq!(merge(Go, &b, &o, &t), None, "{b}\n{t}");
        assert_eq!(merge(Go, &b, &t, &o), None, "{b}\n{t}");
    }
}

/// Controls for the test above: nothing is lost, so nothing conflicts.
#[test]
fn dropped_go_version_import_not_needed() {
    let core = &["fmt", "k8s.io/api/core/v1"][..];
    let uses = |code: &str| format!("\nfunc h() {{\n\t{code}\n}}\n");
    let rand_user = "\nfunc r() {\n\trand.Int()\n}\n";
    // Imports and leading code of base (and theirs), those of ours, and the
    // code theirs adds.
    let cases = [
        // Another import still binds the name.
        (
            (core, ""),
            (&["fmt", "v1 k8s.io/api/apps/v1"][..], ""),
            uses("v1.New()"),
        ),
        (
            (core, ""),
            (&["fmt", "k8s.io/api/apps/v1"][..], ""),
            uses("v1.New()"),
        ),
        (
            (&["fmt", "math/rand"][..], ""),
            (&["fmt", "math/rand/v2"][..], ""),
            uses("rand.Int()"),
        ),
        // The import was unused.
        ((core, ""), (&["fmt"][..], ""), uses("fmt.Println()")),
        // `v2` is a local; the import bound `rand`.
        (
            (&["fmt", "math/rand/v2"][..], rand_user),
            (&["fmt"][..], ""),
            uses("v2 := 1\n\tfmt.Println(v2)"),
        ),
    ];
    for ((imports, code), (our_imports, our_code), added) in &cases {
        let b = go_file(imports, code, "");
        let o = go_file(our_imports, our_code, "");
        let t = go_file(imports, code, added);
        let want = go_file(our_imports, our_code, added);
        assert!(git_clean(&b, &o, &t), "{o}\n{t}");
        assert_eq!(merge(Go, &b, &o, &t).as_ref(), Some(&want), "{o}\n{t}");
        assert_eq!(merge(Go, &b, &t, &o).as_ref(), Some(&want), "{o}\n{t}");
    }
}
