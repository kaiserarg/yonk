//! Check lost Go locals and labels (`checks/locals_go.rs`) against a model of
//! Go's scopes: one side renames or removes bindings of a function, the other
//! adds uses, jumps and declarations to it. The merged text is built by the
//! model, not by the merge engine.
//!
//! The model walks a function in source order with a stack of the names bound
//! so far, which is how the Go spec defines the scope of a local. The base and
//! both sides never have an unbound name.
//!
//! Not generated, because the check documents that it reports nothing: a side
//! that removes one binding of a name and adds another of the same name, both
//! sides removing bindings of one name in one function, a dot import, and a
//! name used as a type.
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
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

const NAMES: [&str; 3] = ["x", "y", "z"];
/// A label may have the name of a variable: they never bind each other.
const LABELS: [&str; 3] = ["L", "M", "x"];
const PATHS: [&str; 2] = ["p/a.go", "p/b.go"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    Side(MergeSide),
    Merged,
}
use Version::*;

/// What the removing side of the function does to a binding.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fate {
    Keep,
    Rename,
    Remove,
}
use Fate::*;

#[derive(Clone, Copy, Debug)]
struct Binding {
    name: &'static str,
    fate: Fate,
    /// Unique in the case: names a renamed binding.
    id: usize,
}

/// A use of a variable, or the target of a jump.
#[derive(Clone, Copy, Debug)]
struct Read {
    pick: usize,
    /// Set by [`Settle`] from `pick`; `None` if there was nothing to use.
    name: Option<&'static str>,
    /// The binding `name` has where the use was written; `None` for a
    /// package-level name or an import.
    to: Option<Binding>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Decl,
    Use,
    Jump,
    /// Mentions a name without using it: a field, a key, a comment.
    Decoy,
    Block,
    /// A function literal.
    Literal,
    If,
    Range,
    For,
    Switch,
}

#[derive(Clone, Debug)]
struct Stmt {
    kind: Kind,
    /// Only in the version of the using side, and in the merge.
    added: bool,
    form: usize,
    bind: Option<Binding>,
    label: Option<Binding>,
    /// The value used, declared from or tested, or the label jumped to.
    read: Read,
    body: Vec<Stmt>,
    /// The `else` block, or the `default` clause.
    other: Vec<Stmt>,
}

#[derive(Clone, Debug)]
struct Function {
    file: usize,
    remover: MergeSide,
    /// The other side only uses what the merge still binds.
    lucky: bool,
    receiver: Option<Binding>,
    params: Vec<Binding>,
    results: Vec<Binding>,
    body: Vec<Stmt>,
}

/// A name of the package, or an import of one file.
#[derive(Clone, Copy, Debug)]
struct Global {
    import: bool,
    form: usize,
    file: usize,
    /// The side that added it; `None` if base has it.
    by: Option<MergeSide>,
}

#[derive(Clone, Debug)]
struct Case {
    two_files: bool,
    /// One per name of `NAMES`.
    globals: [Option<Global>; 3],
    functions: Vec<Function>,
}

fn flip(side: MergeSide) -> MergeSide {
    match side {
        MergeSide::Ours => MergeSide::Theirs,
        MergeSide::Theirs => MergeSide::Ours,
    }
}

fn side_name(side: MergeSide) -> &'static str {
    match side {
        MergeSide::Ours => "ours",
        MergeSide::Theirs => "theirs",
    }
}

/// The global that binds `name` in `file` of `version`.
fn global(
    globals: &[Option<Global>; 3],
    name: &str,
    file: usize,
    version: Version,
) -> Option<Global> {
    let i = NAMES.iter().position(|n| *n == name)?;
    globals[i].filter(|g| {
        (!g.import || g.file == file)
            && (version == Merged || g.by.map_or(true, |side| version == Side(side)))
    })
}

/// First pass over a statement list, whose scope already has the names
/// `taken`: number the bindings, spread `added` to the statements inside added
/// ones, and drop a declaration the list has twice. Base goes first, so that
/// an added one is dropped rather than one that was there.
fn prepare(list: &mut [Stmt], added: bool, mut taken: Vec<&'static str>, next: &mut usize) {
    for s in list.iter_mut() {
        s.added |= added;
        for b in [&mut s.bind, &mut s.label].into_iter().flatten() {
            *next += 1;
            b.id = *next;
            if s.added {
                b.fate = Keep;
            }
        }
    }
    for pass in [false, true] {
        for s in list.iter_mut().filter(|s| s.added == pass) {
            if s.kind == Kind::Decl {
                unique(&mut s.bind, &mut taken);
            }
        }
    }
    for s in list {
        // A parameter is in the scope of the body, the symbol of a type switch
        // in that of each clause.
        let inner: Vec<_> = match s.kind {
            Kind::Literal | Kind::Switch => s.bind.iter().map(|b| b.name).collect(),
            _ => Vec::new(),
        };
        prepare(&mut s.body, s.added, inner.clone(), next);
        prepare(&mut s.other, s.added, inner, next);
    }
}

fn unique(binding: &mut Option<Binding>, taken: &mut Vec<&'static str>) {
    if let Some(name) = binding.map(|b| b.name) {
        if taken.contains(&name) {
            *binding = None;
        } else {
            taken.push(name);
        }
    }
}

/// Drop the labels a function has twice, base's first occurrences kept.
fn unique_labels(list: &mut [Stmt], added: bool, taken: &mut Vec<&'static str>) {
    for s in list {
        if s.added == added {
            unique(&mut s.label, taken);
        }
        if s.kind != Kind::Literal {
            unique_labels(&mut s.body, added, taken);
            unique_labels(&mut s.other, added, taken);
        } else if added {
            // Last, and once: a literal has labels of its own.
            let mut own = Vec::new();
            unique_labels(&mut s.body, false, &mut own);
            unique_labels(&mut s.body, true, &mut own);
        }
    }
}

/// The names of variables and of labels the removing side takes away.
fn lost(f: &Function) -> [BTreeSet<&'static str>; 2] {
    fn visit(list: &[Stmt], out: &mut [BTreeSet<&'static str>; 2]) {
        for s in list {
            for (b, names) in [s.bind, s.label].iter().zip(out.iter_mut()) {
                names.extend(b.filter(|b| b.fate != Keep).map(|b| b.name));
            }
            visit(&s.body, out);
            visit(&s.other, out);
        }
    }
    let mut out = [BTreeSet::new(), BTreeSet::new()];
    let signature = f.receiver.iter().chain(&f.params).chain(&f.results);
    out[0].extend(signature.filter(|b| b.fate != Keep).map(|b| b.name));
    visit(&f.body, &mut out);
    out
}

/// A label that a jump can reach, and whether it is around the jump.
type Target = (Binding, bool, Kind, bool);

/// Second pass: give every use and jump a name that is bound in the version it
/// was written in, base or the using side.
struct Settle<'a> {
    globals: &'a [Option<Global>; 3],
    file: usize,
    user: Version,
    lucky: bool,
    lost: [BTreeSet<&'static str>; 2],
    /// The variables in scope, innermost last, and whether they are added.
    scope: Vec<(Binding, bool)>,
    /// The labels in reach: of the statement lists around, and with `added`.
    targets: Vec<Target>,
}

impl Settle<'_> {
    /// Added uses mostly want a name the other side took away.
    fn pick<T: Copy>(pick: usize, all: &[T], wanted: impl Fn(&T) -> bool) -> Option<T> {
        let some: Vec<T> = all.iter().copied().filter(wanted).collect();
        let from = if pick % 8 != 0 && !some.is_empty() {
            &some
        } else {
            all
        };
        from.get((pick / 8) % from.len().max(1)).copied()
    }

    /// Whether the merge still binds the variable `name` here.
    fn survives(&self, name: &str) -> bool {
        let mut scope = self.scope.iter();
        scope.any(|(b, _)| b.name == name && b.fate == Keep)
            || global(self.globals, name, self.file, Merged).is_some()
    }

    fn read(&self, r: &mut Read, added: bool) {
        let version = if added { self.user } else { Base };
        let bound: Vec<(&'static str, Option<Binding>)> = NAMES
            .into_iter()
            .filter_map(|name| {
                let local = self.scope.iter().rev();
                let local = local
                    .filter(|(_, new)| added || !new)
                    .find(|(b, _)| b.name == name);
                match local {
                    Some((b, _)) => Some((name, Some(*b))),
                    None => global(self.globals, name, self.file, version).map(|_| (name, None)),
                }
            })
            .filter(|(name, _)| !(added && self.lucky) || self.survives(name))
            .collect();
        let found = Self::pick(r.pick, &bound, |(name, _)| {
            added && self.lost[0].contains(name)
        });
        r.name = found.map(|(name, _)| name);
        r.to = found.and_then(|(_, b)| b);
    }

    fn jump(&self, s: &mut Stmt) {
        let valid = |form: usize| -> Vec<Target> {
            let fits = |&&(label, around, kind, new): &&Target| {
                let is_loop = matches!(kind, Kind::For | Kind::Range);
                let lost = label.fate != Keep;
                (s.added || !new)
                    && !(s.added && self.lucky && lost)
                    && match form {
                        0 => true,
                        1 => around && (is_loop || kind == Kind::Switch),
                        _ => around && is_loop,
                    }
            };
            self.targets.iter().filter(fits).copied().collect()
        };
        s.form %= 3;
        let mut targets = valid(s.form);
        if targets.is_empty() {
            s.form = 0;
            targets = valid(0);
        }
        let found = Self::pick(s.read.pick, &targets, |t| {
            s.added && self.lost[1].contains(t.0.name)
        });
        s.read.name = found.map(|t| t.0.name);
        s.read.to = found.map(|t| t.0);
    }

    fn list(&mut self, list: &mut [Stmt]) {
        let (vars, labels) = (self.scope.len(), self.targets.len());
        for i in 0..list.len() {
            // `goto` can't jump into a block or over a declaration.
            for (j, s) in list.iter().enumerate() {
                let over = j > i && list[i + 1..j].iter().any(|s| s.kind == Kind::Decl);
                if let (Some(b), false) = (s.label, over) {
                    self.targets.push((b, i == j, s.kind, s.added));
                }
            }
            self.stmt(&mut list[i]);
            self.targets.truncate(labels);
        }
        self.scope.truncate(vars);
    }

    fn stmt(&mut self, s: &mut Stmt) {
        let vars = self.scope.len();
        match s.kind {
            Kind::Jump => self.jump(s),
            _ => self.read(&mut s.read, s.added),
        }
        self.scope.extend(s.bind.map(|b| (b, s.added)));
        if s.kind == Kind::Decl {
            return;
        }
        let outer = match s.kind {
            Kind::Literal => std::mem::take(&mut self.targets),
            _ => self.targets.clone(),
        };
        self.list(&mut s.body);
        self.list(&mut s.other);
        self.targets = outer;
        self.scope.truncate(vars);
    }
}

fn settle(mut case: Case) -> Case {
    let mut next = 0;
    let globals = case.globals;
    for f in &mut case.functions {
        if !case.two_files {
            f.file = 0;
        }
        let mut taken = Vec::new();
        f.receiver.iter().for_each(|b| taken.push(b.name));
        for list in [&mut f.params, &mut f.results] {
            list.retain(|b| {
                let new = !taken.contains(&b.name);
                if new {
                    taken.push(b.name);
                }
                new
            });
        }
        let signature = f.receiver.iter_mut();
        for b in signature.chain(&mut f.params).chain(&mut f.results) {
            next += 1;
            b.id = next;
        }
        prepare(&mut f.body, false, taken, &mut next);
        let mut labels = Vec::new();
        unique_labels(&mut f.body, false, &mut labels);
        unique_labels(&mut f.body, true, &mut labels);
        let signature = f.receiver.iter().chain(&f.params).chain(&f.results);
        Settle {
            globals: &globals,
            file: f.file,
            user: Side(flip(f.remover)),
            lucky: f.lucky,
            lost: lost(f),
            scope: signature.map(|b| (*b, false)).collect(),
            targets: Vec::new(),
        }
        .list(&mut f.body);
    }
    case
}

/// Writes one version of a function and resolves its names on the way.
struct Writer<'a> {
    case: &'a Case,
    file: usize,
    version: Version,
    /// This version has the removing side's edits, the using side's.
    removed: bool,
    added: bool,
    lost: [BTreeSet<&'static str>; 2],
    out: String,
    depth: usize,
    scope: Vec<(String, bool)>,
    /// The labels of the function or literal around.
    labels: Vec<String>,
    /// Those of the functions around that one, which a jump can't reach.
    outer_labels: Vec<String>,
    /// `local` or `label`, the name, and the shape of the use.
    unbound: BTreeSet<(&'static str, String, &'static str)>,
    /// Added uses of a lost name that are fine, by what makes them so.
    near: BTreeSet<&'static str>,
}

impl Writer<'_> {
    fn line(&mut self, text: &str) {
        self.out += &"\t".repeat(self.depth);
        self.out += text;
        self.out.push('\n');
    }

    /// What this version calls `b`; `None` if it is removed.
    fn name(&self, b: Binding) -> Option<String> {
        match b.fate {
            Rename if self.removed => Some(format!("{}{}", b.name, b.id)),
            Remove if self.removed => None,
            _ => Some(b.name.into()),
        }
    }

    /// The name `r` has in this version: the removing side's own uses follow
    /// its edit, an added use knows nothing of it.
    fn target(&self, r: &Read, added: bool) -> Option<String> {
        match r.to {
            Some(b) if !added => self.name(b),
            _ => r.name.map(str::to_string),
        }
    }

    fn near(&mut self, namespace: usize, name: &str, added: bool, why: &'static str) {
        if added && self.lost[namespace].contains(name) {
            self.near.insert(why);
        }
    }

    fn read(&mut self, r: &Read, added: bool, literal: bool) -> String {
        let Some(name) = self.target(r, added) else {
            return "0".into();
        };
        let local = self.scope.iter().rev().find(|(n, _)| *n == name);
        let global = global(&self.case.globals, &name, self.file, self.version);
        // The binding it had where it was written is gone.
        let fell = r.to.is_some_and(|b| b.fate != Keep);
        match (local, global) {
            (Some((_, true)), _) => self.near(0, &name, added, "new declaration"),
            (Some(_), _) if fell => self.near(0, &name, added, "outer block"),
            (Some(_), _) => self.near(0, &name, added, "other binding"),
            (None, Some(g)) if g.import => self.near(0, &name, added, "import"),
            (None, Some(_)) => self.near(0, &name, added, "package level"),
            (None, None) => {
                let shape = if literal { "in a literal" } else { "plain" };
                self.unbound.insert(("local", name.clone(), shape));
            }
        }
        // In every version alike: an import can't be used without a selector.
        let i = NAMES.iter().position(|n| *n == name);
        match i.and_then(|i| self.case.globals[i]) {
            Some(g) if g.import && g.file == self.file => name + ".Y",
            _ => name,
        }
    }

    fn collect_labels(&self, list: &[Stmt], out: &mut Vec<String>) {
        for s in list.iter().filter(|s| self.added || !s.added) {
            out.extend(s.label.and_then(|b| self.name(b)));
            if s.kind != Kind::Literal {
                self.collect_labels(&s.body, out);
                self.collect_labels(&s.other, out);
            }
        }
    }

    /// A statement list with its own scope.
    fn block(&mut self, list: &[Stmt]) {
        let vars = self.scope.len();
        let added = self.added;
        self.depth += 1;
        for s in list.iter().filter(|s| added || !s.added) {
            self.stmt(s);
        }
        self.depth -= 1;
        self.scope.truncate(vars);
    }

    /// The body of a function or a literal, which has its own labels.
    fn function_body(&mut self, list: &[Stmt]) {
        let mut labels = Vec::new();
        self.collect_labels(list, &mut labels);
        let outer = std::mem::replace(&mut self.labels, labels);
        let around = self.outer_labels.len();
        self.outer_labels.extend(outer.iter().cloned());
        self.block(list);
        self.outer_labels.truncate(around);
        self.labels = outer;
    }

    fn stmt(&mut self, s: &Stmt) {
        let vars = self.scope.len();
        if let Some(label) = s.label.and_then(|b| self.name(b)) {
            self.line(&format!("{label}:"));
        }
        let bind = s.bind.and_then(|b| self.name(b));
        let value = match s.kind {
            Kind::Decl | Kind::If | Kind::Range | Kind::For | Kind::Switch => {
                self.read(&s.read, s.added, false)
            }
            _ => String::new(),
        };
        // Bound only now: `x := one(x)` reads an outer `x`.
        self.scope.extend(bind.clone().map(|n| (n, s.added)));
        match s.kind {
            Kind::Decl => {
                self.line(&match (&bind, s.form % 5) {
                    (None, _) => format!("use(one({value}))"),
                    (Some(n), 0 | 1) => format!("{n} := one({value})"),
                    (Some(n), 2) => format!("_, {n} := two({value})"),
                    (Some(n), 3) => format!("var {n} = one({value})"),
                    (Some(n), _) => format!("var _, {n} = two({value})"),
                });
                return; // It stays bound to the end of the list.
            }
            Kind::Use => {
                let form = s.form % 6;
                let e = self.read(&s.read, s.added, form == 1);
                let plain = e == "0" || e.ends_with(".Y");
                self.line(&match form {
                    1 => format!("defer func() {{ use({e}) }}()"),
                    2 if !plain => format!("{e} = 1"),
                    3 if !plain => format!("{e}++"),
                    4 => format!("use(T{{x: {e}}})"),
                    _ => format!("use({e})"),
                });
            }
            Kind::Jump => {
                let Some(name) = self.target(&s.read, s.added) else {
                    self.line("use(0)");
                    return;
                };
                let form = ["goto", "break", "continue"][s.form];
                if self.labels.contains(&name) {
                    self.near(1, &name, s.added, "label");
                } else {
                    let hidden = self.outer_labels.contains(&name);
                    let shape = if hidden { "in outer function" } else { form };
                    self.unbound.insert(("label", name.clone(), shape));
                }
                self.line(&format!("{form} {name}"));
            }
            Kind::Decoy => {
                let name = NAMES[s.read.pick % 3];
                self.near(0, name, s.added, "no use");
                self.line(&match s.form % 4 {
                    0 => format!("use(t().{name})"),
                    1 => format!("use(T{{{name}: 1}})"),
                    2 => format!("var _ func({name} int)"),
                    _ => format!("use(\"{name}\") // {name}"),
                });
            }
            Kind::Block => {
                self.line("{");
                self.block(&s.body);
                self.line("}");
            }
            Kind::Literal => {
                self.line(&match &bind {
                    Some(n) => format!("go func({n} int) {{"),
                    None => "go func() {".into(),
                });
                self.function_body(&s.body);
                self.line(if bind.is_some() { "}(1)" } else { "}()" });
            }
            Kind::If => {
                self.line(&match &bind {
                    Some(n) => format!("if {n} := one({value}); {n} > 0 {{"),
                    None => format!("if one({value}) > 0 {{"),
                });
                self.block(&s.body);
                self.line("} else {");
                self.block(&s.other);
                self.line("}");
            }
            Kind::Range | Kind::For => {
                self.line(&match (&bind, s.kind) {
                    (Some(n), Kind::For) => format!("for {n} := one({value}); {n} < 3; {n}++ {{"),
                    (None, Kind::For) => format!("for one({value}) < 3 {{"),
                    (Some(n), _) if s.form % 2 == 0 => format!("for {n} := range xs({value}) {{"),
                    (Some(n), _) => format!("for _, {n} := range xs({value}) {{"),
                    (None, _) => format!("for range xs({value}) {{"),
                });
                self.block(&s.body);
                self.line("}");
            }
            Kind::Switch => {
                self.line(&match &bind {
                    Some(n) => format!("switch {n} := any(one({value})).(type) {{"),
                    None => format!("switch any(one({value})).(type) {{"),
                });
                self.line("case int:");
                self.block(&s.body);
                self.line("default:");
                self.block(&s.other);
                self.line("}");
            }
        }
        self.scope.truncate(vars);
    }

    fn function(&mut self, name: &str, f: &Function) {
        let own = |b: &Binding| self.name(*b);
        let receiver = f.receiver.as_ref().map(|b| match own(b) {
            Some(n) => format!("({n} *T) "),
            None => "(*T) ".into(),
        });
        let params: Vec<String> = f.params.iter().filter_map(own).collect();
        let results: Vec<Option<String>> = f.results.iter().map(own).collect();
        let list = |names: &[String]| {
            let typed: Vec<String> = names.iter().map(|n| format!("{n} int")).collect();
            typed.join(", ")
        };
        let written: Vec<String> = results
            .iter()
            .map(|n| n.clone().unwrap_or("_".into()))
            .collect();
        let written = match written.is_empty() {
            true => String::new(),
            false => format!("({}) ", list(&written)),
        };
        let receiver_text = receiver.unwrap_or_default();
        let head = format!("func {receiver_text}{name}({}) {written}{{", list(&params));
        let bound = f.receiver.iter().filter_map(own).chain(params);
        let bound: Vec<_> = bound.chain(results.into_iter().flatten()).collect();
        self.scope = bound.into_iter().map(|n| (n, false)).collect();
        self.line(&head);
        self.function_body(&f.body);
        self.line("}");
    }
}

/// A lost name the merge still uses.
#[derive(Debug)]
struct Break {
    file: usize,
    function: String,
    remover: MergeSide,
    what: &'static str,
    name: String,
    shape: &'static str,
}

struct Written {
    files: Vec<String>,
    broken: Vec<Break>,
    near: BTreeSet<&'static str>,
}

impl Case {
    fn paths(&self) -> &'static [&'static str] {
        &PATHS[..1 + usize::from(self.two_files)]
    }

    fn write(&self, version: Version) -> Written {
        let mut files = Vec::new();
        for file in 0..self.paths().len() {
            let mut imports = String::new();
            let mut decls = String::new();
            for name in NAMES {
                match global(&self.globals, name, file, version) {
                    Some(g) if g.file.min(self.paths().len() - 1) != file => {}
                    Some(g) if g.import => imports += &format!("import {name} \"q/{name}\"\n\n"),
                    Some(g) => {
                        decls += &match g.form % 5 {
                            0 => format!("var {name} = 1\n\n"),
                            1 => format!("var {name}First, {name} = 1, 2\n\n"),
                            2 => format!("const (\n\t{name} = 1\n)\n\n"),
                            3 => format!("func {name}() {{}}\n\n"),
                            _ => format!("type {name} int\n\n"),
                        }
                    }
                    None => {}
                }
            }
            files.push(format!("package p\n\n{imports}{decls}"));
        }
        let mut broken = Vec::new();
        let mut near = BTreeSet::new();
        for (i, f) in self.functions.iter().enumerate() {
            let mut w = Writer {
                case: self,
                file: f.file,
                version,
                removed: version == Merged || version == Side(f.remover),
                added: version == Merged || version == Side(flip(f.remover)),
                lost: lost(f),
                out: String::new(),
                depth: 0,
                scope: Vec::new(),
                labels: Vec::new(),
                outer_labels: Vec::new(),
                unbound: BTreeSet::new(),
                near: BTreeSet::new(),
            };
            w.function(&format!("f{i}"), f);
            files[f.file] += &format!("{}\n", w.out);
            near.append(&mut w.near);
            broken.extend(w.unbound.into_iter().map(|(what, name, shape)| Break {
                file: f.file,
                function: match f.receiver {
                    Some(_) => format!("T.f{i}"),
                    None => format!("f{i}"),
                },
                remover: f.remover,
                what,
                name,
                shape,
            }));
        }
        Written {
            files,
            broken,
            near,
        }
    }

    /// Every finding for base, ours, theirs and merged, except that both sides
    /// edited a function.
    fn findings(&self, [base, ours, theirs, merged]: [&[String]; 4]) -> Vec<Finding> {
        let mut found = if self.two_files {
            let files: Vec<FileVersions> = (0..2)
                .map(|i| FileVersions {
                    path: PATHS[i],
                    base: &base[i],
                    ours: &ours[i],
                    theirs: &theirs[i],
                    merged: &merged[i],
                })
                .collect();
            check_merge(&files)
        } else {
            check(Language::Go, &base[0], &ours[0], &theirs[0], &merged[0])
        };
        found.retain(|f| f.kind != FindingKind::BothEdited);
        found
    }
}

fn swapped(mut f: Finding) -> Finding {
    f.side = f.side.map(flip);
    f.message = f
        .message
        .replace("ours", "\0")
        .replace("theirs", "ours")
        .replace('\0', "theirs");
    f
}

fn binding(names: [&'static str; 3]) -> impl Strategy<Value = Binding> {
    let fate = prop_oneof![5 => Just(Keep), 2 => Just(Rename), 2 => Just(Remove)];
    (0..3usize, fate).prop_map(move |(name, fate)| Binding {
        name: names[name],
        fate,
        id: 0,
    })
}

fn leaf() -> impl Strategy<Value = Stmt> {
    let kind = prop_oneof![
        4 => Just(Kind::Decl),
        4 => Just(Kind::Use),
        4 => Just(Kind::Jump),
        1 => Just(Kind::Decoy),
    ];
    stmt(
        kind.boxed(),
        Just(Vec::new()).boxed(),
        Just(Vec::new()).boxed(),
    )
}

fn stmt(
    kind: BoxedStrategy<Kind>,
    body: BoxedStrategy<Vec<Stmt>>,
    other: BoxedStrategy<Vec<Stmt>>,
) -> impl Strategy<Value = Stmt> {
    (
        kind,
        prop::bool::weighted(0.4),
        0..60usize,
        binding(NAMES),
        prop::bool::weighted(0.8),
        prop::option::weighted(0.8, binding(LABELS)),
        0..1024usize,
        body,
        other,
    )
        .prop_map(
            |(kind, added, form, bind, binds, label, pick, body, other)| {
                let head = matches!(kind, Kind::If | Kind::Range | Kind::For | Kind::Switch);
                let binds = kind == Kind::Decl || (binds && (head || kind == Kind::Literal));
                Stmt {
                    kind,
                    added,
                    form,
                    bind: binds.then_some(bind),
                    label: label.filter(|_| head),
                    read: Read {
                        pick,
                        name: None,
                        to: None,
                    },
                    body,
                    other: match kind {
                        Kind::If | Kind::Switch => other,
                        _ => Vec::new(),
                    },
                }
            },
        )
}

fn body() -> impl Strategy<Value = Vec<Stmt>> {
    let nested = leaf().prop_recursive(3, 14, 4, |inner| {
        let kind = prop_oneof![
            2 => Just(Kind::Block),
            2 => Just(Kind::Literal),
            2 => Just(Kind::If),
            3 => Just(Kind::Range),
            3 => Just(Kind::For),
            1 => Just(Kind::Switch),
        ];
        let list = |max| prop::collection::vec(inner.clone(), 0..max).boxed();
        stmt(kind.boxed(), list(5), list(3))
    });
    let statement = prop_oneof![12 => nested, 1 => one_label_twice()];
    prop::collection::vec(statement, 1..6)
}

/// A labelled loop around a function literal whose own loop has that label,
/// with a new jump to it: a literal can't jump to a label outside of it.
fn one_label_twice() -> impl Strategy<Value = Stmt> {
    let plain = |kind, label, body| Stmt {
        kind,
        added: false,
        form: 0,
        bind: None,
        label,
        read: Read {
            pick: 0,
            name: None,
            to: None,
        },
        body,
        other: Vec::new(),
    };
    let labels = (binding(LABELS), binding(LABELS));
    (labels, 0..3usize, prop::collection::vec(leaf(), 0..3)).prop_map(
        move |((outer, inner), form, mut body)| {
            body.push(Stmt {
                added: true,
                form,
                ..plain(Kind::Jump, None, Vec::new())
            });
            let inner = Binding {
                name: outer.name,
                ..inner
            };
            let inner = plain(Kind::For, Some(inner), body);
            let literal = plain(Kind::Literal, None, vec![inner]);
            plain(Kind::For, Some(outer), vec![literal])
        },
    )
}

fn side() -> impl Strategy<Value = MergeSide> {
    prop_oneof![Just(MergeSide::Ours), Just(MergeSide::Theirs)]
}

fn cases() -> impl Strategy<Value = Case> {
    let function = (
        0..2usize,
        side(),
        any::<bool>(),
        prop::option::weighted(0.2, binding(NAMES)),
        prop::collection::vec(binding(NAMES), 0..3),
        prop::collection::vec(binding(NAMES), 0..2),
        body(),
    )
        .prop_map(
            |(file, remover, lucky, receiver, params, results, body)| Function {
                file,
                remover,
                lucky,
                receiver,
                params,
                results,
                body,
            },
        );
    let global = (
        any::<bool>(),
        0..5usize,
        0..2usize,
        prop::option::weighted(0.4, side()),
    )
        .prop_map(|(import, form, file, by)| Global {
            import,
            form,
            file,
            by,
        })
        .boxed();
    let global = || prop::option::weighted(0.25, global.clone());
    (
        any::<bool>(),
        [global(), global(), global()],
        prop::collection::vec(function, 1..3),
    )
        .prop_map(|(two_files, mut globals, functions)| {
            for g in globals.iter_mut().flatten() {
                g.file *= usize::from(two_files);
            }
            settle(Case {
                two_files,
                globals,
                functions,
            })
        })
}

#[test]
fn reports_exactly_the_locals_and_labels_the_merge_lost() {
    let config = config();
    let cases_run = config.cases;
    let seen: RefCell<BTreeMap<String, u32>> = RefCell::default();
    let bump = |what: &str| *seen.borrow_mut().entry(what.into()).or_default() += 1;
    TestRunner::new(config)
        .run(&cases(), |c| {
            let versions = [
                Base,
                Side(MergeSide::Ours),
                Side(MergeSide::Theirs),
                Merged,
            ]
            .map(|v| c.write(v));
            let mut ctx = String::new();
            for (label, v) in ["base", "ours", "theirs", "merged"].iter().zip(&versions) {
                for (path, text) in c.paths().iter().zip(&v.files) {
                    ctx += &format!("--- {path} {label}\n{text}");
                    // The check is silent on a file it can't parse.
                    let parsed = parse_entities(Language::Go, text);
                    prop_assert!(parsed.is_ok(), "{:?}\n{}", parsed, ctx);
                }
                // Only the merge is broken.
                let bad = *label != "merged" && !v.broken.is_empty();
                prop_assert!(!bad, "{label}: {:?}\n{ctx}", v.broken);
            }
            let [base, ours, theirs, merged] = versions.each_ref().map(|v| &v.files[..]);
            let broken = &versions[3].broken;

            // One finding per name and file, for any function that lost it.
            let mut expected: BTreeMap<(&str, &str), Vec<&Break>> = BTreeMap::new();
            for b in broken {
                let path = if c.two_files { PATHS[b.file] } else { "" };
                expected.entry((path, &b.name)).or_default().push(b);
            }
            let found = c.findings([base, ours, theirs, merged]);
            let named: Vec<_> = found
                .iter()
                .map(|f| (f.path.as_deref().unwrap_or(""), f.symbol.as_str()))
                .collect();
            let wanted: Vec<_> = expected.keys().copied().collect();
            prop_assert_eq!(named, wanted, "{:#?}\n{}", found, ctx);
            for (f, breaks) in found.iter().zip(expected.values()) {
                prop_assert_eq!(f.kind, FindingKind::BrokenReference, "{}", ctx);
                let right = breaks.iter().any(|b| {
                    let message = format!(
                        "{} `{}` of `{}` was removed or renamed by {}, ",
                        b.what,
                        b.name,
                        b.function,
                        side_name(b.remover)
                    );
                    f.side == Some(b.remover) && f.message.starts_with(&message)
                });
                prop_assert!(right, "{f:#?}\nwanted one of {breaks:#?}\n{ctx}");
            }

            // Swapping the sides changes nothing but their names.
            let back = c.findings([base, theirs, ours, merged]);
            let mut back: Vec<Finding> = back.into_iter().map(swapped).collect();
            back.sort();
            prop_assert_eq!(&back, &found, "swapped\n{}", ctx);

            // One side equals base, so the merge is the other side. The merged
            // text as that side is a change that broke its own uses.
            for versions in [
                [base, ours, base, ours],
                [base, base, theirs, theirs],
                [base, merged, base, merged],
                [base, base, merged, merged],
            ] {
                let found = c.findings(versions);
                prop_assert!(found.is_empty(), "one-sided: {found:#?}\n{ctx}");
            }

            let near = &versions[3].near;
            near.iter().for_each(|why| bump(&format!("near: {why}")));
            if broken.is_empty() {
                if !near.is_empty() {
                    bump("near miss");
                }
                return Ok(());
            }
            bump("broken");
            let shapes: BTreeSet<_> = broken.iter().map(|b| (b.what, b.shape)).collect();
            for (what, shape) in shapes {
                bump(&format!("broken {what}: {shape}"));
            }
            if expected.len() > 1 {
                bump("several findings");
            }
            if broken.iter().any(|b| b.function.starts_with("T.")) {
                bump("broken in a method");
            }
            if broken.iter().any(|b| b.file == 1) {
                bump("broken in the second file");
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));

    // The generator must reach every shape, not pass vacuously.
    let seen = seen.into_inner();
    eprintln!("{seen:?} of {cases_run}");
    for (what, share) in [
        ("broken", 10),
        ("near miss", 10),
        ("broken local: plain", 10),
        ("broken local: in a literal", 60),
        ("broken label: goto", 60),
        ("broken label: break", 256),
        ("broken label: continue", 256),
        ("broken label: in outer function", 256),
        ("several findings", 60),
        ("broken in a method", 60),
        ("broken in the second file", 60),
        ("near: outer block", 60),
        ("near: other binding", 60),
        ("near: new declaration", 60),
        ("near: package level", 60),
        ("near: import", 128),
        ("near: label", 256),
        ("near: no use", 60),
    ] {
        let n = seen.get(what).copied().unwrap_or(0);
        assert!(n * share >= cases_run, "{what}: only {n} of {cases_run}");
    }
}
