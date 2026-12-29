//! Check the Rust locals check (`checks/locals_rust.rs`) against a model of how
//! rustc resolves names (`E0425`, `E0426`): in each function one side renames
//! or removes bindings, and the other adds code written for the old names.
//!
//! The model builds all four versions, so no merge engine is involved. Base and
//! both sides always resolve; only the merged text can have an unbound name.
use std::collections::{BTreeMap, BTreeSet};

use proptest::{
    prelude::*,
    strategy::ValueTree,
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

/// Values, then labels.
const NAMES: [&str; 5] = ["val", "now", "out", "'a", "'b"];
const VALUES: usize = 3;
const PATHS: [&str; 2] = ["src/a.rs", "src/b.rs"];

/// What the generated functions call. `S` has a field and a method for each
/// value name, and `other` a function: none of them binds the plain name.
const HELPERS: &str = "\
#[derive(Clone, Copy)]
pub struct S { val: u8, now: u8, out: u8 }
impl S {
    fn val(&self) {}
    fn now(&self) {}
    fn out(&self) {}
}
mod other {
    pub fn val() {}
    pub fn now() {}
    pub fn out() {}
}
fn s() -> S { S { val: 1, now: 1, out: 1 } }
fn one<T>(_: T) {}
fn ok<T>(_: T) -> bool { true }
fn cond() -> bool { true }
fn opt<T>(t: T) -> Option<T> { Some(t) }
fn list<T>(t: T) -> Vec<T> { vec![t] }
fn pairs<T>(t: T) -> Vec<(u8, T)> { vec![(1, t)] }
fn run(_: impl FnMut(u8)) {}
fn run_pair(_: impl FnMut((u8, u8))) {}
";

/// What binds a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Source {
    Param,
    Let,
    Closure,
    Match,
    IfLet,
    WhileLet,
    For,
    /// A parameter of a function inside the function.
    InnerFn,
    LoopLabel,
    BlockLabel,
    Const,
    Static,
    Fn,
}
use Source::*;

const LOCALS: [Source; 10] = [
    Param, Let, Closure, Match, IfLet, WhileLet, For, InnerFn, LoopLabel, BlockLabel,
];
const ITEMS: [Source; 3] = [Const, Static, Fn];

impl Source {
    fn is_item(self) -> bool {
        ITEMS.contains(&self)
    }

    /// The item called `name`.
    fn item(self, name: usize) -> String {
        let name = NAMES[name];
        match self {
            Const => format!("const {name}: u8 = 1;"),
            Static => format!("static {name}: u8 = 1;"),
            _ => format!("fn {name}() {{}}"),
        }
    }
}

/// What the changing side does to a binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Touch {
    Keep,
    Rename,
    Remove,
}

#[derive(Clone, Copy, Debug)]
struct Binder {
    id: usize,
    name: usize,
    touch: Touch,
}

/// Which edits a version of a function has.
#[derive(Clone, Copy, Debug)]
struct View {
    changed: bool,
    added: bool,
}

impl Binder {
    fn dropped(self, view: View) -> bool {
        view.changed && self.touch != Touch::Keep
    }

    /// Its name in `view`; `None` if it is removed.
    fn text(self, view: View) -> Option<String> {
        let name = NAMES[self.name];
        match self.touch {
            Touch::Rename if view.changed => Some(format!("{name}_{}", self.id)),
            Touch::Remove if view.changed => None,
            _ => Some(name.into()),
        }
    }

    /// The pattern `form` that binds it. The last is only for a struct `S`.
    fn pattern(self, form: usize, view: View) -> String {
        let name = NAMES[self.name];
        let text = self.text(view);
        let plain = text.clone().unwrap_or("_".into());
        match (form, text) {
            (MUT, Some(t)) => format!("mut {t}"),
            (CAPTURE, Some(t)) => format!("{t} @ 1..=9"),
            (CAPTURE, None) => "1..=9".into(),
            (FIELD, Some(t)) if t == name => format!("S {{ {t}, .. }}"),
            (FIELD, _) => format!("S {{ {name}: {plain}, .. }}"),
            _ => plain,
        }
    }
}

const MUT: usize = 1;
const CAPTURE: usize = 2;
const FIELD: usize = 3;

/// A use of a value or a jump to a label.
#[derive(Clone, Copy, Debug)]
struct Use {
    name: usize,
    form: usize,
    /// In base code, the local it means. The changing side keeps them in step;
    /// code the other side adds knows nothing of the change.
    to: Option<Binder>,
}

impl Use {
    fn dropped(self, view: View) -> bool {
        self.to.is_some_and(|b| b.dropped(view))
    }

    fn value(self, view: View) -> String {
        match self.to {
            Some(b) => b.text(view).unwrap_or("0".into()),
            None => NAMES[self.name].into(),
        }
    }

    fn statement(self, view: View) -> String {
        let name = NAMES[self.name];
        let t = self.value(view);
        if self.name >= VALUES {
            let jump = match (self.dropped(view), t.as_str()) {
                (true, "0") => "return".into(),
                _ if self.form == CONTINUE => format!("continue {t}"),
                _ => format!("break {t}"),
            };
            return match self.form {
                0 => format!("match cond() {{ true => {jump}, _ => {{}} }}"),
                _ => format!("if cond() {{ {jump}; }}"),
            };
        }
        match self.form {
            0 => format!("one({t});"),
            1 => format!("let _ = &{t};"),
            2 => format!("println!(\"{{}}\", {t});"),
            3 if t == "0" => "println!(\"0\");".into(),
            3 => format!("println!(\"{{{t}}}\");"),
            4 if t == name => format!("one(S {{ {t}, ..s() }});"),
            4 => format!("one(S {{ {name}: {t}, ..s() }});"),
            5 => format!("assert!(ok({t}), \"m\");"),
            6 => format!("run(|z| one((z, {t})));"),
            _ => format!("one(vec![{t}]);"),
        }
    }
}

const USE_FORMS: usize = 8;
const JUMP_FORMS: usize = 3;
const CONTINUE: usize = 2;

/// Code with the word `name` in it that uses no local.
fn mention(name: usize, form: usize) -> String {
    let n = NAMES[name];
    match form {
        0 => format!("one(s().{n});"),
        1 => format!("s().{n}();"),
        2 => format!("one(S {{ {n}: 1, ..s() }});"),
        3 => format!("S::{n}(&s());"),
        4 => format!("one(\"{n}\"); // {n}"),
        5 => format!("println!(\"{{{n}}}\", {n} = 1);"),
        6 => format!("println!(\"{{}}\", s().{n});"),
        _ => format!("other::{n}();"),
    }
}

const MENTION_FORMS: usize = 8;

#[derive(Clone, Debug)]
enum Stmt {
    Use(Use),
    Mention {
        name: usize,
        form: usize,
    },
    Let {
        binder: Binder,
        form: usize,
        init: Option<Use>,
    },
    /// A scope with a binding: a closure, a pattern, an inner function or a
    /// label.
    Scope {
        kind: Source,
        binder: Binder,
        form: usize,
        /// In the value matched or iterated over, outside the scope.
        head: Option<Use>,
        body: Vec<Node>,
        /// The `else` or the other arm.
        other: Vec<Node>,
    },
    Block {
        item: Option<(Source, usize)>,
        body: Vec<Node>,
    },
}

#[derive(Clone, Debug)]
struct Node {
    /// By the side that does not change the bindings.
    added: bool,
    stmt: Stmt,
}

/// A binding in scope.
#[derive(Clone, Copy, Debug)]
struct Entry {
    name: usize,
    source: Source,
    added: bool,
    /// `None` for an item.
    binder: Option<Binder>,
    /// A local of the function around an inner one, or a label outside a
    /// closure. It still hides what is further out, but a use of it is an error
    /// (`E0434`, `E0767`).
    blocked: bool,
}

/// The bindings around a statement, innermost last.
#[derive(Clone, Debug, Default)]
struct Env(Vec<Entry>);

impl Env {
    fn find(&self, name: usize) -> Option<Entry> {
        let entry = self.0.iter().rev().find(|e| e.name == name);
        entry.filter(|e| !e.blocked).copied()
    }

    /// Enter the body of `kind`: an inner function can use no locals, and
    /// neither it nor a closure a label.
    fn enter(&mut self, kind: Source) {
        for e in &mut self.0 {
            e.blocked |= match kind {
                InnerFn => !e.source.is_item(),
                Closure => e.name >= VALUES,
                _ => false,
            };
        }
    }

    fn bind(&mut self, binder: Binder, source: Source, added: bool) {
        self.0.push(Entry {
            name: binder.name,
            source,
            added,
            binder: Some(binder),
            blocked: false,
        });
    }

    fn item(&mut self, (source, name): (Source, usize), added: bool) {
        self.0.push(Entry {
            name,
            source,
            added,
            binder: None,
            blocked: false,
        });
    }
}

#[derive(Clone, Copy, Debug)]
enum Place {
    File,
    Impl,
    Trait,
    Mod,
}

#[derive(Clone, Debug)]
struct Function {
    name: &'static str,
    place: Place,
    /// The side that renames and removes; the other one adds.
    changer: MergeSide,
    params: Vec<Binder>,
    body: Vec<Node>,
}

/// An item next to the functions.
#[derive(Clone, Copy, Debug)]
struct Global {
    source: Source,
    name: usize,
    /// The side that adds it; `None` if it is in base.
    by: Option<MergeSide>,
}

#[derive(Clone, Debug)]
struct File {
    global: Option<Global>,
    functions: Vec<Function>,
}

/// Builds functions out of random bytes. Base and each side resolve by
/// construction: a use picks its name from what is in scope.
struct Builder {
    tape: std::vec::IntoIter<u8>,
    next_id: usize,
    env: Env,
    /// A constant of this name comes with the change. rustc allows no local of
    /// that name next to it (`E0530`), so the changing side drops them all ...
    drop_all: Option<usize>,
    /// ... and nobody else may bind it.
    banned: Option<usize>,
    /// A function of this name in the merged file.
    global_fn: Option<usize>,
    /// The kinds of the next scopes, last first.
    plan: Vec<Source>,
}

impl Builder {
    fn pick(&mut self, n: usize) -> usize {
        usize::from(self.tape.next().unwrap_or(0)) % n
    }

    fn file(&mut self) -> File {
        let sides = [MergeSide::Ours, MergeSide::Theirs];
        let global = (self.pick(3) == 1).then(|| {
            let source = ITEMS[self.pick(3)];
            let by = sides[self.pick(2)];
            Global {
                source,
                name: self.pick(VALUES),
                by: (source != Fn || self.pick(2) == 0).then_some(by),
            }
        });
        let names = ["first", "second"];
        let n = 1 + self.pick(2);
        let functions = names[..n]
            .iter()
            .map(|name| self.function(name, global, sides[self.tape.len() % 2]))
            .collect();
        File { global, functions }
    }

    fn function(
        &mut self,
        name: &'static str,
        global: Option<Global>,
        changer: MergeSide,
    ) -> Function {
        self.env = Env::default();
        (self.drop_all, self.banned) = (None, None);
        self.global_fn = global.filter(|g| g.source == Fn).map(|g| g.name);
        if let Some(g) = global {
            if g.source != Fn {
                self.banned = Some(g.name);
                self.drop_all = (g.by == Some(changer)).then_some(g.name);
            } else if g.by != Some(changer) {
                // In base, or from the side that adds the uses.
                self.env.item((g.source, g.name), g.by.is_some());
            }
        }
        let place = [Place::File, Place::Impl, Place::Trait, Place::Mod][self.pick(4)];
        let mut params: Vec<Binder> = Vec::new();
        for _ in 0..self.pick(3) {
            let binder = self.binder(false, false);
            // The same name twice is an error (`E0415`).
            if let Some(b) = binder.filter(|b| params.iter().all(|p| p.name != b.name)) {
                params.push(b);
            }
        }
        for p in &params {
            self.env.bind(*p, Param, false);
        }
        // A label in a closure or an inner function in a label, which chance
        // seldom gives.
        self.plan = match self.pick(12) {
            1 => vec![LoopLabel, Closure, LoopLabel],
            2 => vec![BlockLabel, InnerFn, LoopLabel],
            _ => Vec::new(),
        };
        Function {
            name,
            place,
            changer,
            params,
            body: self.body(3, false),
        }
    }

    fn binder(&mut self, label: bool, added: bool) -> Option<Binder> {
        // Mostly the same label, so that they nest.
        let start = self.pick(if label { 4 } else { VALUES }) / if label { 3 } else { 1 };
        let touch = match self.pick(5) {
            0 => Touch::Rename,
            1 => Touch::Remove,
            _ => Touch::Keep,
        };
        let pool = if label {
            VALUES..NAMES.len()
        } else {
            0..VALUES
        };
        let free = |name: &usize| {
            let constant = |e: &Entry| e.name == *name && matches!(e.source, Const | Static);
            let banned = self.banned == Some(*name) && (added || self.drop_all != Some(*name));
            !banned && !self.env.0.iter().any(constant)
        };
        let len = pool.len();
        let name = pool.cycle().skip(start).take(len).find(free)?;
        self.next_id += 1;
        Some(Binder {
            id: self.next_id,
            name,
            touch: match touch {
                _ if added => Touch::Keep,
                Touch::Keep if self.drop_all == Some(name) => Touch::Rename,
                touch => touch,
            },
        })
    }

    /// A use of something in scope, for the added code preferably of a binding
    /// that the other side drops.
    fn usage(&mut self, label: bool, added: bool) -> Option<Use> {
        let names = if label {
            VALUES..NAMES.len()
        } else {
            0..VALUES
        };
        let mut seen: Vec<Entry> = names
            .filter_map(|name| {
                // It must resolve with the added code around it, too.
                let entry = self.env.find(name)?;
                if added {
                    return (!self.is_missed(name)).then_some(entry);
                }
                let mut base = self.env.0.iter().rev().filter(|e| !e.added);
                base.find(|e| e.name == name).filter(|e| !e.blocked).copied()
            })
            .collect();
        let dropped = |e: &Entry| e.binder.is_some_and(|b| b.touch != Touch::Keep);
        if added && seen.iter().any(dropped) && self.pick(2) == 0 {
            seen.retain(dropped);
        }
        if seen.is_empty() {
            return None;
        }
        let entry = seen[self.pick(seen.len())];
        let mut form = self.pick(if label { JUMP_FORMS } else { USE_FORMS });
        // No `continue` to a block (`E0696`), whichever label it ends up at.
        let block = |e: &Entry| e.name == entry.name && e.source == BlockLabel;
        if label && form == CONTINUE && self.env.0.iter().any(block) {
            form = 0;
        }
        Some(Use {
            name: entry.name,
            form,
            to: entry.binder.filter(|_| !added),
        })
    }

    /// Whether the merged text has a break here that the check misses if the
    /// added code uses `name`: in an inner function, the name of both a local of
    /// the outer function (`E0434`) and an item. The check takes it for the item.
    fn is_missed(&self, name: usize) -> bool {
        let kept = |e: &&Entry| e.binder.map_or(true, |b| b.touch == Touch::Keep);
        let mut merged = self.env.0.iter().rev().filter(|e| e.name == name);
        let item = self.global_fn == Some(name) || merged.clone().any(|e| e.source.is_item());
        item && merged.find(kept).is_some_and(|e| e.blocked)
    }

    fn body(&mut self, depth: usize, added: bool) -> Vec<Node> {
        let outer = self.env.clone();
        let mut nodes = Vec::new();
        for _ in 0..1 + self.pick(3) {
            nodes.push(self.node(depth, added));
            if !added && self.pick(3) == 0 {
                nodes.push(self.node(depth.min(1), true));
            }
        }
        self.env = outer;
        nodes
    }

    fn node(&mut self, depth: usize, added: bool) -> Node {
        let stmt = match self.pick(10) {
            _ if depth > 0 && !added && !self.plan.is_empty() => self.scope(depth - 1, added),
            0 | 1 => self.usage(false, added).map(Stmt::Use),
            // Outside of a label, a use of a value.
            2 | 3 => self
                .usage(true, added)
                .or_else(|| self.usage(false, added))
                .map(Stmt::Use),
            4 | 5 => self.local(added),
            6..=8 if depth > 0 => self.scope(depth - 1, added),
            9 if depth > 0 => Some(self.block(depth - 1, added)),
            _ => None,
        };
        let stmt = stmt.unwrap_or_else(|| Stmt::Mention {
            name: self.pick(VALUES),
            form: self.pick(MENTION_FORMS),
        });
        Node { added, stmt }
    }

    fn local(&mut self, added: bool) -> Option<Stmt> {
        let init = (self.pick(2) == 0)
            .then(|| self.usage(false, added))
            .flatten();
        let binder = self.binder(false, added)?;
        self.env.bind(binder, Let, added);
        Some(Stmt::Let {
            binder,
            form: self.pick(LET_FORMS),
            init,
        })
    }

    fn scope(&mut self, depth: usize, added: bool) -> Option<Stmt> {
        // Labels only bind for the few jumps inside: more of them.
        let planned = if added { None } else { self.plan.pop() };
        let last = planned.is_some() && self.plan.is_empty();
        let kind = match self.pick(12) {
            _ if planned.is_some() => planned?,
            i @ 0..=7 => LOCALS[2 + i],
            i if i % 2 == 0 => LoopLabel,
            _ => BlockLabel,
        };
        let label = matches!(kind, LoopLabel | BlockLabel);
        let has_head = matches!(kind, Match | IfLet | WhileLet | For) && self.pick(2) == 0;
        let head = has_head.then(|| self.usage(false, added)).flatten();
        let has_other = matches!(kind, Match | IfLet) && self.pick(2) == 0;
        let other = if has_other {
            self.body(depth, added)
        } else {
            Vec::new()
        };
        let binder = self.binder(label, added)?;
        let form = self.pick(6);
        let outer = self.env.clone();
        self.env.enter(kind);
        self.env.bind(binder, kind, added);
        let mut body = self.body(depth, added);
        if last {
            let jump = self.usage(true, true).map(Stmt::Use);
            body.extend(jump.map(|stmt| Node { added: true, stmt }));
        }
        self.env = outer;
        Some(Stmt::Scope {
            kind,
            binder,
            form,
            head,
            body,
            other,
        })
    }

    fn block(&mut self, depth: usize, added: bool) -> Stmt {
        let item = (self.pick(4) > 0).then(|| (ITEMS[self.pick(3)], self.pick(VALUES)));
        let outer = self.env.clone();
        if let Some(item) = item {
            self.env.item(item, added);
        }
        let body = self.body(depth, added);
        self.env = outer;
        Stmt::Block { item, body }
    }
}

const LET_FORMS: usize = 8;

/// The text of a function, line by line.
struct Printer {
    text: String,
    depth: usize,
    view: View,
}

impl Printer {
    fn line(&mut self, line: &str) {
        self.text += &"    ".repeat(self.depth);
        self.text += line;
        self.text.push('\n');
    }

    fn nested(&mut self, open: &str, body: &[Node], close: &str) {
        self.line(open);
        self.depth += 1;
        self.body(body);
        self.depth -= 1;
        self.line(close);
    }

    fn body(&mut self, nodes: &[Node]) {
        let added = self.view.added;
        for n in nodes.iter().filter(|n| added || !n.added) {
            self.statement(&n.stmt);
        }
    }

    fn statement(&mut self, stmt: &Stmt) {
        let view = self.view;
        let value = |u: &Option<Use>| u.map_or("1".into(), |u| u.value(view));
        match stmt {
            Stmt::Use(u) => self.line(&u.statement(view)),
            Stmt::Mention { name, form } => self.line(&mention(*name, *form)),
            Stmt::Let { binder, form, init } => {
                let (name, v) = (NAMES[binder.name], value(init));
                let p = |form| binder.pattern(form, view);
                let line = match *form {
                    // Removed with its initializer.
                    0 if binder.text(view).is_none() => return,
                    MUT => format!("let {} = {v};", p(MUT)),
                    CAPTURE => format!("let {} = {v} else {{ return }};", p(CAPTURE)),
                    FIELD => format!("let {} = (S {{ {name}: {v}, ..s() }});", p(FIELD)),
                    4 => format!("let ({}, _) = ({v}, 1);", p(0)),
                    5 => format!("let Some({}) = opt({v}) else {{ return }};", p(0)),
                    6 => format!("let {}: u8 = {v};", p(0)),
                    _ => format!("let {} = {v};", p(0)),
                };
                self.line(&line);
            }
            Stmt::Scope {
                kind,
                binder,
                form,
                head,
                body,
                other,
            } => {
                let (p, v) = (binder.pattern(*form % 3, view), value(head));
                let plain = binder.pattern(0, view);
                match kind {
                    Closure => {
                        let open = match form {
                            0 | 1 => format!("run(|{plain}| {{"),
                            2 | 3 => format!("run(|{plain}: u8| {{"),
                            _ => format!("run_pair(|(_, {plain})| {{"),
                        };
                        self.nested(&open, body, "});");
                    }
                    Match => {
                        let guard = match binder.text(view) {
                            Some(t) if *form > 2 => format!(" if ok({t})"),
                            _ => String::new(),
                        };
                        self.line(&format!("match opt({v}) {{"));
                        self.depth += 1;
                        self.nested(&format!("Some({p}){guard} => {{"), body, "}");
                        self.nested("_ => {", other, "}");
                        self.depth -= 1;
                        self.line("}");
                    }
                    IfLet => {
                        self.nested(&format!("if let Some({p}) = opt({v}) {{"), body, "}");
                        if !other.is_empty() {
                            self.text.pop();
                            self.text += " else {\n";
                            self.depth += 1;
                            self.body(other);
                            self.depth -= 1;
                            self.line("}");
                        }
                    }
                    WhileLet => {
                        self.nested(&format!("while let Some({p}) = opt({v}) {{"), body, "}");
                    }
                    For => {
                        let open = match form % 2 {
                            0 => format!("for {plain} in list({v}) {{"),
                            _ => format!("for (_, {plain}) in pairs({v}) {{"),
                        };
                        self.nested(&open, body, "}");
                    }
                    InnerFn => {
                        self.nested(&format!("fn inner{}({plain}: u8) {{", binder.id), body, "}");
                    }
                    _ => {
                        let label = binder.text(view).map_or(String::new(), |t| t + ": ");
                        let open = match (kind, form % 3) {
                            (BlockLabel, _) => "{",
                            (_, 0) => "loop {",
                            (_, 1) => "while cond() {",
                            _ => "for _ in list(1) {",
                        };
                        self.nested(&(label + open), body, "}");
                    }
                }
            }
            Stmt::Block { item, body } => {
                self.line("{");
                self.depth += 1;
                if let Some((source, name)) = item {
                    self.line(&source.item(*name));
                }
                self.body(body);
                self.depth -= 1;
                self.line("}");
            }
        }
    }
}

/// How one use resolves in a version: to nothing, or to a binding.
struct Resolved {
    name: usize,
    added: bool,
    to: Option<Entry>,
    /// It names something it can't use from there: see [`Entry::blocked`].
    blocked: bool,
}

/// The model of rustc's name resolution.
struct Resolver {
    view: View,
    env: Env,
    uses: Vec<Resolved>,
}

impl Resolver {
    fn usage(&mut self, u: Use, added: bool) {
        // Kept in step with its binding.
        if !u.dropped(self.view) {
            self.uses.push(Resolved {
                name: u.name,
                added,
                to: self.env.find(u.name),
                blocked: self.env.0.iter().rfind(|e| e.name == u.name).is_some_and(|e| e.blocked),
            });
        }
    }

    fn bind(&mut self, binder: Binder, source: Source, added: bool) {
        if !binder.dropped(self.view) {
            self.env.bind(binder, source, added);
        }
    }

    fn body(&mut self, nodes: &[Node]) {
        let outer = self.env.clone();
        for n in nodes {
            if n.added && !self.view.added {
                continue;
            }
            match &n.stmt {
                Stmt::Use(u) => self.usage(*u, n.added),
                Stmt::Mention { .. } => {}
                Stmt::Let { binder, init, .. } => {
                    init.iter().for_each(|u| self.usage(*u, n.added));
                    self.bind(*binder, Let, n.added);
                }
                Stmt::Scope {
                    kind,
                    binder,
                    head,
                    body,
                    other,
                    ..
                } => {
                    head.iter().for_each(|u| self.usage(*u, n.added));
                    self.body(other);
                    let around = self.env.clone();
                    self.env.enter(*kind);
                    self.bind(*binder, *kind, n.added);
                    self.body(body);
                    self.env = around;
                }
                Stmt::Block { item, body } => {
                    let around = self.env.clone();
                    item.iter().for_each(|i| self.env.item(*i, n.added));
                    self.body(body);
                    self.env = around;
                }
            }
        }
        self.env = outer;
    }
}

/// Call `visit` with every node of `nodes`.
fn walk(nodes: &[Node], visit: &mut impl FnMut(&Node)) {
    for n in nodes {
        visit(n);
        match &n.stmt {
            Stmt::Scope { body, other, .. } => {
                walk(body, visit);
                walk(other, visit);
            }
            Stmt::Block { body, .. } => walk(body, visit),
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    Side(MergeSide),
    Merged,
}
use Version::*;

const VERSIONS: [Version; 4] = [
    Base,
    Side(MergeSide::Ours),
    Side(MergeSide::Theirs),
    Merged,
];

impl Function {
    fn view(&self, version: Version) -> View {
        let has = |changer: bool| match version {
            Base => false,
            Side(s) => (s == self.changer) == changer,
            Merged => true,
        };
        View {
            changed: has(true),
            added: has(false),
        }
    }

    fn render(&self, version: Version) -> String {
        let view = self.view(version);
        let (depth, open) = match self.place {
            Place::File => (0, String::new()),
            Place::Impl => (1, "impl S {\n".into()),
            Place::Trait => (1, format!("trait {} {{\n", self.name.to_uppercase())),
            Place::Mod => (1, format!("mod in_{} {{\n    use super::*;\n", self.name)),
        };
        let mut out = Printer {
            text: open,
            depth,
            view,
        };
        let params: Vec<_> = self
            .params
            .iter()
            .map(|p| format!("{}: u8", p.pattern(0, view)))
            .collect();
        let head = format!("fn {}({}) {{", self.name, params.join(", "));
        out.nested(&head, &self.body, "}");
        if depth > 0 {
            out.text += "}\n";
        }
        out.text
    }

    fn resolve(&self, global: Option<Global>, version: Version) -> Vec<Resolved> {
        let mut r = Resolver {
            view: self.view(version),
            env: Env::default(),
            uses: Vec::new(),
        };
        if let Some(g) = global.filter(|g| g.exists(version)) {
            r.env.item((g.source, g.name), false);
        }
        for p in &self.params {
            r.bind(*p, Param, false);
        }
        r.body(&self.body);
        r.uses
    }

    /// The names of the bindings that the changing side drops.
    fn dropped(&self) -> BTreeSet<usize> {
        let mut binders = self.params.clone();
        walk(&self.body, &mut |n| match &n.stmt {
            Stmt::Let { binder, .. } | Stmt::Scope { binder, .. } => binders.push(*binder),
            _ => {}
        });
        binders.retain(|b| b.touch != Touch::Keep);
        binders.iter().map(|b| b.name).collect()
    }

    /// The names the added code has in a field, a method, a path or a text.
    fn mentions(&self) -> BTreeSet<usize> {
        let mut names = BTreeSet::new();
        walk(&self.body, &mut |n| {
            if let (true, Stmt::Mention { name, .. }) = (n.added, &n.stmt) {
                names.insert(*name);
            }
        });
        names
    }
}

impl Global {
    fn exists(self, version: Version) -> bool {
        match version {
            Base => self.by.is_none(),
            Side(s) => self.by.map_or(true, |by| by == s),
            Merged => true,
        }
    }
}

/// A finding the check must have.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Expected {
    path: &'static str,
    symbol: &'static str,
    side: MergeSide,
    function: &'static str,
    uses: usize,
}

impl Expected {
    fn is(&self, f: &Finding) -> bool {
        let uses = match self.uses {
            1 => "has 1 use of it".into(),
            n => format!("has {n} uses of it"),
        };
        f.kind == FindingKind::BrokenReference
            && f.symbol == self.symbol
            && f.side == Some(self.side)
            && f.message.contains(&format!("`{}`", self.symbol))
            && f.message.contains(&format!("function `{}`", self.function))
            && f.message.contains(&uses)
    }
}

impl File {
    fn render(&self, version: Version) -> String {
        let mut out = String::from(HELPERS);
        if let Some(g) = self.global.filter(|g| g.exists(version)) {
            out += &g.source.item(g.name);
            out.push('\n');
        }
        for f in &self.functions {
            out += &f.render(version);
        }
        out
    }

    /// The uses of `version` that nothing binds: per function and name.
    fn unbound(&self, path: &'static str, version: Version) -> Vec<Expected> {
        let mut out = Vec::new();
        for f in &self.functions {
            let mut counts = BTreeMap::new();
            for u in f.resolve(self.global, version) {
                *counts.entry(u.name).or_insert(0) += usize::from(u.to.is_none());
            }
            let counts = counts.into_iter().filter(|(_, n)| *n > 0);
            out.extend(counts.map(|(name, uses)| Expected {
                path,
                symbol: NAMES[name],
                side: f.changer,
                function: f.name,
                uses,
            }));
        }
        out.sort();
        out
    }
}

#[derive(Clone, Debug)]
struct Case {
    files: Vec<File>,
}

fn cases() -> impl Strategy<Value = Case> {
    let tape = prop::collection::vec(any::<u8>(), 20..130);
    prop::collection::vec(tape, 1..=2).prop_map(|tapes| Case {
        files: tapes
            .into_iter()
            .map(|tape| {
                let mut builder = Builder {
                    tape: tape.into_iter(),
                    next_id: 0,
                    env: Env::default(),
                    drop_all: None,
                    banned: None,
                    global_fn: None,
                    plan: Vec::new(),
                };
                builder.file()
            })
            .collect(),
    })
}

type Texts = [String; 4];

impl Case {
    /// Each file as base, ours, theirs and merged.
    fn texts(&self) -> Vec<Texts> {
        let render = |f: &File| VERSIONS.map(|v| f.render(v));
        self.files.iter().map(render).collect()
    }

    fn unbound(&self, version: Version) -> Vec<Expected> {
        let files = self.files.iter().zip(PATHS);
        files.flat_map(|(f, p)| f.unbound(p, version)).collect()
    }
}

/// The findings of a merge of all files, with the versions in the order `pick`.
fn merge(texts: &[Texts], pick: [usize; 4]) -> Vec<Finding> {
    let files: Vec<_> = texts
        .iter()
        .zip(PATHS)
        .map(|(t, path)| {
            let [base, ours, theirs, merged] = pick.map(|v| t[v].as_str());
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    breaks(check_merge(&files))
}

/// Without the note that both sides edited a function, which says nothing about
/// its names.
fn breaks(mut found: Vec<Finding>) -> Vec<Finding> {
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

/// `f` as it reads with ours and theirs swapped.
fn swapped(mut f: Finding) -> Finding {
    f.side = f.side.map(|s| match s {
        MergeSide::Ours => MergeSide::Theirs,
        MergeSide::Theirs => MergeSide::Ours,
    });
    f.message = f
        .message
        .replace("in ours", "in \0")
        .replace("in theirs", "in ours")
        .replace("in \0", "in theirs");
    f
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn reports_exactly_the_unbound_names(c in cases()) {
        let texts = c.texts();
        for v in &VERSIONS[..3] {
            prop_assert_eq!(c.unbound(*v), vec![], "generator: {:?}\n{:#?}", v, texts);
        }
        let rust = Language::from_path("x.rs".as_ref()).expect("rust is built in");
        let found = merge(&texts, [0, 1, 2, 3]);
        let expected = c.unbound(Merged);
        let mut ctx = format!("expected {expected:#?}\nfound {found:#?}\n");
        for (t, path) in texts.iter().zip(PATHS) {
            // It has every statement of the other versions.
            prop_assert!(parse_entities(rust, &t[3]).is_ok(), "{}", t[3]);
            for (text, version) in t.iter().zip(VERSIONS) {
                let own = text.strip_prefix(HELPERS).unwrap_or(text);
                ctx += &format!("--- {path} {version:?}\n{own}");
            }
        }

        // Nothing else is wrong with these merges, so no check reports any
        // other break. Both lists are in the order of `Expected`'s fields.
        prop_assert_eq!(found.len(), expected.len(), "{}", ctx);
        for (f, e) in found.iter().zip(&expected) {
            prop_assert!(f.path.as_deref() == Some(e.path) && e.is(f), "{:?}\n{}", e, ctx);
        }

        let mut other: Vec<_> = merge(&texts, [0, 2, 1, 3]).into_iter().map(swapped).collect();
        other.sort();
        prop_assert_eq!(&other, &found, "swapped sides\n{}", ctx);

        // The first file alone, through the other entry point.
        let [base, ours, theirs, merged] = &texts[0];
        let mut single = breaks(check(rust, base, ours, theirs, merged));
        single.iter_mut().for_each(|f| f.path = Some(PATHS[0].into()));
        let first = found.iter().filter(|f| f.path.as_deref() == Some(PATHS[0]));
        prop_assert!(first.eq(&single), "single file: {:#?}\n{}", single, ctx);

        for one_sided in [[0, 1, 0, 1], [0, 0, 2, 2]] {
            let found = merge(&texts, one_sided);
            prop_assert!(found.is_empty(), "{:?}: {:#?}\n{}", one_sided, found, ctx);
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
    let (mut broken, mut near_misses) = (0, 0);
    // Broken uses, by the binding they were written for and what became of it.
    let mut lost: BTreeMap<(Source, Touch), usize> = BTreeMap::new();
    // Uses written for a dropped binding that find another one: by its kind and
    // whether it is new.
    let mut saved: BTreeMap<(Source, bool), usize> = BTreeMap::new();
    // Uses of the added code's own bindings and items with a dropped name.
    let mut own: BTreeMap<Source, usize> = BTreeMap::new();
    // Broken uses of a local or a label from outside the inner function or
    // closure.
    let mut blocked = [0; 2];
    let (mut mentioned, mut globals) = (0, [0; 3]);
    for _ in 0..CASES {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let is_broken = !c.unbound(Merged).is_empty();
        let mut near = false;
        for file in &c.files {
            for f in &file.functions {
                let dropped = f.dropped();
                let adder = match f.changer {
                    MergeSide::Ours => MergeSide::Theirs,
                    MergeSide::Theirs => MergeSide::Ours,
                };
                let [before, after] = [Side(adder), Merged].map(|v| {
                    let mut uses = f.resolve(file.global, v);
                    uses.retain(|u| u.added);
                    uses
                });
                assert_eq!(before.len(), after.len());
                for (b, a) in before.iter().zip(&after) {
                    let was = b.to.expect("a side resolves");
                    let touch = was.binder.map_or(Touch::Keep, |b| b.touch);
                    blocked[usize::from(a.name >= VALUES)] += usize::from(a.blocked);
                    match a.to {
                        None => *lost.entry((was.source, touch)).or_default() += 1,
                        Some(now) if touch != Touch::Keep => {
                            near = true;
                            *saved.entry((now.source, now.added)).or_default() += 1;
                            let item = ITEMS.iter().position(|i| *i == now.source);
                            let added = file.global.is_some_and(|g| {
                                g.by == Some(f.changer) && g.name == a.name && !now.added
                            });
                            if let (Some(i), true) = (item, added) {
                                globals[i] += 1;
                            }
                        }
                        Some(now) if now.added && dropped.contains(&a.name) => {
                            near = true;
                            *own.entry(now.source).or_default() += 1;
                        }
                        Some(_) => {}
                    }
                }
                if !f.mentions().is_disjoint(&dropped) {
                    near = true;
                    mentioned += 1;
                }
            }
        }
        broken += usize::from(is_broken);
        near_misses += usize::from(near && !is_broken);
    }
    eprintln!(
        "{CASES} cases: {broken} broken, {near_misses} near misses\nlost {lost:?}\n\
         saved {saved:?}\nown {own:?}\nmentioned {mentioned}, new globals {globals:?}, blocked {blocked:?}"
    );
    assert!(broken * 10 >= CASES && near_misses * 10 >= CASES);
    for source in LOCALS {
        for touch in [Touch::Rename, Touch::Remove] {
            assert!(lost.contains_key(&(source, touch)), "{source:?} {touch:?}");
        }
    }
    // An earlier `let` or parameter, an item, and an outer label.
    let saves = |source| saved.contains_key(&(source, false));
    assert!([Param, Let, Const, Static, Fn].into_iter().all(saves));
    assert!(saves(LoopLabel) || saves(BlockLabel));
    for source in LOCALS[1..].iter().chain(&ITEMS) {
        assert!(own.contains_key(source), "{source:?}");
    }
    assert!(blocked.iter().all(|n| *n > 0));
    assert!(mentioned >= 10 && globals.iter().all(|n| *n > 0));
}
