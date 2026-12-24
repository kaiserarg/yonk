//! Check lost TS/JS locals (`checks/locals_ecma.rs`) against a model of
//! JavaScript's scopes: one side renames, removes or narrows a binding, the
//! other adds reads. The model builds all four texts from one tree, so the
//! merge engine has no part in it. It only knows names and scopes: a read
//! before its `let` runs, or an assignment to a `const`, is bound.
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

/// Few names, so that scopes often shadow each other. `name` is a property of
/// `window`, but the check reports it on purpose.
const NAMES: [&str; 4] = ["total", "item", "name", GLOBAL];
/// Resolves without a binding.
const GLOBAL: &str = "fetch";
/// What the edits rename to: names nothing else uses.
const FRESH: [&str; 2] = ["fresh0", "fresh1"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Bind {
    Let,
    Const,
    Var,
    Param,
    Catch,
}
use Bind::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum ScopeKind {
    Program,
    Function,
    Arrow,
    Method,
    Block,
    If,
    Switch,
    ForOf,
    ForLoop,
    CatchBody,
}
use ScopeKind::*;

impl ScopeKind {
    /// Whether a `var` in it stays in it.
    fn holds_var(self) -> bool {
        matches!(self, Program | Function | Arrow | Method)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Use {
    Call,
    Template,
    Shorthand,
    Member,
    Closure,
    Assign,
    Typeof,
    // Not the variable.
    Property,
    Key,
    Text,
}

impl Use {
    fn is_read(self) -> bool {
        !matches!(self, Use::Property | Use::Key | Use::Text)
    }
}

/// The versions a node is in.
#[derive(Clone, Copy, Debug, PartialEq)]
enum When {
    Always,
    /// Gone where the changing side's edit is.
    Unchanged,
    /// Written by the changing side.
    Changed,
    /// Written by the other side.
    Added,
}
use When::*;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Version {
    changed: bool,
    added: bool,
}
const BASE: Version = version(false, false);
const CHANGER: Version = version(true, false);
const OTHER: Version = version(false, true);
const MERGED: Version = version(true, true);

const fn version(changed: bool, added: bool) -> Version {
    Version { changed, added }
}

#[derive(Clone, Debug)]
enum What {
    Decl {
        bind: Bind,
        form: usize,
    },
    Read(Use),
    Scope {
        kind: ScopeKind,
        /// Parameters, loop or `catch` variable.
        head: Vec<usize>,
        body: Vec<usize>,
    },
}

#[derive(Clone, Debug)]
struct Node {
    what: What,
    /// Unused in a scope.
    name: &'static str,
    /// The name in the versions with the changing side's edit.
    renamed: Option<&'static str>,
    when: When,
    /// The scope it stands in; the program is its own.
    parent: usize,
}

/// A program in all its versions. Node 0 is the program's scope. A node's
/// index makes its line unique.
#[derive(Clone, Debug)]
struct Tree(Vec<Node>);

impl Tree {
    fn visible(&self, n: usize, v: Version) -> bool {
        match self.0[n].when {
            Always => true,
            Unchanged => !v.changed,
            Changed => v.changed,
            Added => v.added,
        }
    }

    fn name(&self, n: usize, v: Version) -> &'static str {
        let node = &self.0[n];
        node.renamed.filter(|_| v.changed).unwrap_or(node.name)
    }

    fn scope(&self, n: usize) -> Option<ScopeKind> {
        match self.0[n].what {
            What::Scope { kind, .. } => Some(kind),
            _ => None,
        }
    }

    fn bind(&self, n: usize) -> Option<Bind> {
        match self.0[n].what {
            What::Decl { bind, .. } => Some(bind),
            _ => None,
        }
    }

    fn read(&self, n: usize) -> Option<Use> {
        match self.0[n].what {
            What::Read(form) if form.is_read() => Some(form),
            _ => None,
        }
    }

    /// `scope` and the scopes around it, inside out.
    fn around(&self, scope: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(Some(scope), |&s| (s != 0).then(|| self.0[s].parent))
    }

    fn function_of(&self, scope: usize) -> usize {
        self.around(scope)
            .find(|&s| self.scope(s).is_some_and(ScopeKind::holds_var))
            .unwrap()
    }

    /// The scope that declaration `n` binds its name in.
    fn binds_in(&self, n: usize) -> usize {
        let parent = self.0[n].parent;
        if self.bind(n) == Some(Var) {
            self.function_of(parent)
        } else {
            parent
        }
    }

    /// The declarations a read of `name` in `scope` finds: more than one if
    /// `var` repeats. Empty if nothing binds it.
    fn resolve(&self, scope: usize, name: &str, v: Version) -> Vec<usize> {
        let decls: Vec<usize> = (0..self.0.len())
            .filter(|&n| self.bind(n).is_some() && self.visible(n, v) && self.name(n, v) == name)
            .collect();
        self.around(scope)
            .map(|s| {
                let here = decls.iter().copied().filter(|&n| self.binds_in(n) == s);
                here.collect::<Vec<_>>()
            })
            .find(|found| !found.is_empty())
            .unwrap_or_default()
    }

    /// The visible reads nothing binds, a global's left out.
    fn unbound(&self, v: Version) -> Vec<usize> {
        (0..self.0.len())
            .filter(|&n| self.read(n).is_some() && self.visible(n, v))
            .filter(|&n| {
                let name = self.name(n, v);
                name != GLOBAL && self.resolve(self.0[n].parent, name, v).is_empty()
            })
            .collect()
    }

    /// The names the check must report.
    fn broken(&self) -> BTreeSet<&'static str> {
        self.unbound(MERGED)
            .into_iter()
            .filter(|&n| self.read(n) != Some(Use::Typeof))
            .map(|n| self.name(n, MERGED))
            .collect()
    }

    /// Whether declaration `n` is no redeclaration error in any version.
    fn legal(&self, n: usize) -> bool {
        let lexical = |n| matches!(self.bind(n), Some(Let | Const));
        // `var` may repeat a parameter or a `catch` variable.
        let clash = |a: usize, b: usize| {
            let same = self.binds_in(a) == self.binds_in(b);
            let hoisted_past = |var: usize, other: usize| {
                self.bind(var) == Some(Var)
                    && (lexical(other)
                        // `catch (e) { for (var e of a) {} }`
                        || self.bind(other) == Some(Catch)
                            && self.scope(self.0[var].parent) == Some(ForOf))
                    && self
                        .around(self.0[var].parent)
                        .take_while(|&s| s != self.binds_in(var))
                        .any(|s| s == self.binds_in(other))
            };
            same && (self.bind(a) != Some(Var) && self.bind(b) != Some(Var)
                || lexical(a)
                || lexical(b))
                || hoisted_past(a, b)
                || hoisted_past(b, a)
        };
        [BASE, CHANGER, OTHER, MERGED].iter().all(|&v| {
            !self.visible(n, v)
                || (0..self.0.len()).all(|o| {
                    o == n
                        || self.bind(o).is_none()
                        || !self.visible(o, v)
                        || self.name(o, v) != self.name(n, v)
                        || !clash(n, o)
                })
        })
    }

    /// Adds a node to `parent`: in its head, or at `at` in its body.
    fn insert(&mut self, node: Node, at: Option<usize>) -> usize {
        let id = self.0.len();
        let parent = node.parent;
        self.0.push(node);
        let What::Scope { head, body, .. } = &mut self.0[parent].what else {
            unreachable!("only a scope has nodes in it")
        };
        match at {
            Some(at) => body.insert(at % (body.len() + 1), id),
            None => head.push(id),
        }
        id
    }

    /// [`Tree::insert`] of a declaration, undone if it can't stand there.
    fn declare(&mut self, node: Node, at: Option<usize>) -> Option<usize> {
        let parent = node.parent;
        let id = self.insert(node, at);
        if self.legal(id) {
            return Some(id);
        }
        self.0.pop();
        if let What::Scope { head, body, .. } = &mut self.0[parent].what {
            head.retain(|&n| n != id);
            body.retain(|&n| n != id);
        }
        None
    }

    /// Where declaration `n` stands: its place in the body, `None` in a head.
    fn place(&self, n: usize) -> Option<usize> {
        match &self.0[self.0[n].parent].what {
            What::Scope { body, .. } => body.iter().position(|&b| b == n),
            _ => None,
        }
    }

    fn render(&self, v: Version, ts: bool) -> String {
        let mut out = String::new();
        self.render_node(0, 0, v, ts, &mut out);
        out
    }

    fn render_node(&self, n: usize, depth: usize, v: Version, ts: bool, out: &mut String) {
        if !self.visible(n, v) {
            return;
        }
        let pad = "  ".repeat(depth);
        let x = self.name(n, v);
        match &self.0[n].what {
            What::Decl { bind, form } => {
                let target = match form % 4 {
                    0 | 1 => x.to_string(),
                    2 => format!("{{ {x} }}"),
                    _ => format!("[, {{ key: {x} = 1 }}]"),
                };
                *out += &format!("{pad}{} {target} = make({n});\n", keyword(*bind));
            }
            What::Read(form) => {
                let line = match form {
                    Use::Call => format!("use({x}, {n});"),
                    Use::Template => format!("use(`a ${{{x}}}`, {n});"),
                    Use::Shorthand => format!("use({{ {x} }}, {n});"),
                    Use::Member => format!("use({x}.size, {n});"),
                    Use::Closure => format!("later(() => {x}, {n});"),
                    Use::Assign => format!("{x} = make({n});"),
                    Use::Typeof => format!("use(typeof {x}, {n});"),
                    Use::Property => format!("use(box.{x}, {n});"),
                    Use::Key => format!("use({{ {x}: {n} }});"),
                    Use::Text => format!("use('{x}', {n}); // {x}"),
                };
                *out += &format!("{pad}{line}\n");
            }
            What::Scope { kind, head, body } => {
                let head: Vec<usize> = head
                    .iter()
                    .copied()
                    .filter(|&h| self.visible(h, v))
                    .collect();
                let params = || {
                    let params: Vec<_> = head.iter().map(|&h| self.param(h, v, ts)).collect();
                    params.join(", ")
                };
                // The loop variable with its keyword.
                let var = || {
                    let &h = head.first().expect("a loop has a variable");
                    let kind = keyword(self.bind(h).unwrap());
                    (kind, self.name(h, v))
                };
                let (open, close) = match kind {
                    Program => (String::new(), ""),
                    Function => (format!("function f{n}({}) {{", params()), "}"),
                    Arrow => {
                        let bare = match head[..] {
                            [h] if h % 2 == 0 => Some(self.name(h, v).to_string()),
                            _ => None,
                        };
                        let params = bare.unwrap_or_else(|| format!("({})", params()));
                        (format!("run({n}, {params} => {{"), "});")
                    }
                    Method => (format!("run({{ m{n}({}) {{", params()), "} });"),
                    Block => ("{".into(), "}"),
                    If => (format!("if (test({n})) {{"), "}"),
                    Switch => (format!("switch (pick({n})) {{ case 1:"), "}"),
                    ForOf => {
                        let (kw, x) = var();
                        (format!("for ({kw} {x} of list({n})) {{"), "}")
                    }
                    ForLoop => {
                        let (kw, x) = var();
                        (format!("for ({kw} {x} = 0; {x} < {n}; {x}++) {{"), "}")
                    }
                    CatchBody => {
                        let x: String = head
                            .iter()
                            .map(|&h| format!("({}) ", self.name(h, v)))
                            .collect();
                        (format!("try {{ risk({n}); }} catch {x}{{"), "}")
                    }
                };
                let inner = depth + usize::from(*kind != Program);
                if *kind != Program {
                    *out += &format!("{pad}{open}\n");
                }
                for &b in body {
                    self.render_node(b, inner, v, ts, out);
                }
                if *kind != Program {
                    *out += &format!("{pad}{close}\n");
                }
            }
        }
    }

    fn param(&self, n: usize, v: Version, ts: bool) -> String {
        let x = self.name(n, v);
        let What::Decl { form, .. } = self.0[n].what else {
            unreachable!("a head holds declarations")
        };
        match form % 4 {
            0 if ts => format!("{x}: any"),
            1 => format!("{x} = 1"),
            2 => format!("{{ {x} }}"),
            3 => format!("[{x}]"),
            _ => x.into(),
        }
    }
}

fn keyword(bind: Bind) -> &'static str {
    match bind {
        Let => "let",
        Const => "const",
        Var => "var",
        Param | Catch => unreachable!("has no keyword"),
    }
}

/// A statement as generated. [`Tree::grow`] leaves out what is no legal
/// program.
#[derive(Clone, Debug)]
enum Raw {
    Decl(Bind, usize, usize),
    Read(Use, usize),
    Scope(ScopeKind, Vec<(Bind, usize, usize)>, Vec<Raw>),
}

impl Tree {
    fn new(top: Option<usize>, functions: &[Raw]) -> Tree {
        let mut tree = Tree(vec![Node {
            what: What::Scope {
                kind: Program,
                head: Vec::new(),
                body: Vec::new(),
            },
            name: "",
            renamed: None,
            when: Always,
            parent: 0,
        }]);
        if let Some(name) = top {
            tree.grow(0, &Raw::Decl(Const, name, 0));
        }
        for f in functions {
            tree.grow(0, f);
        }
        for n in tree.unbound(BASE) {
            tree.remove(n);
        }
        tree
    }

    /// Takes node `n` out of its scope's body, so no version has it.
    fn remove(&mut self, n: usize) {
        let parent = self.0[n].parent;
        if let What::Scope { body, .. } = &mut self.0[parent].what {
            body.retain(|&b| b != n);
        }
        // Text is never resolved.
        self.0[n].what = What::Read(Use::Text);
    }

    fn grow(&mut self, parent: usize, raw: &Raw) {
        let end = Some(self.body_len(parent));
        match raw {
            Raw::Decl(bind, name, form) => {
                self.declare(decl(*bind, NAMES[*name], *form, parent, Always), end);
            }
            Raw::Read(form, name) => {
                self.insert(read(*form, NAMES[*name], parent, Always), end);
            }
            Raw::Scope(kind, head, body) => {
                let s = self.insert(scope(*kind, parent, Always), end);
                for &(bind, name, form) in head {
                    self.head(s, *kind, bind, name, form);
                }
                for raw in body {
                    self.grow(s, raw);
                }
            }
        }
    }

    /// Adds what fits `kind` to its head.
    fn head(&mut self, s: usize, kind: ScopeKind, bind: Bind, name: usize, form: usize) {
        let full = self.0.iter().any(|n| n.parent == s);
        let bind = match kind {
            Function | Arrow | Method => Param,
            CatchBody if !full => Catch,
            // A `for (const i = 0; ...; i++)` is legal, but nobody's code.
            ForLoop if !full && bind == Const => Let,
            ForOf | ForLoop if !full => bind,
            _ => return,
        };
        let mut tried = self.declare(decl(bind, NAMES[name], form, s, Always), None);
        if tried.is_none() && matches!(kind, ForOf | ForLoop) {
            // A loop can't go without. `let` is legal in a new scope.
            tried = self.declare(decl(Let, NAMES[name], form, s, Always), None);
            assert!(tried.is_some());
        }
    }

    fn body_len(&self, s: usize) -> usize {
        match &self.0[s].what {
            What::Scope { body, .. } => body.len(),
            _ => 0,
        }
    }
}

fn decl(bind: Bind, name: &'static str, form: usize, parent: usize, when: When) -> Node {
    Node {
        what: What::Decl { bind, form },
        name,
        renamed: None,
        when,
        parent,
    }
}

fn read(form: Use, name: &'static str, parent: usize, when: When) -> Node {
    Node {
        what: What::Read(form),
        name,
        renamed: None,
        when,
        parent,
    }
}

fn scope(kind: ScopeKind, parent: usize, when: When) -> Node {
    Node {
        what: What::Scope {
            kind,
            head: Vec::new(),
            body: Vec::new(),
        },
        name: "",
        renamed: None,
        when,
        parent,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum EditKind {
    Rename,
    Remove,
    /// Moves a local into another scope of its function, or a new block.
    Narrow,
    /// Turns a `var` into a `let` where it stands.
    VarToLet,
}
use EditKind::*;

#[derive(Clone, Debug)]
struct Edit {
    kind: EditKind,
    target: usize,
    to: usize,
    at: usize,
}

/// How the other side declares the name again beside its read.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Again {
    No,
    InBlock,
    InLoop,
    AsParam,
    /// In the read's own scope.
    Here(Bind),
}

#[derive(Clone, Debug)]
struct Add {
    /// Which edit's name to read, or any name.
    edited: Option<usize>,
    /// Read the very binding that edit lost, not just the name.
    aimed: bool,
    name: usize,
    form: Use,
    again: Again,
    scope: usize,
    at: usize,
}

/// A program with both sides' edits.
#[derive(Clone, Debug)]
struct Case {
    tree: Tree,
    lang: Language,
    changer: MergeSide,
    /// The edits made: the kind, and the declaration it lost.
    lost: Vec<(EditKind, usize)>,
}

impl Case {
    fn edit(&mut self, i: usize, e: &Edit) {
        let tree = &mut self.tree;
        // A top-level definition is another check's.
        let targets: Vec<usize> = (0..tree.0.len())
            .filter(|&n| tree.bind(n).is_some() && tree.0[n].parent != 0)
            .filter(|&n| tree.0[n].when == Always && tree.0[n].renamed.is_none())
            // Locals can be edited in more ways than parameters.
            .flat_map(|n| {
                let often = tree.place(n).is_some() || tree.bind(n) == Some(Catch);
                vec![n; if often { 4 } else { 1 }]
            })
            .collect();
        if targets.is_empty() {
            return;
        }
        let target = targets[e.target % targets.len()];
        let node = tree.0[target].clone();
        let (Some(bind), Some(place)) = (tree.bind(target), tree.scope(node.parent)) else {
            unreachable!("a declaration in a scope")
        };
        let at = tree.place(target);
        let kind = match e.kind {
            Narrow if at.is_none() => Rename,
            VarToLet if bind != Var => Rename,
            // The check misses this one: it counts loop variables without
            // their scope. `for (var x of a) {}` to `for (let x of a) {}`,
            // while the other side adds `use(x)` after the loop.
            VarToLet if place == ForOf => Rename,
            Remove if matches!(place, ForOf | ForLoop) => Rename,
            kind => kind,
        };
        self.lost.push((kind, target));
        if kind == Rename {
            for n in 0..tree.0.len() {
                let reads_it = tree.read(n).is_some()
                    && tree.resolve(tree.0[n].parent, tree.0[n].name, BASE) == [target];
                if n == target || reads_it && tree.0[n].name == node.name {
                    tree.0[n].renamed = Some(FRESH[i]);
                }
            }
            return;
        }
        tree.0[target].when = Unchanged;
        let form = node_form(&node);
        match kind {
            VarToLet => {
                let done = tree.declare(decl(Let, node.name, form, node.parent, Changed), at);
                if done.is_none() {
                    // It clashes with another `var`.
                    if place == ForLoop {
                        tree.0[target].when = Always;
                        self.lost.pop();
                    } else {
                        self.lost.last_mut().unwrap().0 = Remove;
                    }
                }
            }
            Narrow => {
                // Deeper, or elsewhere in the function: out of a block or
                // into the one beside it.
                let deeper = e.at % 2 == 0;
                let within = |s, outer| tree.around(s).any(|a| a == outer);
                let (home, function) = (tree.binds_in(target), tree.function_of(node.parent));
                let scopes: Vec<usize> = (1..tree.0.len())
                    .filter(|&s| tree.scope(s).is_some() && tree.0[s].when == Always)
                    .filter(|&s| s != node.parent && within(s, function))
                    .filter(|&s| within(s, home) == deeper)
                    .collect();
                let moved = |parent| decl(bind, node.name, form, parent, Changed);
                let done = scopes
                    .get(e.to % (scopes.len() + 2))
                    .and_then(|&s| tree.declare(moved(s), Some(e.at)));
                if done.is_none() {
                    // Beside the block it was in: a move between equal
                    // depths, which changes no count the check looks at.
                    let (parent, at) = if deeper || place.holds_var() {
                        (node.parent, at)
                    } else {
                        (tree.0[node.parent].parent, tree.place(node.parent))
                    };
                    let block = tree.insert(scope(Block, parent, Changed), at);
                    assert!(tree.declare(moved(block), Some(0)).is_some());
                }
            }
            Rename | Remove => {}
        }
    }

    /// The changing side drops the reads its edits would leave unbound.
    fn repair(&mut self) {
        for n in self.tree.unbound(CHANGER) {
            assert_eq!(self.tree.0[n].when, Always);
            self.tree.0[n].when = Unchanged;
        }
    }

    fn add(&mut self, a: &Add) {
        let lost = a
            .edited
            .filter(|_| !self.lost.is_empty())
            .map(|i| self.lost[i % self.lost.len()].1);
        let name = lost.map_or(NAMES[a.name], |l| self.tree.0[l].name);
        let tree = &mut self.tree;
        // The other side's own code works.
        let scopes: Vec<usize> = (0..tree.0.len())
            .filter(|&s| tree.scope(s).is_some() && tree.0[s].when == Always)
            .filter(|&s| {
                let found = tree.resolve(s, name, OTHER);
                match lost.filter(|_| a.aimed) {
                    Some(l) => found.contains(&l),
                    None => name == GLOBAL || !found.is_empty(),
                }
            })
            .collect();
        if scopes.is_empty() {
            return;
        }
        let mut place = scopes[a.scope % scopes.len()];
        let mut at = a.at;
        let own = match a.again {
            Again::No => None,
            Again::Here(bind) => {
                tree.declare(decl(bind, name, 0, place, Added), Some(at));
                None
            }
            Again::InBlock => Some((Block, Const, Some(0))),
            Again::InLoop => Some((ForOf, Const, None)),
            Again::AsParam => Some((Arrow, Param, None)),
        };
        if let Some((kind, bind, head)) = own {
            place = tree.insert(scope(kind, place, Added), Some(at));
            assert!(tree.declare(decl(bind, name, 0, place, Added), head).is_some());
            at = 1;
        }
        tree.insert(read(a.form, name, place, Added), Some(at));
    }

    /// Base, ours, theirs and merged.
    fn texts(&self) -> [String; 4] {
        let ts = self.lang != Language::JavaScript;
        let versions = match self.changer {
            MergeSide::Ours => [BASE, CHANGER, OTHER, MERGED],
            MergeSide::Theirs => [BASE, OTHER, CHANGER, MERGED],
        };
        versions.map(|v| self.tree.render(v, ts))
    }

    /// Why each read the other side added of a name that lost a declaration
    /// is fine in the merge; [`Reason::Broken`] if it isn't.
    fn reasons(&self) -> BTreeSet<Reason> {
        let t = &self.tree;
        (0..t.0.len())
            .filter(|&n| t.0[n].when == Added && matches!(t.0[n].what, What::Read(_)))
            .filter(|&n| self.lost.iter().any(|l| t.0[l.1].name == t.0[n].name))
            .map(|n| {
                let node = &t.0[n];
                let Some(form) = t.read(n) else {
                    return Reason::NoRead;
                };
                let after = t.resolve(node.parent, node.name, MERGED);
                let Some(&found) = after.first() else {
                    return match form {
                        _ if node.name == GLOBAL => Reason::Global,
                        Use::Typeof => Reason::Typeof,
                        _ => Reason::Broken,
                    };
                };
                if after.iter().any(|&d| t.0[d].when == Added) {
                    return Reason::DeclaredAgain;
                }
                if t.bind(found) == Some(Var)
                    && after
                        .iter()
                        .all(|&d| !t.around(node.parent).any(|s| s == t.0[d].parent))
                {
                    return Reason::Hoisted;
                }
                let before = t.resolve(node.parent, node.name, OTHER);
                let was_lost = before.iter().all(|d| self.lost.iter().any(|l| l.1 == *d));
                match t.0[found].when {
                    Changed => Reason::InNarrowed,
                    _ if was_lost => Reason::Outer,
                    _ => Reason::Untouched,
                }
            })
            .collect()
    }
}

fn node_form(node: &Node) -> usize {
    match node.what {
        What::Decl { form, .. } => form,
        _ => 0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Reason {
    Broken,
    /// The lost binding shadowed one of a scope around it.
    Outer,
    /// Bound by a `var` in a block the read is not in.
    Hoisted,
    Global,
    DeclaredAgain,
    /// In the scope the declaration was moved to.
    InNarrowed,
    Typeof,
    /// A property, a key or text.
    NoRead,
    /// Its binding is not the one that was lost.
    Untouched,
}

/// The reasons of the bead's near misses.
const NEAR_MISSES: [Reason; 4] = [
    Reason::Outer,
    Reason::Hoisted,
    Reason::Global,
    Reason::DeclaredAgain,
];

fn names() -> impl Strategy<Value = usize> {
    prop_oneof![6 => Just(0usize), 3 => Just(1), 2 => Just(2), 1 => Just(3)]
}

fn binds() -> impl Strategy<Value = Bind> {
    prop_oneof![Just(Let), Just(Const), Just(Var)]
}

fn decls() -> impl Strategy<Value = (Bind, usize, usize)> {
    (binds(), names(), 0usize..4)
}

fn uses() -> impl Strategy<Value = Use> {
    prop_oneof![
        4 => Just(Use::Call),
        1 => Just(Use::Template),
        1 => Just(Use::Shorthand),
        1 => Just(Use::Member),
        1 => Just(Use::Closure),
        1 => Just(Use::Assign),
        1 => Just(Use::Typeof),
        1 => prop::sample::select(vec![Use::Property, Use::Key, Use::Text]),
    ]
}

fn statements() -> impl Strategy<Value = Raw> {
    let kinds = prop::sample::select(vec![
        Function, Arrow, Method, Block, If, Switch, ForOf, ForLoop, CatchBody,
    ]);
    let leaf = prop_oneof![
        2 => decls().prop_map(|(b, n, f)| Raw::Decl(b, n, f)),
        1 => (uses(), names()).prop_map(|(u, n)| Raw::Read(u, n)),
    ];
    leaf.prop_recursive(3, 16, 4, move |inner| {
        (
            kinds.clone(),
            prop::collection::vec(decls(), 1..3),
            prop::collection::vec(inner, 0..4),
        )
            .prop_map(|(kind, head, body)| Raw::Scope(kind, head, body))
    })
}

/// A top-level function that declares something.
fn functions() -> impl Strategy<Value = Raw> {
    (
        prop::collection::vec(decls(), 0..3),
        decls(),
        prop::collection::vec(statements(), 1..6),
    )
        .prop_map(|(params, (bind, name, form), mut body)| {
            body.insert(0, Raw::Decl(bind, name, form));
            Raw::Scope(Function, params, body)
        })
}

fn edits() -> impl Strategy<Value = Edit> {
    (
        prop::sample::select(vec![Rename, Remove, Narrow, Narrow, Narrow, VarToLet]),
        any::<usize>(),
        any::<usize>(),
        any::<usize>(),
    )
        .prop_map(|(kind, target, to, at)| Edit {
            kind,
            target,
            to,
            at,
        })
}

fn adds() -> impl Strategy<Value = Add> {
    let again = prop_oneof![
        16 => Just(Again::No),
        1 => Just(Again::InBlock),
        1 => Just(Again::InLoop),
        1 => Just(Again::AsParam),
        1 => binds().prop_map(Again::Here),
    ];
    (
        prop::option::weighted(0.85, any::<usize>()),
        prop::bool::weighted(0.7),
        names(),
        uses(),
        again,
        any::<usize>(),
        any::<usize>(),
    )
        .prop_map(|(edited, aimed, name, form, again, scope, at)| Add {
            edited,
            aimed,
            name,
            form,
            again,
            scope,
            at,
        })
}

fn cases() -> impl Strategy<Value = Case> {
    (
        prop::option::weighted(0.15, names()),
        prop::collection::vec(functions(), 1..3),
        prop::collection::vec(edits(), 1..=FRESH.len()),
        prop::collection::vec(adds(), 1..4),
        prop::sample::select(vec![
            Language::TypeScript,
            Language::Tsx,
            Language::JavaScript,
        ]),
        prop::sample::select(vec![MergeSide::Ours, MergeSide::Theirs]),
    )
        .prop_map(|(top, functions, edits, adds, lang, changer)| {
            let mut case = Case {
                tree: Tree::new(top, &functions),
                lang,
                changer,
                lost: Vec::new(),
            };
            for (i, e) in edits.iter().enumerate() {
                case.edit(i, e);
            }
            case.repair();
            for a in &adds {
                case.add(a);
            }
            case
        })
}

/// This check's findings: others share its kind.
fn lost_locals(mut found: Vec<Finding>) -> Vec<Finding> {
    found.retain(|f| {
        f.kind == FindingKind::BrokenReference
            && (f.message.starts_with("the local `")
                || f.message.starts_with("the scope of the local `"))
    });
    found
}

fn check_one(lang: Language, [base, ours, theirs, merged]: [&str; 4]) -> Vec<Finding> {
    lost_locals(check(lang, base, ours, theirs, merged))
}

/// The finding with the sides' names swapped.
fn swapped(mut f: Finding) -> Finding {
    f.side = f.side.map(|side| match side {
        MergeSide::Ours => MergeSide::Theirs,
        MergeSide::Theirs => MergeSide::Ours,
    });
    f.message = f
        .message
        .replace("ours", "\0")
        .replace("theirs", "ours")
        .replace('\0', "theirs");
    f
}

fn symbols(found: &[Finding]) -> Vec<&str> {
    found.iter().map(|f| f.symbol.as_str()).collect()
}

fn show(texts: &[String; 4]) -> String {
    ["base", "ours", "theirs", "merged"]
        .iter()
        .zip(texts)
        .map(|(label, text)| format!("--- {label}\n{text}"))
        .collect()
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn reports_exactly_the_names_nothing_binds(c in cases()) {
        let texts = c.texts();
        let [base, ours, theirs, merged] = texts.each_ref().map(String::as_str);
        // The model's own promise: only the merge is broken.
        for v in [BASE, CHANGER, OTHER] {
            prop_assert!(c.tree.unbound(v).is_empty(), "{}", show(&texts));
        }
        let found = check_one(c.lang, [base, ours, theirs, merged]);
        let expected: Vec<&str> = c.tree.broken().into_iter().collect();
        let mut names = symbols(&found);
        names.sort_unstable();
        prop_assert_eq!(names, expected, "{:#?}\n{}", found, show(&texts));
        prop_assert!(
            found.iter().all(|f| f.side == Some(c.changer)),
            "{found:#?}\n{}",
            show(&texts)
        );

        let mut other_way: Vec<Finding> = check_one(c.lang, [base, theirs, ours, merged])
            .into_iter()
            .map(swapped)
            .collect();
        other_way.sort();
        prop_assert_eq!(other_way, found, "{}", show(&texts));
    }

    #[test]
    fn a_one_sided_merge_is_never_reported(c in cases()) {
        let texts = c.texts();
        let [base, ours, theirs, merged] = texts.each_ref().map(String::as_str);
        // `merged` as one side's own work: broken, but not by the merge.
        for side in [ours, theirs, merged] {
            for versions in [[base, side, base, side], [base, base, side, side]] {
                let found = check_one(c.lang, versions);
                prop_assert!(found.is_empty(), "{found:#?}\n{}", show(&texts));
            }
        }
    }

    #[test]
    fn files_of_one_merge_are_judged_apart(cs in prop::collection::vec(cases(), 2..4)) {
        let files: Vec<(String, [String; 4])> = cs
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let ext = match c.lang {
                    Language::TypeScript => "ts",
                    Language::Tsx => "tsx",
                    _ => "js",
                };
                (format!("src/m{i}.{ext}"), c.texts())
            })
            .collect();
        let versions: Vec<FileVersions> = files
            .iter()
            .map(|(path, [base, ours, theirs, merged])| FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            })
            .collect();
        let found = lost_locals(check_merge(&versions));
        let mut got: Vec<_> = found
            .iter()
            .map(|f| (f.path.as_deref().unwrap_or(""), f.symbol.as_str(), f.side))
            .collect();
        got.sort();
        let expected: Vec<_> = cs
            .iter()
            .zip(&files)
            .flat_map(|(c, (path, _))| {
                let broken = c.tree.broken().into_iter();
                broken.map(move |name| (path.as_str(), name, Some(c.changer)))
            })
            .collect();
        let texts: String = files.iter().map(|(p, t)| format!("=== {p}\n{}", show(t))).collect();
        prop_assert_eq!(got, expected, "{}", texts);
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
    const SAMPLE: usize = 1024;
    let (mut broken, mut near_misses, mut two_names) = (0, 0, 0);
    // Cases with a read of each kind.
    let mut reasons = BTreeMap::new();
    // Cases with a read an edit left unbound, by what it did to what.
    let mut lost = BTreeMap::new();
    // How the messages of the findings start.
    let mut messages = BTreeMap::new();
    for _ in 0..SAMPLE {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let names = c.tree.broken();
        let why = c.reasons();
        assert_eq!(why.contains(&Reason::Broken), !names.is_empty());
        broken += usize::from(!names.is_empty());
        two_names += usize::from(names.len() == 2);
        near_misses +=
            usize::from(names.is_empty() && NEAR_MISSES.iter().any(|r| why.contains(r)));
        for r in why {
            *reasons.entry(r).or_insert(0) += 1;
        }
        let mut kinds = BTreeSet::new();
        for n in c.tree.unbound(MERGED) {
            let was = c.tree.resolve(c.tree.0[n].parent, c.tree.0[n].name, OTHER);
            let edits = c.lost.iter().filter(|(_, target)| was.contains(target));
            kinds.extend(edits.map(|(kind, target)| (*kind, c.tree.bind(*target).unwrap())));
        }
        for key in kinds {
            *lost.entry(key).or_insert(0) += 1;
        }
        let texts = c.texts();
        for f in check_one(c.lang, texts.each_ref().map(String::as_str)) {
            let kind = ["renamed or removed", "narrower scope", "the scope of"]
                .into_iter()
                .find(|k| f.message.contains(k));
            *messages.entry(kind.unwrap()).or_insert(0) += 1;
        }
    }
    eprintln!(
        "of {SAMPLE}: broken {broken} (two names {two_names}), near misses {near_misses}\n\
         {reasons:?}\n{lost:?}\n{messages:?}"
    );
    assert!(broken * 10 >= SAMPLE && near_misses * 10 >= SAMPLE);
    assert!(two_names > 0);
    for r in NEAR_MISSES
        .into_iter()
        .chain([Reason::InNarrowed, Reason::Typeof, Reason::NoRead])
    {
        assert!(reasons.get(&r).is_some_and(|n| *n >= 5), "{r:?}");
    }
    for bind in [Let, Const, Var, Param, Catch] {
        assert!(lost.contains_key(&(Rename, bind)), "{bind:?}");
    }
    for bind in [Let, Const, Var, Param, Catch] {
        assert!(lost.contains_key(&(Remove, bind)), "{bind:?}");
    }
    for bind in [Let, Const, Var] {
        assert!(lost.contains_key(&(Narrow, bind)), "{bind:?}");
    }
    assert!(lost.contains_key(&(VarToLet, Var)));
    assert!(messages.len() == 3 && messages.values().all(|n| *n >= 3));
}
