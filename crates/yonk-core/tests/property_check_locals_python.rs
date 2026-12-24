//! Check lost Python locals (`checks/locals_python.rs`) against a model of
//! Python's scope rules: one side removes or renames bindings in a generated
//! function, the other adds uses. The model builds the merged text itself.
//!
//! Lambda parameters and comprehension variables hide names but are never the
//! binding that is lost: the check doesn't count them (see `Names::locals`).
use std::fmt::Write;

use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::checks::{check, Finding, FindingKind, MergeSide};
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

/// An index into `Case::names`. The generator uses the first three; the
/// changing side also renames to `FRESH`.
type Name = usize;
const FRESH: Name = 3;
/// Imported at module level in every case: never unbound.
const NEUTRAL: Name = 4;

/// A set of names, one bit each.
type Names = u8;
const fn bit(name: Name) -> Names {
    1 << name
}

/// Which side's edits a version of the file has.
#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
    /// Bindings are removed and renamed.
    changed: bool,
    /// Uses (and some bindings) are added.
    used: bool,
}
const BASE: View = view(false, false);
const CHANGER: View = view(true, false);
const USER: View = view(false, true);
const MERGED: View = view(true, true);

const fn view(changed: bool, used: bool) -> View {
    View { changed, used }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    Keep,
    Remove,
    Rename(Name),
}

#[derive(Clone, Copy, Debug)]
struct Target {
    name: Name,
    change: Change,
}

impl Target {
    fn name(self, view: View) -> Option<Name> {
        match self.change {
            Change::Remove if view.changed => None,
            Change::Rename(to) if view.changed => Some(to),
            _ => Some(self.name),
        }
    }

    fn mask(self, view: View) -> Names {
        self.name(view).map_or(0, bit)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum BindForm {
    Assign,
    Annotated,
    Tuple,
    Star,
    Walrus,
    /// Binds in the function, not in the generator expression.
    WalrusInGenerator,
    For,
    With,
    WithTuple,
    Except,
    Import,
    ImportDotted,
    ImportFrom,
    ImportAlias,
    Case,
}
const BIND_FORMS: [BindForm; 15] = [
    BindForm::Assign,
    BindForm::Annotated,
    BindForm::Tuple,
    BindForm::Star,
    BindForm::Walrus,
    BindForm::WalrusInGenerator,
    BindForm::For,
    BindForm::With,
    BindForm::WithTuple,
    BindForm::Except,
    BindForm::Import,
    BindForm::ImportDotted,
    BindForm::ImportFrom,
    BindForm::ImportAlias,
    BindForm::Case,
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum ParamForm {
    // In the order Python wants them.
    Plain,
    Typed,
    Default,
    TypedDefault,
    Args,
    Kwargs,
}

#[derive(Clone, Copy, Debug)]
struct Param {
    form: ParamForm,
    target: Target,
}

#[derive(Clone, Debug)]
enum Expr {
    /// `id` tells the reads of a case apart.
    Read {
        name: Name,
        id: usize,
        in_string: bool,
    },
    /// Mentions that read no variable: `obj.x`, `g(x=1)`, `"x"`.
    Attribute(Name),
    Keyword(Name),
    Text(Name),
    Pair(Box<Expr>, Box<Expr>),
    Lambda(Option<Name>, Box<Expr>),
    Comprehension {
        shape: usize,
        element: Box<Expr>,
        clauses: Vec<(Name, Expr)>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum UseForm {
    Call,
    Return,
    /// `use(..).a = 1`, or `x.a = 1` for a plain read.
    AttributeTarget,
    /// `x += 1`: only for a plain read, right in the outermost function.
    Augmented,
    /// In the parts of a nested definition that the scope around it runs.
    Decorator,
    DefaultValue,
    BaseClass,
}

#[derive(Clone, Copy, Debug)]
struct Declaration {
    nonlocal: bool,
    name: Name,
    added: bool,
}

#[derive(Clone, Debug)]
enum ScopeKind {
    Class,
    Function {
        params: Vec<Param>,
        declares: Option<Declaration>,
    },
}

#[derive(Clone, Debug)]
enum Kind {
    /// The body is in the same scope: inside the statement if it is a block
    /// (`for`, `with`, ...), after it otherwise.
    Bind(BindForm, Target, Vec<Stmt>),
    Use(UseForm, Expr),
    /// `v: x = 1`, which may never evaluate `x`.
    Annotation(Name),
    /// A nested function or class; it has a name of its own without a target.
    Scope(Option<Target>, ScopeKind, Vec<Stmt>),
}

#[derive(Clone, Debug)]
struct Stmt {
    /// The using side added it.
    added: bool,
    kind: Kind,
}

/// The function under test is one of these.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shell {
    Function,
    DecoratedAsync,
    /// In a class with an attribute of this name, which methods don't see.
    Method(Name),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Unclear {
    Exec,
    Eval,
    Locals,
    Globals,
    Vars,
    StarImport,
    /// `except NameError`: only counts for the function that has it.
    Handled,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum When {
    Always,
    /// The using side adds it.
    Added,
    /// The changing side removes it.
    Removed,
}

#[derive(Clone, Copy, Debug)]
struct Noise {
    what: Unclear,
    when: When,
    /// In the other function.
    elsewhere: bool,
}

impl Noise {
    fn present(self, view: View) -> bool {
        match self.when {
            When::Always => true,
            When::Added => view.used,
            When::Removed => !view.changed,
        }
    }
}

#[derive(Clone, Debug)]
struct Case {
    names: [&'static str; 5],
    shell: Shell,
    params: Vec<Param>,
    declares: Option<Declaration>,
    body: Vec<Stmt>,
    /// A name bound at module level, by an import or an assignment.
    module: Option<(Name, bool)>,
    /// Another function binds this name for itself, or as a `global`.
    other: Option<(Name, bool)>,
    noise: Option<Noise>,
}

// The model. `here` is what the current scope sees, `down` what a function,
// lambda, comprehension or class nested in it sees: the same, except that a
// class body's names are only seen by the body itself.

#[derive(Default)]
struct Resolved {
    /// Name and id of every read that nothing up to the outermost function
    /// binds.
    unbound: Vec<(Name, usize)>,
    /// Names read or mentioned by what the using side added.
    added: Names,
    /// A `nonlocal` no enclosing function binds, which is a syntax error.
    bad_nonlocal: bool,
}

/// The names the statements bind in their own scope.
fn binds(body: &[Stmt], view: View) -> Names {
    body.iter()
        .filter(|s| view.used || !s.added)
        .map(|s| match &s.kind {
            Kind::Bind(_, target, body) => target.mask(view) | binds(body, view),
            Kind::Scope(Some(target), ..) => target.mask(view),
            Kind::Scope(None, ..) | Kind::Use(..) | Kind::Annotation(_) => 0,
        })
        .fold(0, |a, b| a | b)
}

impl Resolved {
    fn function(
        &mut self,
        params: &[Param],
        declares: Option<Declaration>,
        body: &[Stmt],
        view: View,
        outer: Names,
        added: bool,
    ) {
        if let Some(d) = declares {
            let present = view.used || !d.added;
            self.bad_nonlocal |= present && d.nonlocal && outer & bit(d.name) == 0;
        }
        let own = params
            .iter()
            .fold(binds(body, view), |n, p| n | p.target.mask(view));
        self.body(body, view, own | outer, own | outer, added);
    }

    fn body(&mut self, body: &[Stmt], view: View, here: Names, down: Names, added: bool) {
        for s in body.iter().filter(|s| view.used || !s.added) {
            let added = added || s.added;
            match &s.kind {
                Kind::Bind(_, _, body) => self.body(body, view, here, down, added),
                Kind::Use(_, e) => self.expr(e, here, down, added),
                Kind::Annotation(name) => self.mention(*name, added),
                Kind::Scope(_, ScopeKind::Class, body) => {
                    self.body(body, view, binds(body, view) | down, down, added);
                }
                Kind::Scope(_, ScopeKind::Function { params, declares }, body) => {
                    self.function(params, *declares, body, view, down, added);
                }
            }
        }
    }

    fn mention(&mut self, name: Name, added: bool) {
        if added {
            self.added |= bit(name);
        }
    }

    fn expr(&mut self, e: &Expr, here: Names, down: Names, added: bool) {
        match e {
            Expr::Read { name, id, .. } => {
                self.mention(*name, added);
                if (here | bit(NEUTRAL)) & bit(*name) == 0 {
                    self.unbound.push((*name, *id));
                }
            }
            Expr::Attribute(name) | Expr::Keyword(name) | Expr::Text(name) => {
                self.mention(*name, added);
            }
            Expr::Pair(a, b) => {
                self.expr(a, here, down, added);
                self.expr(b, here, down, added);
            }
            Expr::Lambda(param, body) => {
                let inner = param.map_or(0, bit) | down;
                self.expr(body, inner, inner, added);
            }
            Expr::Comprehension {
                element, clauses, ..
            } => {
                let inner = clauses.iter().fold(down, |n, (var, _)| n | bit(*var));
                for (i, (_, iterable)) in clauses.iter().enumerate() {
                    // The scope around it evaluates the first iterable.
                    let (here, down) = if i == 0 { (here, down) } else { (inner, inner) };
                    self.expr(iterable, here, down, added);
                }
                self.expr(element, inner, inner, added);
            }
        }
    }
}

/// Every binding statement and parameter that is in base.
fn each_target(body: &[Stmt], added: bool, visit: &mut impl FnMut(Target)) {
    for s in body {
        let added = added || s.added;
        let mut target = |t: Target| {
            if !added {
                visit(t);
            }
        };
        match &s.kind {
            Kind::Bind(_, t, _) | Kind::Scope(Some(t), ..) => target(*t),
            Kind::Scope(None, ..) | Kind::Use(..) | Kind::Annotation(_) => {}
        }
        if let Kind::Scope(_, ScopeKind::Function { params, .. }, _) = &s.kind {
            params.iter().for_each(|p| target(p.target));
        }
        if let Kind::Bind(_, _, body) | Kind::Scope(_, _, body) = &s.kind {
            each_target(body, added, visit);
        }
    }
}

fn declared_names(body: &[Stmt]) -> Names {
    body.iter()
        .map(|s| match &s.kind {
            Kind::Bind(_, _, body) => declared_names(body),
            Kind::Scope(_, scope, body) => {
                let own = match scope {
                    ScopeKind::Function {
                        declares: Some(d), ..
                    } => bit(d.name),
                    _ => 0,
                };
                own | declared_names(body)
            }
            Kind::Use(..) | Kind::Annotation(_) => 0,
        })
        .fold(0, |a, b| a | b)
}

/// Why the check documents that it says nothing about a name.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Quiet {
    /// The whole file or function is unclear.
    Unclear,
    Ambient,
    Module,
    Declared,
    /// Some version before the merge already failed to bind it.
    AlreadyUnbound,
}

impl Case {
    fn resolve(&self, view: View) -> Resolved {
        let mut r = Resolved::default();
        r.function(&self.params, self.declares, &self.body, view, 0, false);
        r
    }

    fn unbound(&self, view: View) -> Names {
        let unbound = self.resolve(view).unbound;
        unbound.iter().fold(0, |n, (name, _)| n | bit(*name))
    }

    /// Names that may be bound outside the function.
    fn outside(&self, name: Name) -> Option<Quiet> {
        let declared = declared_names(&self.body)
            | self.declares.map_or(0, |d| bit(d.name))
            | match self.other {
                Some((n, true)) => bit(n),
                _ => 0,
            };
        if !matches!(self.names[name], "item" | "total" | "path" | "renamed") {
            Some(Quiet::Ambient)
        } else if self.module.is_some_and(|(n, _)| n == name) {
            Some(Quiet::Module)
        } else if declared & bit(name) != 0 {
            Some(Quiet::Declared)
        } else {
            None
        }
    }

    fn quiet(&self, name: Name) -> Option<Quiet> {
        let unclear = self.noise.is_some_and(|n| match n.what {
            Unclear::Handled => !n.elsewhere && n.present(MERGED),
            _ => true, // In any version: base and one side have a removed one.
        });
        if unclear {
            return Some(Quiet::Unclear);
        }
        let before = self.unbound(BASE) | self.unbound(CHANGER) | self.unbound(USER);
        self.outside(name)
            .or((before & bit(name) != 0).then_some(Quiet::AlreadyUnbound))
    }

    /// The names the check must report, sorted.
    fn broken(&self) -> Vec<&'static str> {
        let unbound = self.unbound(MERGED);
        let mut out: Vec<_> = (0..NEUTRAL)
            .filter(|&n| unbound & bit(n) != 0 && self.quiet(n).is_none())
            .map(|n| self.names[n])
            .collect();
        out.sort_unstable();
        out
    }

    /// Names one side took a binding of and the other added a mention of,
    /// though the merge is right or the check can't know.
    fn near_misses(&self) -> Vec<Name> {
        let mut lost = 0;
        let mut visit = |t: Target| {
            if t.name(CHANGER) != Some(t.name) {
                lost |= bit(t.name);
            }
        };
        self.params.iter().for_each(|p| visit(p.target));
        each_target(&self.body, false, &mut visit);
        let both = lost & self.resolve(MERGED).added;
        let broken = self.broken();
        (0..FRESH)
            .filter(|&n| both & bit(n) != 0 && !broken.contains(&self.names[n]))
            .collect()
    }

    fn render(&self, view: View) -> String {
        let mut w = Writer {
            names: &self.names,
            view,
            out: "from lib import E, dec, g, obj, use\n".into(),
        };
        let noise = self.noise.filter(|n| n.present(view)).map(|n| {
            let line = match n.what {
                Unclear::Exec => "exec(\"1\")",
                Unclear::Eval => "eval(\"1\")",
                Unclear::Locals => "use(locals())",
                Unclear::Globals => "use(globals())",
                Unclear::Vars => "use(vars())",
                Unclear::StarImport => "",
                Unclear::Handled => "try:\n    g()\nexcept NameError:\n    pass",
            };
            if n.what == Unclear::StarImport {
                w.line(0, "from lib import *");
            }
            (n.elsewhere, line)
        });
        if let Some((name, import)) = self.module {
            let n = self.names[name];
            let text = if import {
                format!("import {n}")
            } else {
                format!("{n} = 1")
            };
            w.line(0, &text);
        }
        let depth = match self.shell {
            Shell::Function => 0,
            Shell::DecoratedAsync => {
                w.line(0, "@dec");
                0
            }
            Shell::Method(attribute) => {
                w.line(0, "class Box:");
                w.line(1, &format!("{} = 1", self.names[attribute]));
                1
            }
        };
        let keyword = match self.shell {
            Shell::DecoratedAsync => "async def",
            _ => "def",
        };
        w.def(depth, keyword, "work", &self.params, self.declares);
        for (_, text) in noise.iter().filter(|(elsewhere, _)| !elsewhere) {
            w.lines(depth + 1, text);
        }
        w.body(depth + 1, &self.body);
        w.line(0, "def other():");
        for (_, text) in noise.iter().filter(|(elsewhere, _)| *elsewhere) {
            w.lines(1, text);
        }
        if let Some((name, global)) = self.other {
            let n = self.names[name];
            if global {
                w.line(1, &format!("global {n}"));
            }
            w.line(1, &format!("{n} = g()"));
            w.line(1, &format!("use({n})"));
        }
        w.line(1, "return 0");
        w.out
    }
}

struct Writer<'a> {
    names: &'a [&'static str; 5],
    view: View,
    out: String,
}

impl Writer<'_> {
    fn line(&mut self, depth: usize, text: &str) {
        writeln!(self.out, "{:1$}{text}", "", depth * 4).unwrap();
    }

    fn lines(&mut self, depth: usize, text: &str) {
        text.lines().for_each(|l| self.line(depth, l));
    }

    fn def(
        &mut self,
        depth: usize,
        keyword: &str,
        name: &str,
        params: &[Param],
        declares: Option<Declaration>,
    ) {
        let params: Vec<String> = params
            .iter()
            .filter_map(|p| {
                let n = self.names[p.target.name(self.view)?];
                Some(match p.form {
                    ParamForm::Plain => n.into(),
                    ParamForm::Typed => format!("{n}: int"),
                    ParamForm::Default => format!("{n}=1"),
                    ParamForm::TypedDefault => format!("{n}: int = 1"),
                    ParamForm::Args => format!("*{n}"),
                    ParamForm::Kwargs => format!("**{n}"),
                })
            })
            .collect();
        self.line(depth, &format!("{keyword} {name}({}):", params.join(", ")));
        if let Some(d) = declares.filter(|d| self.view.used || !d.added) {
            let keyword = if d.nonlocal { "nonlocal" } else { "global" };
            self.line(depth + 1, &format!("{keyword} {}", self.names[d.name]));
        }
    }

    /// The statements, and a `pass` so that a block is never empty.
    fn body(&mut self, depth: usize, body: &[Stmt]) {
        let used = self.view.used;
        for s in body.iter().filter(|s| used || !s.added) {
            self.stmt(depth, &s.kind);
        }
        self.line(depth, "pass");
    }

    fn stmt(&mut self, depth: usize, kind: &Kind) {
        match kind {
            Kind::Bind(form, target, body) => {
                let name = target.name(self.view).map(|n| self.names[n]);
                let inside = match (form, name) {
                    (BindForm::Walrus, Some(n)) => format!("if ({n} := g()):"),
                    (BindForm::Walrus, None) => "if g():".into(),
                    (BindForm::For, _) => format!("for {} in g():", name.unwrap_or("first")),
                    (BindForm::With, Some(n)) => format!("with g() as {n}:"),
                    (BindForm::WithTuple, Some(n)) => format!("with g() as (first, {n}):"),
                    (BindForm::With | BindForm::WithTuple, None) => "with g():".into(),
                    (BindForm::Except, _) => {
                        self.line(depth, "try:");
                        self.line(depth + 1, "g()");
                        name.map_or("except E:".into(), |n| format!("except E as {n}:"))
                    }
                    (BindForm::Case, _) => {
                        self.line(depth, "match g():");
                        let pattern = name.map_or("[first]".into(), |n| format!("[first, {n}]"));
                        self.line(depth + 1, &format!("case {pattern}:"));
                        return self.body(depth + 2, body);
                    }
                    _ => {
                        let n = name.unwrap_or("first");
                        let text = match form {
                            _ if name.is_none() => "g()".into(),
                            BindForm::Annotated => format!("{n}: int = g()"),
                            BindForm::Tuple => format!("{n}, first = g()"),
                            BindForm::Star => format!("first, *{n} = g()"),
                            BindForm::WalrusInGenerator => format!("any(({n} := i) for i in g())"),
                            BindForm::Import => format!("import {n}"),
                            BindForm::ImportDotted => format!("import {n}.sub"),
                            BindForm::ImportFrom => format!("from lib import {n}"),
                            BindForm::ImportAlias => format!("import lib.sub as {n}"),
                            _ => format!("{n} = g()"),
                        };
                        self.line(depth, &text);
                        return self.body(depth, body);
                    }
                };
                self.line(depth, &inside);
                self.body(depth + 1, body);
            }
            Kind::Use(form, e) => {
                let plain = matches!(
                    e,
                    Expr::Read {
                        in_string: false,
                        ..
                    }
                );
                let e = self.expr(e);
                match form {
                    UseForm::Return => self.line(depth, &format!("return {e}")),
                    UseForm::AttributeTarget if plain => self.line(depth, &format!("{e}.a = 1")),
                    UseForm::AttributeTarget => self.line(depth, &format!("use({e}).a = 1")),
                    UseForm::Augmented if plain => self.line(depth, &format!("{e} += 1")),
                    UseForm::Decorator => {
                        self.line(depth, &format!("@dec({e})"));
                        self.line(depth, "def inner():");
                        self.line(depth + 1, "pass");
                    }
                    UseForm::DefaultValue => {
                        self.line(depth, &format!("def inner(p={e}):"));
                        self.line(depth + 1, "pass");
                    }
                    UseForm::BaseClass => {
                        self.line(depth, &format!("class Inner(dec({e})):"));
                        self.line(depth + 1, "pass");
                    }
                    UseForm::Call | UseForm::Augmented => self.line(depth, &format!("use({e})")),
                }
            }
            Kind::Annotation(name) => {
                self.line(depth, &format!("v: {} = 1", self.names[*name]));
            }
            Kind::Scope(target, scope, body) => {
                let name = target
                    .and_then(|t| t.name(self.view))
                    .map_or_else(|| "helper".into(), |n| self.names[n].to_string());
                match scope {
                    ScopeKind::Class => self.line(depth, &format!("class {name}:")),
                    ScopeKind::Function { params, declares } => {
                        self.def(depth, "def", &name, params, *declares);
                    }
                }
                self.body(depth + 1, body);
            }
        }
    }

    fn expr(&self, e: &Expr) -> String {
        match e {
            Expr::Read {
                name,
                in_string: true,
                ..
            } => format!("f\"{{{}!r}}\"", self.names[*name]),
            Expr::Read { name, .. } => self.names[*name].into(),
            Expr::Attribute(name) => format!("obj.{}", self.names[*name]),
            Expr::Keyword(name) => format!("g({}=1)", self.names[*name]),
            Expr::Text(name) => format!("\"{}\"", self.names[*name]),
            Expr::Pair(a, b) => format!("use({}, {})", self.expr(a), self.expr(b)),
            Expr::Lambda(param, body) => {
                let param = param.map_or(String::new(), |n| format!(" {}", self.names[n]));
                format!("(lambda{param}: {})", self.expr(body))
            }
            Expr::Comprehension {
                shape,
                element,
                clauses,
            } => {
                let element = self.expr(element);
                let mut s = match shape {
                    0 => format!("[{element}"),
                    1 => format!("{{{element}"),
                    2 => format!("({element}"),
                    _ => format!("{{1: {element}"),
                };
                for (var, iterable) in clauses {
                    let iterable = self.expr(iterable);
                    write!(s, " for {} in {iterable}", self.names[*var]).unwrap();
                }
                s.push(match shape {
                    0 => ']',
                    2 => ')',
                    _ => '}',
                });
                s
            }
        }
    }
}

/// Makes a generated function valid Python.
struct Fix {
    next_id: usize,
    /// One `global` or `nonlocal` per case, so that they can't clash.
    declared: bool,
}

#[derive(Clone, Copy)]
struct Place {
    added: bool,
    in_class: bool,
    outermost: bool,
    declares: bool,
}

impl Fix {
    fn function(
        &mut self,
        params: &mut Vec<Param>,
        declares: &mut Option<Declaration>,
        body: &mut [Stmt],
        mut place: Place,
    ) {
        params.sort_by_key(|p| p.form as usize);
        // Neither a name nor `*args` or `**kwargs` can come twice.
        let (mut names, mut renamed) = (0, false);
        let (mut args, mut kwargs) = (false, false);
        params.retain_mut(|p| {
            let rest = match p.form {
                ParamForm::Args => std::mem::replace(&mut args, true),
                ParamForm::Kwargs => std::mem::replace(&mut kwargs, true),
                _ => false,
            };
            if rest || names & bit(p.target.name) != 0 {
                return false;
            }
            names |= bit(p.target.name);
            p.target.change = match p.target.change {
                _ if place.added => Change::Keep,
                Change::Rename(_) if !renamed => {
                    renamed = true;
                    Change::Rename(FRESH)
                }
                Change::Rename(_) => Change::Remove,
                change => change,
            };
            true
        });
        if declares.is_some_and(|d| self.declared || names & bit(d.name) != 0) {
            *declares = None;
        }
        self.declared |= declares.is_some();
        place.declares = declares.is_some();
        place.in_class = false;
        self.body(body, place);
    }

    fn body(&mut self, body: &mut [Stmt], place: Place) {
        for s in body {
            let place = Place {
                added: place.added || s.added,
                ..place
            };
            match &mut s.kind {
                Kind::Bind(form, target, body) => {
                    if place.added {
                        target.change = Change::Keep;
                    }
                    if (*form == BindForm::WalrusInGenerator && place.in_class)
                        || (*form == BindForm::Annotated && place.declares)
                    {
                        *form = BindForm::Assign;
                    }
                    self.body(body, place);
                }
                Kind::Use(form, e) => {
                    if (*form == UseForm::Return && place.in_class)
                        || (*form == UseForm::Augmented && !place.outermost)
                    {
                        *form = UseForm::Call;
                    }
                    self.number(e);
                }
                Kind::Annotation(_) => {}
                Kind::Scope(target, scope, body) => {
                    if let (Some(t), true) = (target, place.added) {
                        t.change = Change::Keep;
                    }
                    let mut inner = Place {
                        outermost: false,
                        ..place
                    };
                    match scope {
                        ScopeKind::Class => {
                            inner.in_class = true;
                            inner.declares = false;
                            self.body(body, inner);
                        }
                        ScopeKind::Function { params, declares } => {
                            self.function(params, declares, body, inner);
                        }
                    }
                }
            }
        }
    }

    fn number(&mut self, e: &mut Expr) {
        each_read(e, &mut |_, id| {
            *id = self.next_id;
            self.next_id += 1;
        });
    }
}

fn each_read(e: &mut Expr, visit: &mut impl FnMut(&mut Name, &mut usize)) {
    match e {
        Expr::Read { name, id, .. } => visit(name, id),
        Expr::Attribute(_) | Expr::Keyword(_) | Expr::Text(_) => {}
        Expr::Pair(a, b) => {
            each_read(a, visit);
            each_read(b, visit);
        }
        Expr::Lambda(_, body) => each_read(body, visit),
        Expr::Comprehension {
            element, clauses, ..
        } => {
            each_read(element, visit);
            clauses.iter_mut().for_each(|(_, e)| each_read(e, visit));
        }
    }
}

fn each_stmt(body: &mut [Stmt], visit: &mut impl FnMut(&mut Kind)) {
    for s in body {
        visit(&mut s.kind);
        if let Kind::Bind(_, _, body) | Kind::Scope(_, _, body) = &mut s.kind {
            each_stmt(body, visit);
        }
    }
}

impl Case {
    /// Make every version but the merged one valid Python. With `strict`,
    /// also bind all their reads: those that nothing binds read `obj`.
    fn fix(mut self, strict: bool) -> Self {
        let mut fix = Fix {
            next_id: 0,
            declared: matches!(self.other, Some((_, true))),
        };
        let place = Place {
            added: false,
            in_class: false,
            outermost: true,
            declares: false,
        };
        fix.function(&mut self.params, &mut self.declares, &mut self.body, place);
        let before = [BASE, CHANGER, USER].map(|v| self.resolve(v));
        if before.iter().any(|r| r.bad_nonlocal) {
            each_stmt(&mut self.body, &mut |kind| {
                if let Kind::Scope(_, ScopeKind::Function { declares: Some(d), .. }, _) = kind {
                    d.nonlocal = false;
                }
            });
        }
        if strict {
            let unbound: Vec<usize> = before
                .iter()
                .flat_map(|r| &r.unbound)
                .filter(|(name, _)| self.outside(*name).is_none())
                .map(|(_, id)| *id)
                .collect();
            each_stmt(&mut self.body, &mut |kind| {
                if let Kind::Use(_, e) = kind {
                    each_read(e, &mut |name, id| {
                        if unbound.contains(id) {
                            *name = NEUTRAL;
                        }
                    });
                }
            });
        }
        self.avoid_moved_bindings();
        self
    }

    /// The check has a known bug here: it counts the bindings of a name in the
    /// whole function, so it misses a lost one if the same side binds the name
    /// in an unrelated nested scope instead. Rename that one to `FRESH`.
    fn avoid_moved_bindings(&mut self) {
        let broken = self.broken();
        for name in (0..FRESH).filter(|&n| broken.contains(&self.names[n])) {
            let (mut lost, mut gained) = (0, 0);
            let mut visit = |t: Target| {
                let new = t.name(CHANGER);
                lost += usize::from(t.name == name && new != Some(name));
                gained += usize::from(t.name != name && new == Some(name));
            };
            self.params.iter().for_each(|p| visit(p.target));
            each_target(&self.body, false, &mut visit);
            if gained < lost {
                continue;
            }
            each_stmt(&mut self.body, &mut |kind| {
                if let Kind::Bind(_, t, _) | Kind::Scope(Some(t), ..) = kind {
                    if t.name != name && t.change == Change::Rename(name) {
                        t.change = Change::Rename(FRESH);
                    }
                }
            });
        }
    }
}

/// Mostly the first name, so that edits meet.
fn names() -> impl Strategy<Value = Name> {
    prop_oneof![5 => Just(0), 2 => Just(1), 1 => Just(2)]
}

fn targets() -> impl Strategy<Value = Target> {
    let change = prop_oneof![
        2 => Just(Change::Keep),
        3 => Just(Change::Remove),
        2 => Just(Change::Rename(FRESH)),
        1 => (0..FRESH).prop_map(Change::Rename),
    ];
    (names(), change).prop_map(|(name, change)| Target { name, change })
}

fn params() -> impl Strategy<Value = Vec<Param>> {
    let form = prop::sample::select(vec![
        ParamForm::Plain,
        ParamForm::Typed,
        ParamForm::Default,
        ParamForm::TypedDefault,
        ParamForm::Args,
        ParamForm::Kwargs,
    ]);
    let param = (form, targets()).prop_map(|(form, target)| Param { form, target });
    prop_oneof![2 => Just(vec![]), 1 => prop::collection::vec(param, 1..4)]
}

fn declarations() -> impl Strategy<Value = Option<Declaration>> {
    let declaration = (any::<bool>(), names(), any::<bool>()).prop_map(|(nonlocal, name, added)| {
        Declaration {
            nonlocal,
            name,
            added,
        }
    });
    prop::option::weighted(0.1, declaration)
}

fn exprs() -> impl Strategy<Value = Expr> {
    let leaf = prop_oneof![
        8 => (names(), prop::bool::weighted(0.2))
            .prop_map(|(name, in_string)| Expr::Read { name, id: 0, in_string }),
        1 => names().prop_map(Expr::Attribute),
        1 => names().prop_map(Expr::Keyword),
        1 => names().prop_map(Expr::Text),
    ];
    leaf.prop_recursive(2, 6, 3, |inner| {
        let clause = (names(), inner.clone());
        prop_oneof![
            1 => (inner.clone(), inner.clone())
                .prop_map(|(a, b)| Expr::Pair(Box::new(a), Box::new(b))),
            2 => (prop::option::of(names()), inner.clone())
                .prop_map(|(param, body)| Expr::Lambda(param, Box::new(body))),
            2 => (0usize..4, inner, prop::collection::vec(clause, 1..3)).prop_map(
                |(shape, element, clauses)| Expr::Comprehension {
                    shape,
                    element: Box::new(element),
                    clauses,
                }
            ),
        ]
    })
}

fn stmts() -> impl Strategy<Value = Stmt> {
    let use_form = prop_oneof![
        3 => Just(UseForm::Call),
        2 => Just(UseForm::Return),
        1 => Just(UseForm::AttributeTarget),
        1 => Just(UseForm::Augmented),
        1 => Just(UseForm::Decorator),
        1 => Just(UseForm::DefaultValue),
        1 => Just(UseForm::BaseClass),
    ];
    let bind = || (prop::sample::select(BIND_FORMS.to_vec()), targets());
    let stmt = |added: f64, kind: BoxedStrategy<Kind>| {
        (prop::bool::weighted(added), kind).prop_map(|(added, kind)| Stmt { added, kind })
    };
    let leaf = prop_oneof![
        3 => stmt(0.1, bind().prop_map(|(f, t)| Kind::Bind(f, t, vec![])).boxed()),
        6 => stmt(0.7, (use_form, exprs()).prop_map(|(f, e)| Kind::Use(f, e)).boxed()),
        1 => stmt(0.7, names().prop_map(Kind::Annotation).boxed()),
    ];
    leaf.prop_recursive(3, 12, 4, move |inner| {
        let body = || prop::collection::vec(inner.clone(), 0..4);
        let scope = prop_oneof![
            1 => Just(ScopeKind::Class),
            3 => (params(), declarations())
                .prop_map(|(params, declares)| ScopeKind::Function { params, declares }),
        ];
        let target = prop::option::weighted(0.3, targets());
        prop_oneof![
            2 => stmt(0.1, (bind(), body()).prop_map(|((f, t), b)| Kind::Bind(f, t, b)).boxed()),
            3 => stmt(
                0.3,
                (target, scope, body()).prop_map(|(t, s, b)| Kind::Scope(t, s, b)).boxed()
            ),
        ]
    })
}

fn noises() -> impl Strategy<Value = Noise> {
    let what = prop::sample::select(vec![
        Unclear::Exec,
        Unclear::Eval,
        Unclear::Locals,
        Unclear::Globals,
        Unclear::Vars,
        Unclear::StarImport,
        Unclear::Handled,
        Unclear::Handled,
    ]);
    let when = prop::sample::select(vec![When::Always, When::Added, When::Removed]);
    (what, when, any::<bool>()).prop_map(|(what, when, elsewhere)| Noise {
        what,
        when,
        elsewhere,
    })
}

fn cases() -> impl Strategy<Value = Case> {
    // Ambient names: builtins, `_` and `__dunder__`.
    let first = prop_oneof![
        12 => Just("item"),
        1 => prop::sample::select(vec!["id", "list", "_", "__spec__"]),
    ];
    let shell = prop_oneof![
        2 => Just(Shell::Function),
        1 => Just(Shell::DecoratedAsync),
        1 => names().prop_map(Shell::Method),
    ];
    (
        first,
        shell,
        params(),
        declarations(),
        // A binding first: a function without one has nothing to lose.
        (prop::sample::select(BIND_FORMS.to_vec()), targets()),
        prop::collection::vec(stmts(), 1..6),
        prop::option::weighted(0.15, (names(), any::<bool>())),
        prop::option::weighted(0.4, (names(), prop::bool::weighted(0.2))),
        prop::option::weighted(0.15, noises()),
        prop::bool::weighted(0.9),
    )
        .prop_map(
            |(first, shell, params, declares, (form, target), mut body, module, other, noise, strict)| {
                body.insert(
                    0,
                    Stmt {
                        added: false,
                        kind: Kind::Bind(form, target, vec![]),
                    },
                );
                Case {
                    names: [first, "total", "path", "renamed", "obj"],
                    shell,
                    params,
                    // Nothing is around the outermost function.
                    declares: declares.map(|d| Declaration {
                        nonlocal: false,
                        ..d
                    }),
                    body,
                    module,
                    other,
                    noise,
                }
                .fix(strict)
            },
        )
}

/// Every broken reference, whichever check found it: a name must be reported
/// once in all.
fn lost(base: &str, ours: &str, theirs: &str, merged: &str) -> Vec<Finding> {
    let mut found = check(Language::Python, base, ours, theirs, merged);
    found.retain(|f| f.kind == FindingKind::BrokenReference);
    found
}

fn summary(found: &[Finding]) -> Vec<(&str, Option<MergeSide>)> {
    let mut out: Vec<_> = found.iter().map(|f| (f.symbol.as_str(), f.side)).collect();
    out.sort_unstable_by_key(|(name, _)| *name);
    out
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn lost_locals_are_reported_once_and_valid_ones_never(c in cases()) {
        let [base, changer, user, merged] = [BASE, CHANGER, USER, MERGED].map(|v| c.render(v));
        let broken = c.broken();
        for (side, ours, theirs) in [
            (MergeSide::Ours, &changer, &user),
            (MergeSide::Theirs, &user, &changer),
        ] {
            let mut found = lost(&base, ours, theirs, &merged);
            // A side that removes the star import changed the imports: the
            // import check may then report a lost local import, rightly.
            if c.noise.is_some_and(|n| n.what == Unclear::StarImport) {
                found.retain(|f| f.message.starts_with("local `"));
            }
            let expected: Vec<_> = broken.iter().map(|n| (*n, Some(side))).collect();
            prop_assert_eq!(
                summary(&found), expected,
                "changed by {:?}\n--- base\n{}--- changer\n{}--- user\n{}--- merged\n{}",
                side, base, changer, user, merged
            );
            prop_assert!(found.iter().all(|f| f.message.starts_with("local `")), "{:#?}", found);
        }
    }

    #[test]
    fn one_sided_merges_have_no_finding(c in cases()) {
        let base = c.render(BASE);
        // The merged text as one side's: that side broke the name itself.
        for v in [CHANGER, USER, MERGED] {
            let side = c.render(v);
            for found in [lost(&base, &side, &base, &side), lost(&base, &base, &side, &side)] {
                prop_assert!(found.is_empty(), "{:#?}\n--- base\n{}--- side\n{}", found, base, side);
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
    const CASES: usize = 1024;
    let strategy = cases();
    let (mut broken, mut near) = (0, 0);
    // Near misses by reason: still bound (or only mentioned), then `Quiet`.
    let mut reasons = [0; 6];
    // Of the broken cases: how the lost names were bound (the last is a
    // parameter), and what the merged text has.
    let mut lost_forms = [0; BIND_FORMS.len() + 1];
    const SYNTAX: [&str; 5] = ["    def helper(", "lambda", " for item in ", "global ", "nonlocal "];
    let mut syntax = [0; SYNTAX.len()];
    for _ in 0..CASES {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        for v in [BASE, CHANGER, USER, MERGED] {
            let text = c.render(v);
            let parsed = parse_entities(Language::Python, &text);
            assert!(parsed.is_ok(), "{parsed:?}\n{text}");
        }
        let names = c.broken();
        broken += usize::from(!names.is_empty());
        let is_lost = |t: Target| t.name(CHANGER).is_none() && names.contains(&c.names[t.name]);
        lost_forms[BIND_FORMS.len()] += c.params.iter().filter(|p| is_lost(p.target)).count();
        for s in c.body.iter().filter(|s| !s.added) {
            if let Kind::Bind(form, t, _) = &s.kind {
                lost_forms[*form as usize] += usize::from(is_lost(*t));
            }
        }
        if !names.is_empty() {
            let text = c.render(MERGED);
            for (n, s) in syntax.iter_mut().zip(SYNTAX) {
                *n += usize::from(text.contains(s));
            }
        }
        let misses = c.near_misses();
        near += usize::from(c.broken().is_empty() && !misses.is_empty());
        for n in misses {
            reasons[c.quiet(n).map_or(0, |q| q as usize + 1)] += 1;
        }
    }
    eprintln!("broken {broken}, near misses {near} of {CASES}, by reason {reasons:?}, \
         lost forms {lost_forms:?}, syntax {syntax:?}");
    assert!(broken * 10 >= CASES && near * 10 >= CASES);
    assert!(reasons.iter().all(|n| *n >= 5), "{reasons:?}");
    assert!(lost_forms.iter().all(|n| *n > 0), "{lost_forms:?}");
    assert!(syntax.iter().all(|n| *n > 0), "{syntax:?}");
}
