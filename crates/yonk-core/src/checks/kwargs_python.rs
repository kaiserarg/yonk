//! Python keyword arguments: one side renamed or removed a parameter of a
//! function, method or constructor (or changed how it can be passed) while the other side added a
//! call that passes it by name. The edits don't touch, so the merge is clean,
//! and the call raises a `TypeError` at runtime. It is reported as a
//! [`FindingKind::ArityMismatch`]: [`arity`](super::arity) counts positional
//! arguments and skips every call that has a keyword argument, and this check
//! covers those.
//!
//! # What counts
//!
//! The parameters are known in all four versions, changed on exactly one
//! side, and merged as that side wrote them. They belong to one of:
//!
//! - a top-level `def`, called by its bare name in its own file or in a file
//!   of the merge that imports it with `from M import name`, or through its
//!   module: `x.k(..)` after a top-level `import x`, `m.k(..)` after
//!   `import a.b as m`, `a.b.k(..)` after `import a.b`;
//! - the `__init__` of a top-level class, called as `K(..)` or `x.K(..)` in
//!   the same places, or as `super().__init__(..)` in the `__init__` of a
//!   direct subclass there. That subclass is a plain top-level class with this
//!   one base, and no class of the merge with several bases descends from it:
//!   `super()` may then reach another class. Only a keyword the constructor no
//!   longer accepts counts, not a new required parameter. `B.__init__(self, ..)`
//!   counts under the same conditions, but for the classes with several bases:
//!   it names the class it runs (see [`base_calls`]);
//! - another method of a top-level class, called as `self.m(..)` in a method
//!   of that class, or as `x.m(..)` on a parameter `x: K` of a function or
//!   method, where `K` is that class in one of the same places by its bare
//!   name. The method then has no decorator, and the class only bases its file
//!   shows (see [`param_calls`]). Under the same conditions, a call on a new
//!   instance, `K(..).m(..)`, anywhere in one of those places, if the class
//!   has no decorator either (see [`new_calls`]).
//!
//! A `functools.partial(f, k=..)` of such a function or class counts as a call
//! of `f` with those arguments, where `f` is its bare name or `x.f` through its
//! module. Arguments it leaves out are ignored: they may be passed later.
//!
//! A finding needs a merged call with a keyword argument that fits the old
//! parameters and not the new ones, while every call in base, ours and theirs
//! fits the parameters of its own version. The rest is unknown, and reports
//! nothing:
//!
//! - a function that takes `**kwargs`, is defined twice, or has a decorator
//!   that may change its signature (arity's rules: an imported decorator is
//!   read from its module, in the merge or unchanged in the repository);
//! - a file that uses the name in any way but calling it, passing it on or
//!   returning it (a parameter, an assignment, a nested `def`, an import
//!   under another name, ...), or that has a star import;
//! - for a call through a module, a file where the module's name may mean
//!   something else or that may replace what the module holds: any use of
//!   that name but `x.attr`, or a top-level `Z = x` where nothing else in the
//!   file uses `Z` and no other Python file of the merge mentions it (see
//!   [`module_alias`]), an import of the module that isn't a top-level
//!   statement, an assignment to `x.k`, or a mention of `setattr`, `patch` or
//!   `sys.modules`. For `import a.b`, also an `__init__.py` of the merge that
//!   mentions `b`;
//! - a call with `*args` or `**kwargs`, or inside a `try` or `with` statement
//!   that names `TypeError`;
//! - a class where something else may decide what the call runs: `__new__`, a
//!   metaclass, a class decorator or a base this file doesn't show (see
//!   [`plain_constructor`]), or for a method a subclass that may override it
//!   (see [`overridden`]);
//! - a file that assigns to an attribute called like the method, or that
//!   mentions `setattr` or `__getattribute__`;
//! - a `super().__init__(..)` in a `try` or `with` statement, a comprehension
//!   or a function of its own, or in a file that also uses `B.__init__` or
//!   gives `super` another meaning, or when a file of the merge replaces some
//!   `__init__` (see [`super_calls`]);
//! - a `B.__init__(self, ..)` or `x.m(..)` in a `try` or `with` statement, a
//!   lambda, a comprehension or a nested `def`, where `self` or `x` is bound
//!   again, or where a file of the merge replaces the method. Also when the
//!   side that changed the parameters has a call in that file, on any object,
//!   that passes the lost keyword to a method of the same name: it may be the
//!   same call, already broken;
//! - a `K(..).m(..)` in a `try` or `with` statement, or when the side that
//!   changed the parameters passes the lost keyword in that file, as above;
//! - an `x: K` in a function that is decorated, defined twice or mentions
//!   `isinstance`, and any in a file that also uses `K` within another type;
//! - a `partial(..)` where `partial` (or the `functools` it is read from) isn't
//!   surely the one of the standard library: it needs a top-level import and no
//!   other binding (see [`from_functools`]), and no `functools.py` in the merge.
//!   Also in a file that mentions `TypeError` (the error is raised where the
//!   partial is called), `setattr`, `patch` or `sys.modules`, and when the side
//!   that changed the parameters has a call in that file that is given `f` and
//!   the lost keyword, whatever it calls: it may be the same one, already
//!   broken.
//!
//! Not followed: inherited methods, `super(K, self).__init__(..)`,
//! `x.B.__init__(self, ..)`, `B.__init__(self, ..)` anywhere but in the
//! `__init__` of a class whose one base is `B`, `super().__init__(..)` where
//! the base is written `x.B` or gets its `__init__` from a class further up,
//! `cls(..)`, `x.m(..)` on a local or an attribute (`self.x.m(..)`), on a
//! parameter annotated `Optional[K]`, `K | None`, `"K"` or `mod.K`, or where a
//! base of `K` is in another file, `mod.K().m(..)`, `(K()).m(..)`,
//! `K[T]().m(..)`, `x.m(..)` or `K(..).m(..)` for a method with any decorator
//! (`@staticmethod` too) or one that a subclass may override, the constructor
//! a dataclass generates, calls through a module imported with `from pkg import mod`
//! (`pkg/__init__.py` may bind `mod` to something else), `Z.k(..)` after
//! `Z = x` for a module `x` (it silences the file), `partial` or
//! `functools` under an alias, a partial of a method (`self.m`, `x.m`) or with
//! positional arguments only, `partialmethod`, and the arguments passed later
//! to a partial.
//!
//! # Cost
//!
//! Only the top-level statements and those of top-level classes are read
//! unless one side changed some parameters. Then the merged trees that mention
//! the name are walked (again for calls through a module, if they mention the
//! module too, for a constructor if they mention `super` or `__init__`, for a
//! method twice if they mention its class, and for a function or constructor
//! if they mention `partial`), and the other versions only if a call there no
//! longer fits. The classes of all merged files are read once, if a subclass
//! passes a keyword to a changed constructor, and those that mention a changed
//! method are walked for an assignment to it, if a call on a parameter or a
//! new instance passes a keyword. A file that calls through a module and has a
//! `Z = x` of that module is walked once more. Only when a call no longer fits are the
//! unchanged decorator modules of the repository parsed, once each.

use super::arity::{
    py_keeps_signature, py_module_paths, py_param_list, ParamRole, PyModules, PyScope,
};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::Language;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// How a parameter can be passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Before `/`: by position only.
    Positional,
    Either,
    /// After `*` or `*args`: by name only.
    Keyword,
    /// `*args`.
    Variadic,
}

#[derive(Debug, PartialEq, Eq)]
struct P<'a> {
    /// Empty for `*args`, whose name no call can use.
    name: &'a str,
    kind: Kind,
    required: bool,
}

/// What a call runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Callee<'a> {
    /// A top-level function.
    Function(&'a str),
    /// The `__init__` of the top-level class of this name.
    Constructor(&'a str),
    /// A method of a top-level class, called on `self`, a parameter or a
    /// new instance.
    Method { class: &'a str, name: &'a str },
}

impl<'a> Callee<'a> {
    /// The name a call uses.
    fn name(self) -> &'a str {
        match self {
            Callee::Function(name) | Callee::Constructor(name) | Callee::Method { name, .. } => {
                name
            }
        }
    }
}

/// How a file gets at a [`Callee`]. Each is judged on its own: a method called
/// `k` makes the bare name unsure, but not `x.k`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Via {
    /// By its bare name, or on `self` for a method.
    Name,
    /// As an attribute of its module: `x.k(..)`.
    Module,
    /// For a constructor, by `super().__init__(..)` in a direct subclass.
    Super,
    /// For a constructor, by `B.__init__(self, ..)` in a direct subclass.
    Base,
    /// For a method, on a parameter annotated with the class.
    Param,
    /// For a method, on a new instance: `K(..).m(..)`.
    New,
    /// By its bare name, as the first argument of `functools.partial`.
    Partial,
    /// As an attribute of its module, there too: `partial(x.k, ..)`.
    ModulePartial,
}

impl Via {
    const ALL: [Via; 8] = [
        Via::Name,
        Via::Module,
        Via::Super,
        Via::Base,
        Via::Param,
        Via::New,
        Via::Partial,
        Via::ModulePartial,
    ];
}

/// What [`forked`] returns for the merged files, once something asks.
type Forked<'a> = OnceCell<Option<HashSet<&'a str>>>;

/// The definition of a [`Callee`] in one version.
#[derive(Debug)]
struct Function<'t, 'a> {
    /// The `function_definition`, or the `decorated_definition` around it.
    outer: Node<'t>,
    /// The `class_definition` it is in.
    class: Option<Node<'t>>,
    /// What a call passes: without the bound `self` or `cls`.
    params: Vec<P<'a>>,
}

/// Merged calls of one file that no longer fit.
struct Broken<'f, 'a> {
    file: &'f FileAnalysis<'a>,
    via: Via,
    count: usize,
    /// The keywords the callee no longer accepts.
    rejected: BTreeSet<&'a str>,
}

/// The arguments of one call.
#[derive(Debug)]
struct Call<'a> {
    positional: usize,
    keywords: Vec<&'a str>,
    /// Made by a `functools.partial`, which may get more arguments later.
    partial: bool,
}

/// `py_repo` holds the unchanged modules decorators of the merge are imported
/// from, as (path, text).
pub(super) fn run(
    files: &[FileAnalysis],
    _opaque: &[&str],
    py_repo: &[(&str, &str)],
    out: &mut Vec<Finding>,
) {
    // Both built only once a call no longer fits. `modules` borrows the trees.
    let repo_trees: OnceCell<Vec<(&str, &str, Tree)>> = OnceCell::new();
    let mut modules: Option<[PyModules; 4]> = None;
    let forked = Forked::new();
    let start = out.len();
    for home in files.iter().filter(|f| readable(f)) {
        if home.src[OURS] == home.src[BASE] && home.src[THEIRS] == home.src[BASE] {
            continue;
        }
        // Held for this file only: the functions point into them.
        let [Some(base), Some(ours), Some(theirs), Some(merged)] =
            [BASE, OURS, THEIRS, MERGED].map(|v| home.tree(v))
        else {
            continue;
        };
        let base = functions(&base, home.src[BASE]);
        let ours = functions(&ours, home.src[OURS]);
        let theirs = functions(&theirs, home.src[THEIRS]);
        let merged = functions(&merged, home.src[MERGED]);
        for (&callee, b) in &base {
            let (Some(o), Some(t), Some(m)) =
                (ours.get(&callee), theirs.get(&callee), merged.get(&callee))
            else {
                continue;
            };
            let (side, new) = match (o.params != b.params, t.params != b.params) {
                (true, false) => (MergeSide::Ours, o),
                (false, true) => (MergeSide::Theirs, t),
                _ => continue,
            };
            if m.params != new.params {
                continue;
            }
            let Some(broken) = broken_calls(files, home, callee, &b.params, &new.params, &forked)
            else {
                continue;
            };
            if broken.is_empty() {
                continue;
            }
            let fits = [(BASE, &b.params), (OURS, &o.params), (THEIRS, &t.params)]
                .into_iter()
                .all(|(v, params)| {
                    files.iter().filter(|f| readable(f)).all(|f| {
                        Via::ALL.into_iter().all(|via| {
                            match calls(files, f, home, v, callee, via, &forked) {
                                Some(calls) => calls.iter().all(|c| misfit(params, c).is_none()),
                                // Unknown in a caller only silences that caller.
                                None => via != Via::Name || !std::ptr::eq(f, home),
                            }
                        })
                    })
                });
            if !fits {
                continue;
            }
            let modules = modules.get_or_insert_with(|| {
                let trees = repo_trees.get_or_init(|| {
                    py_repo
                        .iter()
                        .filter_map(|&(path, src)| {
                            let parsed =
                                crate::parse::parse_with_tree(Language::Python, src).ok()?;
                            Some((path, src, parsed.tree))
                        })
                        .collect()
                });
                [BASE, OURS, THEIRS, MERGED].map(|v| PyModules::new(files, v, trees))
            });
            let plain = [(BASE, b), (OURS, o), (THEIRS, t), (MERGED, m)]
                .into_iter()
                .zip(&*modules)
                .all(|((v, function), modules)| {
                    keeps_signature(function, home, v, modules)
                        && certain(files, home, v, callee, function)
                });
            if !plain {
                continue;
            }
            // A parameter may hold more than `self` does: only a plain method
            // of a class whose bases are all known will do.
            let plain_method = || {
                [(BASE, b), (OURS, o), (THEIRS, t), (MERGED, m)]
                    .into_iter()
                    .all(|(v, function)| {
                        function.outer.kind() != "decorated_definition"
                            && function.class.is_some_and(|class| {
                                std::iter::successors(Some(class), |n| n.parent())
                                    .last()
                                    .is_some_and(|module| {
                                        plain_constructor(module, class, home.src[v])
                                    })
                            })
                    })
            };
            // `@dataclass` is the only one `functions` lets through.
            let decorated_class = || {
                [b, o, t, m].into_iter().any(|function| {
                    function
                        .class
                        .and_then(|class| class.parent())
                        .is_some_and(|p| p.kind() == "decorated_definition")
                })
            };
            let changed = if side == MergeSide::Ours {
                OURS
            } else {
                THEIRS
            };
            // One entry for each file, whichever way it calls.
            let mut kept: Vec<Broken> = Vec::new();
            for entry in broken {
                let known = [BASE, OURS, THEIRS].into_iter().all(|v| {
                    calls(files, entry.file, home, v, callee, entry.via, &forked).is_some()
                });
                let doubtful = match entry.via {
                    Via::Name | Via::Module | Via::Super => false,
                    Via::Base => passes(entry.file, changed, "__init__", &entry.rejected),
                    Via::Param => {
                        passes(entry.file, changed, callee.name(), &entry.rejected)
                            || !plain_method()
                    }
                    Via::New => {
                        passes(entry.file, changed, callee.name(), &entry.rejected)
                            || !plain_method()
                            || decorated_class()
                    }
                    Via::Partial | Via::ModulePartial => {
                        hands_over(entry.file, changed, callee.name(), &entry.rejected)
                    }
                };
                if !known || doubtful {
                    continue;
                }
                match kept.last_mut() {
                    Some(last) if std::ptr::eq(last.file, entry.file) => {
                        last.count += entry.count;
                        last.rejected.extend(entry.rejected);
                    }
                    _ => kept.push(entry),
                }
            }
            for Broken {
                file,
                count,
                rejected,
                ..
            } in kept
            {
                // By another check: two classes may both break a method of
                // the same name.
                let repeated = out.iter().take(start).any(|x| {
                    x.kind == FindingKind::ArityMismatch
                        && x.path.as_deref() == file.path
                        && x.symbol == callee.name()
                });
                if !repeated {
                    out.push(finding(file.path, callee, side, count, &rejected));
                }
            }
        }
    }
}

fn finding(
    path: Option<&str>,
    callee: Callee,
    side: MergeSide,
    count: usize,
    rejected: &BTreeSet<&str>,
) -> Finding {
    let (plural, them) = if count == 1 {
        ("", "it")
    } else {
        ("s", "them")
    };
    let what = if rejected.is_empty() {
        "whose arguments no longer fit".to_string()
    } else {
        let names: Vec<String> = rejected.iter().map(|k| format!("`{k}`")).collect();
        format!(
            "with keyword arguments it no longer accepts ({})",
            names.join(", ")
        )
    };
    let shown = match callee {
        Callee::Function(name) | Callee::Constructor(name) => name.to_string(),
        Callee::Method { class, name } => format!("{class}.{name}"),
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: callee.name().to_string(),
        side: Some(side),
        message: format!(
            "{} changed the parameters of `{shown}`, but {} added {count} call{plural} {what}, \
             and the merge kept {them}",
            side.name(),
            side.other().name(),
        ),
    }
}

/// Whether `f` is a Python file whose four versions all parse.
fn readable(f: &FileAnalysis) -> bool {
    f.lang == Language::Python && (0..4).all(|v| f.tree_ok(v))
}

fn text<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    src.get(node.byte_range())
}

/// The statement `outer`, or the definition a `decorated_definition` wraps.
fn undecorated(outer: Node) -> Node {
    match outer.kind() {
        "decorated_definition" => outer.child_by_field_name("definition").unwrap_or(outer),
        _ => outer,
    }
}

/// The name of a `function_definition` or `class_definition`.
fn def_name<'a>(def: Node, src: &'a str) -> Option<&'a str> {
    match def.kind() {
        "function_definition" | "class_definition" => text(def.child_by_field_name("name")?, src),
        _ => None,
    }
}

/// The expressions of the decorators of `outer`, without the `@`.
fn decorators<'a>(outer: Node, src: &'a str) -> Vec<&'a str> {
    if outer.kind() != "decorated_definition" {
        return Vec::new();
    }
    outer
        .named_children(&mut outer.walk())
        .filter(|d| d.kind() == "decorator")
        .map(|d| d.named_child(0).and_then(|e| text(e, src)).unwrap_or(""))
        .collect()
}

/// The functions and classes that are direct statements of `scope` (a
/// `module` or `block`), as (statement, definition, name), without those
/// whose name another one shares.
fn definitions<'t, 'a>(scope: Node<'t>, src: &'a str) -> Vec<(Node<'t>, Node<'t>, &'a str)> {
    let mut all = Vec::new();
    let mut count: HashMap<&str, usize> = HashMap::new();
    for outer in scope.named_children(&mut scope.walk()) {
        let def = undecorated(outer);
        if let Some(name) = def_name(def, src) {
            *count.entry(name).or_default() += 1;
            all.push((outer, def, name));
        }
    }
    all.retain(|(_, _, name)| count.get(name) == Some(&1));
    all
}

/// The callees the version with this `tree` and `src` defines, without those
/// whose parameters are unknown or that are defined twice.
fn functions<'t, 'a>(tree: &'t Tree, src: &'a str) -> BTreeMap<Callee<'a>, Function<'t, 'a>> {
    let mut out = BTreeMap::new();
    let read = |def: Node| read_params(def.child_by_field_name("parameters")?, src);
    for (outer, def, name) in definitions(tree.root_node(), src) {
        if def.kind() == "function_definition" {
            if let Some(params) = read(def) {
                let class = None;
                out.insert(
                    Callee::Function(name),
                    Function {
                        outer,
                        class,
                        params,
                    },
                );
            }
            continue;
        }
        // `@dataclass` keeps the methods, but may write the constructor.
        let decorators = decorators(outer, src);
        if !decorators.iter().all(|d| {
            let d = d.split('(').next().unwrap_or(d).trim();
            matches!(d, "dataclass" | "dataclasses.dataclass")
        }) {
            continue;
        }
        let Some(body) = def.child_by_field_name("body") else {
            continue;
        };
        for (method, inner, m) in definitions(body, src) {
            if inner.kind() != "function_definition" {
                continue;
            }
            let callee = if m == "__init__" {
                if !decorators.is_empty() || method.id() != inner.id() {
                    continue;
                }
                Callee::Constructor(name)
            } else if m.starts_with("__") && m.ends_with("__") {
                continue;
            } else {
                Callee::Method {
                    class: name,
                    name: m,
                }
            };
            let params = if is_static(method, src) {
                read(inner)
            } else {
                read(inner).and_then(bound)
            };
            if let Some(params) = params {
                let class = Some(def);
                out.insert(
                    callee,
                    Function {
                        outer: method,
                        class,
                        params,
                    },
                );
            }
        }
    }
    out
}

fn is_static(outer: Node, src: &str) -> bool {
    decorators(outer, src).contains(&"staticmethod")
}

/// What a call through an instance passes: `params` without the first one,
/// which takes `self` or `cls`. `None` if none can take it.
fn bound(mut params: Vec<P>) -> Option<Vec<P>> {
    match params.first()?.kind {
        Kind::Positional | Kind::Either => {
            params.remove(0);
        }
        Kind::Variadic => {}
        Kind::Keyword => return None,
    }
    Some(params)
}

/// Whether every decorator of `function` keeps its parameters.
fn keeps_signature(
    function: &Function,
    home: &FileAnalysis,
    v: usize,
    modules: &PyModules,
) -> bool {
    let src = home.src[v];
    let scope = PyScope {
        path: home.path,
        modules: Some(modules),
    };
    let outer = function.outer;
    let mut c = outer.walk();
    let mut children = outer.named_children(&mut c);
    children.all(|d| {
        d.kind() != "decorator"
            || py_keeps_signature(d, src, scope)
            || function.class.is_some()
                && matches!(
                    d.named_child(0).and_then(|e| text(e, src)),
                    Some(
                        "staticmethod"
                            | "classmethod"
                            | "abstractmethod"
                            | "abc.abstractmethod"
                            | "override"
                            | "typing.override"
                    )
                )
    })
}

/// Whether a call to `callee` in version `v` surely runs `function`, as far
/// as its class decides.
fn certain<'a>(
    files: &[FileAnalysis<'a>],
    home: &FileAnalysis<'a>,
    v: usize,
    callee: Callee,
    function: &Function,
) -> bool {
    let Some(class) = function.class else {
        return true;
    };
    let src = home.src[v];
    if mentions(src, "setattr") || mentions(src, "__getattribute__") {
        return false;
    }
    let names = match callee {
        Callee::Method { name, .. } => vec![name],
        _ => vec!["__init__", "__new__"],
    };
    let Some(module) = std::iter::successors(Some(class), |n| n.parent()).last() else {
        return false;
    };
    let assigned = any_under(module, |n| {
        n.kind() == "attribute"
            && is_target(n)
            && n.child_by_field_name("attribute")
                .and_then(|a| text(a, src))
                .is_some_and(|a| names.contains(&a))
    });
    if assigned {
        return false;
    }
    match callee {
        Callee::Method { class: owner, name } => {
            let metaclass = class
                .child_by_field_name("superclasses")
                .and_then(|b| text(b, src))
                .is_some_and(|b| mentions(b, "metaclass"));
            !metaclass
                && !body_mentions(class, src, &names)
                && !overridden(files, home, v, class, owner, name)
        }
        _ => plain_constructor(module, class, src),
    }
}

/// Whether calling `class`, a top-level class of `module`, only runs its own
/// `__init__`: neither it nor a base may define `__new__` or have a
/// metaclass, and every base is `object`, `Exception`, `abc.ABC` or such a
/// class of the same file. The rules of arity's `py_constructor`.
fn plain_constructor(module: Node, class: Node, src: &str) -> bool {
    // Each class once, so a cycle of names ends.
    let mut seen = vec![class.id()];
    let mut todo = vec![class];
    while let Some(class) = todo.pop() {
        if body_mentions(class, src, &["__init__", "__new__"]) || defines(class, src, "__new__") {
            return false;
        }
        let Some(bases) = class.child_by_field_name("superclasses") else {
            continue;
        };
        for base in bases.named_children(&mut bases.walk()) {
            let name = match base.kind() {
                "comment" => continue,
                "identifier" => text(base, src),
                // `metaclass=M`, `*bases`, `Generic[T]`, `ns.Base`.
                _ => None,
            };
            match name.map(|name| base_class(module, name, src)) {
                Some(Base::Harmless) => {}
                Some(Base::Class(b)) => {
                    if !seen.contains(&b.id()) {
                        seen.push(b.id());
                        todo.push(b);
                    }
                }
                Some(Base::Unknown) | None => return false,
            }
        }
    }
    true
}

/// What a class gets from the base of some name.
enum Base<'t> {
    /// `object`, `Exception` or `abc.ABC`.
    Harmless,
    /// The only undecorated class of the file with this name.
    Class(Node<'t>),
    Unknown,
}

fn base_class<'t>(module: Node<'t>, name: &str, src: &str) -> Base<'t> {
    let uses = |n: Node| {
        any_under(n, |n| {
            n.kind() == "identifier" && text(n, src) == Some(name)
        })
    };
    let mut class = None;
    let mut from_abc = false;
    // A builtin may be used (`except Exception:`), a class of the file may
    // be rebound by any statement that does.
    let mut used = false;
    for stmt in module.named_children(&mut module.walk()) {
        let def = undecorated(stmt);
        if let Some(defined) = def_name(def, src) {
            if defined == name {
                if class.is_some() || stmt.kind() != "class_definition" {
                    return Base::Unknown;
                }
                class = Some(stmt);
            }
        } else if uses(stmt) {
            let abc = stmt.kind() == "import_from_statement"
                && stmt
                    .child_by_field_name("module_name")
                    .and_then(|m| text(m, src))
                    == Some("abc")
                && stmt
                    .children_by_field_name("name", &mut stmt.walk())
                    .any(|n| n.kind() == "dotted_name" && text(n, src) == Some("ABC"));
            let binds = any_under(stmt, |n| {
                n.kind() == "identifier" && text(n, src) == Some(name) && is_bound(n)
            });
            if abc && name == "ABC" {
                from_abc = true;
            } else if binds {
                return Base::Unknown;
            } else {
                used = true;
            }
        }
    }
    match class {
        Some(class) if !used && !from_abc => Base::Class(class),
        None if from_abc && !used => Base::Harmless,
        None if matches!(name, "object" | "Exception") => Base::Harmless,
        _ => Base::Unknown,
    }
}

/// Whether the body of `class` has a `def` called `name`.
fn defines(class: Node, src: &str, name: &str) -> bool {
    class.child_by_field_name("body").is_some_and(|body| {
        body.named_children(&mut body.walk()).any(|stmt| {
            let def = undecorated(stmt);
            def.kind() == "function_definition" && def_name(def, src) == Some(name)
        })
    })
}

/// Whether a statement in the body of `class` other than a `def` and the
/// docstring mentions one of `names`, and so may bind it.
fn body_mentions(class: Node, src: &str, names: &[&str]) -> bool {
    class.child_by_field_name("body").map_or(true, |body| {
        body.named_children(&mut body.walk()).any(|stmt| {
            let string = stmt.kind() == "expression_statement"
                && stmt.named_child_count() == 1
                && stmt.named_child(0).is_some_and(|e| e.kind() == "string");
            stmt.kind() != "comment"
                && !string
                && undecorated(stmt).kind() != "function_definition"
                && text(stmt, src).map_or(true, |t| names.iter().any(|n| mentions(t, n)))
        })
    })
}

/// Whether a subclass of `class` (the class `owner` of `home`) in version `v`
/// of the merge's files may override its method `name`: some class lists
/// `owner` as a base, and some other class binds `name`, not necessarily the
/// same one (`class E(Mixin, D)`).
fn overridden<'a>(
    files: &[FileAnalysis<'a>],
    home: &FileAnalysis<'a>,
    v: usize,
    class: Node,
    owner: &str,
    name: &str,
) -> bool {
    let mut subclassed = false;
    let mut bound = false;
    for f in files.iter().filter(|f| f.lang == Language::Python) {
        let src = f.src[v];
        if !mentions(src, owner) && !mentions(src, name) {
            continue;
        }
        let Some(tree) = f.tree(v).filter(|_| f.tree_ok(v)) else {
            return true;
        };
        walk(&tree, |n| match n.kind() {
            "class_definition" => {
                subclassed |= n
                    .child_by_field_name("superclasses")
                    .and_then(|b| text(b, src))
                    .is_some_and(|b| mentions(b, owner));
                let itself = std::ptr::eq(f, home) && n.byte_range() == class.byte_range();
                bound |= !itself && (defines(n, src, name) || body_mentions(n, src, &[name]));
            }
            // A subclass may list it under the other name.
            "aliased_import" => {
                subclassed |= text(n, src).is_some_and(|t| mentions(t, owner));
            }
            _ => {}
        });
    }
    subclassed && bound
}

/// Whether `found` holds for `node` or a node under it.
fn any_under<'t>(node: Node<'t>, mut found: impl FnMut(Node<'t>) -> bool) -> bool {
    let mut c = node.walk();
    loop {
        if found(c.node()) {
            return true;
        }
        if c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                return false;
            }
        }
    }
}

/// Whether a statement assigns to `node` or deletes it.
fn is_target(node: Node) -> bool {
    let mut at = node;
    while let Some(parent) = at.parent() {
        match parent.kind() {
            "pattern_list"
            | "tuple_pattern"
            | "list_pattern"
            | "list_splat_pattern"
            | "expression_list"
            | "tuple"
            | "list"
            | "parenthesized_expression" => at = parent,
            "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
                return parent
                    .child_by_field_name("left")
                    .is_some_and(|left| left.id() == at.id());
            }
            "delete_statement" | "as_pattern_target" => return true,
            _ => return false,
        }
    }
    false
}

/// Whether `name`, an `identifier` that is not a parameter, is bound there.
fn is_bound(name: Node) -> bool {
    is_target(name)
        || name.parent().is_some_and(|p| match p.kind() {
            // Imports and `case` patterns.
            "dotted_name" | "aliased_import" => true,
            "global_statement" | "nonlocal_statement" => true,
            "named_expression" | "function_definition" | "class_definition" => p
                .child_by_field_name("name")
                .is_some_and(|n| n.id() == name.id()),
            _ => false,
        })
}

/// The parameters of a `parameters` node; `None` if it has `**kwargs` or a
/// form that can't be read.
fn read_params<'a>(params: Node, src: &'a str) -> Option<Vec<P<'a>>> {
    let mut out: Vec<P> = Vec::new();
    for p in py_param_list(params) {
        let kind = match p.role {
            ParamRole::Required | ParamRole::Optional => Kind::Either,
            ParamRole::KeywordOnly => Kind::Keyword,
            ParamRole::Variadic => Kind::Variadic,
            ParamRole::Separator => {
                if p.node.kind() == "positional_separator" {
                    out.iter_mut().for_each(|p| p.kind = Kind::Positional);
                }
                continue;
            }
            ParamRole::KeywordSplat | ParamRole::NotArgument | ParamRole::Unknown => return None,
        };
        if kind == Kind::Variadic {
            out.push(P {
                name: "",
                kind,
                required: false,
            });
            continue;
        }
        let (name, required) = match p.node.kind() {
            "identifier" => (p.node, true),
            "typed_parameter" => (p.node.named_child(0)?, true),
            "default_parameter" | "typed_default_parameter" => {
                (p.node.child_by_field_name("name")?, false)
            }
            _ => return None,
        };
        if name.kind() != "identifier" {
            return None;
        }
        out.push(P {
            name: text(name, src)?,
            kind,
            required,
        });
    }
    Some(out)
}

/// Why `call` raises a `TypeError` on a function with `params`: the keywords
/// it can't pass (none if a count is wrong). `None` when the call fits.
fn misfit<'a>(params: &[P], call: &Call<'a>) -> Option<Vec<&'a str>> {
    let positional = || {
        params
            .iter()
            .filter(|p| matches!(p.kind, Kind::Positional | Kind::Either))
    };
    let variadic = params.iter().any(|p| p.kind == Kind::Variadic);
    let too_many = !variadic && call.positional > positional().count();
    // The parameters no positional argument fills.
    let open: Vec<&P> = positional()
        .skip(call.positional)
        .chain(params.iter().filter(|p| p.kind == Kind::Keyword))
        .collect();
    let takes = |p: &P, k: &str| p.kind != Kind::Positional && p.name == k;
    let rejected: Vec<&str> = call
        .keywords
        .iter()
        .copied()
        .filter(|k| !open.iter().any(|p| takes(p, k)))
        .collect();
    let missing = !call.partial
        && open
            .iter()
            .any(|p| p.required && !call.keywords.iter().any(|k| takes(p, k)));
    (too_many || missing || !rejected.is_empty()).then_some(rejected)
}

/// The files whose merged text has calls with keyword arguments that fit
/// `old` but not `new`; the entries of a file are adjacent. `None` if the
/// callee's own file is unknown.
fn broken_calls<'f, 'a>(
    files: &'f [FileAnalysis<'a>],
    home: &FileAnalysis<'a>,
    callee: Callee,
    old: &[P],
    new: &[P],
    forked: &Forked<'a>,
) -> Option<Vec<Broken<'f, 'a>>> {
    let mut out = Vec::new();
    let readable = files.iter().filter(|f| readable(f));
    for (f, via) in readable.flat_map(|f| Via::ALL.map(|via| (f, via))) {
        let Some(calls) = calls(files, f, home, MERGED, callee, via, forked) else {
            if via == Via::Name && std::ptr::eq(f, home) {
                return None;
            }
            continue;
        };
        let bad: Vec<_> = calls
            .iter()
            .filter(|c| !c.keywords.is_empty() && misfit(old, c).is_none())
            .filter_map(|c| misfit(new, c))
            // `K(a=1)` without a new required `b`: arity's tests
            // (`a_call_with_uncountable_arguments_is_no_finding`) want this
            // quiet for constructors.
            .filter(|rejected| !(rejected.is_empty() && matches!(callee, Callee::Constructor(_))))
            .collect();
        if !bad.is_empty() {
            out.push(Broken {
                file: f,
                via,
                count: bad.len(),
                rejected: bad.into_iter().flatten().collect(),
            });
        }
    }
    Some(out)
}

/// Whether version `v` of `f` has a call `<any object>.method(..)` that passes
/// one of `keywords`, or any keyword if there are none.
fn passes(f: &FileAnalysis, v: usize, method: &str, keywords: &BTreeSet<&str>) -> bool {
    let src = f.src[v];
    if !mentions(src, method) {
        return false;
    }
    let Some(tree) = f.tree(v) else {
        return true;
    };
    any_under(tree.root_node(), |n| {
        n.kind() == "call"
            && n.child_by_field_name("function").is_some_and(|function| {
                function.kind() == "attribute" && field_is(function, "attribute", method, src)
            })
            && n.child_by_field_name("arguments")
                .is_some_and(|args| has_keyword(args, keywords, src))
    })
}

/// Whether `args` passes one of `keywords`, or any keyword if there are none.
fn has_keyword(args: Node, keywords: &BTreeSet<&str>, src: &str) -> bool {
    args.named_children(&mut args.walk()).any(|arg| {
        arg.kind() == "keyword_argument"
            && (keywords.is_empty()
                || arg
                    .child_by_field_name("name")
                    .and_then(|n| text(n, src))
                    .map_or(true, |k| keywords.contains(k)))
    })
}

/// Whether version `v` of `f` has a call of anything that is given `name` or
/// `x.name` beside one of `keywords`, or any keyword if there are none:
/// `p(run, width=2)` after `from functools import partial as p`.
fn hands_over(f: &FileAnalysis, v: usize, name: &str, keywords: &BTreeSet<&str>) -> bool {
    let src = f.src[v];
    if !mentions(src, name) {
        return false;
    }
    let Some(tree) = f.tree(v) else {
        return true;
    };
    any_under(tree.root_node(), |n| {
        n.kind() == "argument_list"
            && n.parent().is_some_and(|p| p.kind() == "call")
            && has_keyword(n, keywords, src)
            && n.named_children(&mut n.walk())
                .any(|arg| dotted(arg, src).is_some_and(|d| d.last() == Some(&name)))
    })
}

/// The calls in version `v` of `f` to the `callee` of `home` made `via` its
/// name, its module, `super()`, its class, a parameter, a new instance or
/// `functools.partial`, without those whose arguments are unknown.
/// `None` when the name may mean something else there.
fn calls<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    callee: Callee,
    via: Via,
    forked: &Forked<'a>,
) -> Option<Vec<Call<'a>>> {
    if matches!(via, Via::Partial | Via::ModulePartial)
        && (matches!(callee, Callee::Method { .. }) || !mentions(f.src[v], "partial"))
    {
        return Some(Vec::new());
    }
    let by_super = via == Via::Super;
    if by_super {
        // An older version may make the same call as `B.__init__(self, ..)`.
        let src = f.src[v];
        let may_call = mentions(src, "super") || v != MERGED && mentions(src, "__init__");
        if !matches!(callee, Callee::Constructor(_)) || !may_call {
            return Some(Vec::new());
        }
    }
    let by_base = via == Via::Base;
    if by_base && !(matches!(callee, Callee::Constructor(_)) && mentions(f.src[v], "__init__")) {
        return Some(Vec::new());
    }
    let name = match callee {
        Callee::Method { class, name } if matches!(via, Via::Param | Via::New) => {
            let src = f.src[v];
            // `x.__m` means another name in a class.
            if !mentions(src, name) || !mentions(src, class) || name.starts_with("__") {
                return Some(Vec::new());
            }
            if ["setattr", "patch", "sys.modules"]
                .iter()
                .any(|word| mentions(src, word))
            {
                return None;
            }
            class
        }
        _ if matches!(via, Via::Param | Via::New) => return Some(Vec::new()),
        Callee::Function(name) | Callee::Constructor(name)
            if matches!(via, Via::Module | Via::ModulePartial) =>
        {
            return module_calls(files, f, home, v, name, via == Via::ModulePartial);
        }
        Callee::Method { .. } if via == Via::Module => return Some(Vec::new()),
        Callee::Function(name) | Callee::Constructor(name) => name,
        Callee::Method { class, name } if std::ptr::eq(f, home) => {
            return method_calls(home, v, class, name);
        }
        Callee::Method { .. } => return Some(Vec::new()),
    };
    let src = f.src[v];
    if !mentions(src, name) {
        return Some(Vec::new());
    }
    // Either may replace a constructor.
    if (by_super || by_base)
        && (mentions(home.src[v], "__init_subclass__") || mentions(src, "setattr"))
    {
        return None;
    }
    let tree = f.tree(v)?;
    let mut unsure = false;
    let mut defs = 0;
    let mut imports = Vec::new();
    let mut found = Vec::new();
    let mut subclasses = Vec::new();
    let mut explicit = Vec::new();
    let mut params = Vec::new();
    let mut partials = Vec::new();
    walk(&tree, |node| {
        if node.kind() == "wildcard_import" || by_super && replaces_super(node, src) {
            unsure = true;
        }
        if unsure || node.kind() != "identifier" || text(node, src) != Some(name) {
            return;
        }
        let Some(parent) = node.parent() else {
            unsure = true;
            return;
        };
        match parent.kind() {
            "call" => found.push(parent),
            "argument_list" if by_super => {
                subclasses.extend(parent.parent().filter(|p| p.kind() == "class_definition"));
            }
            // `B.__init__(self, ..)`, which may be the same call, or replaced.
            "attribute" if by_super && field_is(parent, "attribute", "__init__", src) => {
                unsure = true;
            }
            "attribute" if by_base && field_is(parent, "attribute", "__init__", src) => {
                match parent.parent().filter(|call| {
                    call.kind() == "call"
                        && call
                            .child_by_field_name("function")
                            .is_some_and(|function| function.id() == parent.id())
                }) {
                    Some(call) => explicit.push(call),
                    // `B.__init__ = f`, `g = B.__init__`.
                    None => unsure = true,
                }
            }
            // Not the base list of a class.
            "argument_list" if via == Via::Partial => partials.extend(
                parent
                    .parent()
                    .filter(|&p| partial_target(p, src).is_some_and(|t| t.id() == node.id())),
            ),
            "argument_list" | "keyword_argument" | "attribute" | "decorator"
            | "return_statement" => {}
            "function_definition" | "class_definition" if top_level(parent) => defs += 1,
            // An annotation, but not a type parameter or `type K = ..`.
            "type"
                if parent.parent().is_some_and(|p| {
                    matches!(
                        p.kind(),
                        "typed_parameter"
                            | "typed_default_parameter"
                            | "assignment"
                            | "function_definition"
                    )
                }) =>
            {
                params.extend(
                    parent.parent().filter(|p| {
                        matches!(p.kind(), "typed_parameter" | "typed_default_parameter")
                    }),
                );
            }
            "dotted_name" if parent.named_child_count() == 1 => match imported_from(parent) {
                Some(module) => imports.push(module),
                None => unsure = true,
            },
            _ => unsure = true,
        }
    });
    if unsure {
        return None;
    }
    let reached = match (defs, imports.as_slice()) {
        (_, []) => defs == 1 && std::ptr::eq(f, home),
        (0, [module]) => reaches(files, f, home, v, *module),
        _ => return None,
    };
    if !reached {
        return Some(Vec::new());
    }
    if via == Via::Partial {
        return read_partials(files, &partials, &tree, src, v);
    }
    if by_super {
        return super_calls(files, &subclasses, &tree, src, v, forked);
    }
    let with_keyword = |calls: &[Call]| calls.iter().any(|c| !c.keywords.is_empty());
    if by_base {
        let calls = base_calls(&explicit, name, &tree, src);
        // Which classes have several bases doesn't matter here, but a file
        // that replaces the constructor does.
        if v == MERGED && with_keyword(&calls) {
            forked.get_or_init(|| self::forked(files)).as_ref()?;
            let unread = files.iter().any(|f| {
                f.lang == Language::Python && !f.tree_ok(MERGED) && mentions(f.src[MERGED], name)
            });
            if unread {
                return None;
            }
        }
        return Some(calls);
    }
    if let (Via::Param | Via::New, Callee::Method { name: method, .. }) = (via, callee) {
        let calls = if via == Via::New {
            new_calls(&found, method, src)
        } else {
            param_calls(&params, method, src)
        };
        if with_keyword(&calls) {
            // The class may be bound to something else at home.
            if !std::ptr::eq(f, home) {
                let class = Callee::Constructor(name);
                self::calls(files, home, home, v, class, Via::Name, forked)?;
            }
            if v == MERGED && replaced(files, method) {
                return None;
            }
        }
        return Some(calls);
    }
    Some(read_calls(found, src))
}

/// Whether the `field` of `node` is spelled `name`.
fn field_is(node: Node, field: &str, name: &str, src: &str) -> bool {
    node.child_by_field_name(field).and_then(|n| text(n, src)) == Some(name)
}

/// Whether `node` uses the name `super` for anything but a call of it, and so
/// may bind it, or replaces the `__init__` of some class.
fn replaces_super(node: Node, src: &str) -> bool {
    match node.kind() {
        "identifier" => {
            text(node, src) == Some("super") && node.parent().map_or(true, |p| p.kind() != "call")
        }
        "attribute" => field_is(node, "attribute", "__init__", src) && is_target(node),
        _ => false,
    }
}

/// The `super().__init__(..)` calls in version `v` of a file that surely run
/// the constructor of the class each of `subclasses` lists as a base, without
/// those whose arguments are unknown. `None` when one of those classes may
/// mean something else by it.
fn super_calls<'a>(
    files: &[FileAnalysis<'a>],
    subclasses: &[Node],
    tree: &Tree,
    src: &'a str,
    v: usize,
    forked: &Forked<'a>,
) -> Option<Vec<Call<'a>>> {
    if subclasses.is_empty() {
        return Some(Vec::new());
    }
    let single: HashSet<usize> = definitions(tree.root_node(), src)
        .into_iter()
        .map(|(_, def, _)| def.id())
        .collect();
    let mut out = Vec::new();
    for &class in subclasses {
        if !(single.contains(&class.id()) && plain_subclass(class)) {
            if text(class, src).map_or(true, |t| mentions(t, "super")) {
                return None;
            }
            continue;
        }
        if body_mentions(class, src, &["__init__", "__new__"]) || defines(class, src, "__new__") {
            return None;
        }
        let init = definitions(class.child_by_field_name("body")?, src)
            .into_iter()
            .find(|(outer, def, name)| {
                *name == "__init__" && def.kind() == "function_definition" && outer.id() == def.id()
            });
        let Some((_, init, _)) = init else {
            // Decorated, or there are two.
            if defines(class, src, "__init__") {
                return None;
            }
            continue;
        };
        let mut found = Vec::new();
        let explicit = any_under(init.child_by_field_name("body")?, |n| {
            let Some(inner) = super_init(n, src) else {
                return false;
            };
            found.push(n);
            // `super(K, self)` may start further up.
            inner
                .child_by_field_name("arguments")
                .map_or(true, |a| a.named_child_count() != 0)
        });
        if explicit {
            return None;
        }
        // A call that may not run, or not from here, is no finding. A side
        // that has one may have been broken already.
        let (direct, indirect): (Vec<_>, Vec<_>) =
            found.into_iter().partition(|&call| runs_in(call, init));
        let with_keyword = |calls: &[Call]| calls.iter().any(|c| !c.keywords.is_empty());
        if v != MERGED && with_keyword(&read_calls(indirect, src)) {
            return None;
        }
        let calls = read_calls(direct, src);
        if v == MERGED && with_keyword(&calls) {
            let name = def_name(class, src)?;
            let forked = forked.get_or_init(|| self::forked(files)).as_ref()?;
            let unread = files.iter().any(|f| {
                f.lang == Language::Python && !f.tree_ok(MERGED) && mentions(f.src[MERGED], name)
            });
            if unread || forked.contains(name) {
                return None;
            }
        }
        out.extend(calls);
    }
    Some(out)
}

/// Those of `calls`, each a `B.__init__(..)` for the class called `base`, that
/// are surely made on the instance itself: in the only `__init__` of a plain
/// class with this one base, which passes its own first parameter on. Without
/// those whose arguments are unknown, and without `self` in the count.
fn base_calls<'a>(calls: &[Node], base: &str, tree: &Tree, src: &'a str) -> Vec<Call<'a>> {
    if calls.is_empty() {
        return Vec::new();
    }
    let single: HashSet<usize> = definitions(tree.root_node(), src)
        .into_iter()
        .map(|(_, def, _)| def.id())
        .collect();
    let on_self = |call: Node| -> Option<bool> {
        let init = function_around(call)?;
        // Not a block for a decorated `__init__`.
        let body = init.parent()?;
        let class = body.parent().filter(|c| c.kind() == "class_definition")?;
        let bases = class.child_by_field_name("superclasses")?;
        let params = py_param_list(init.child_by_field_name("parameters")?);
        let first = params
            .first()
            .filter(|p| matches!(p.role, ParamRole::Required))?;
        let itself = param_name(first.node, src)?;
        let args = call.child_by_field_name("arguments")?;
        let passed = args
            .named_children(&mut args.walk())
            .find(|a| a.kind() != "comment")?;
        Some(
            runs_in(call, init)
                && single.contains(&class.id())
                && plain_subclass(class)
                && bases
                    .named_children(&mut bases.walk())
                    .any(|b| b.kind() == "identifier" && text(b, src) == Some(base))
                && !defines(class, src, "__new__")
                && !body_mentions(class, src, &["__init__", "__new__"])
                && definitions(body, src)
                    .iter()
                    .any(|(outer, _, name)| outer.id() == init.id() && *name == "__init__")
                && passed.kind() == "identifier"
                && text(passed, src) == Some(itself)
                && !rebinds(init.child_by_field_name("body")?, itself, src),
        )
    };
    let kept = calls
        .iter()
        .copied()
        .filter(|&call| on_self(call) == Some(true))
        .collect();
    read_calls(kept, src)
        .into_iter()
        .filter_map(|mut call| {
            call.positional = call.positional.checked_sub(1)?;
            Some(call)
        })
        .collect()
}

/// The `x.method(..)` calls on each `x` of `params`, parameters annotated with
/// the class of `method`, without those whose arguments are unknown. Only in
/// an undecorated function of the module or of a top-level class, the only one
/// of its name there, that surely leaves `x` as it was passed.
fn param_calls<'a>(params: &[Node], method: &str, src: &'a str) -> Vec<Call<'a>> {
    let calls_on = |param: Node| -> Option<Vec<Call<'a>>> {
        let name = match param.kind() {
            "typed_parameter" => param.named_child(0)?,
            _ => param.child_by_field_name("name")?,
        };
        // `*x: K` is a tuple. `method_calls` reads those on `self`.
        if name.kind() != "identifier" {
            return None;
        }
        let name = text(name, src).filter(|n| !matches!(*n, "self" | "cls"))?;
        let def = function_around(param)?;
        let scope = def.parent()?;
        let of_class = |scope: Node| {
            scope
                .parent()
                .is_some_and(|c| c.kind() == "class_definition" && top_level(c))
        };
        let single = (scope.kind() == "module" || of_class(scope))
            && definitions(scope, src)
                .iter()
                .any(|(outer, _, _)| outer.id() == def.id());
        let body = def.child_by_field_name("body")?;
        if !single || mentions(text(body, src)?, "isinstance") || rebinds(body, name, src) {
            return None;
        }
        let mut found = Vec::new();
        any_under(body, |n| {
            let on_param = n.kind() == "call"
                && n.child_by_field_name("function").is_some_and(|function| {
                    function.kind() == "attribute"
                        && field_is(function, "attribute", method, src)
                        && function
                            .child_by_field_name("object")
                            .is_some_and(|x| x.kind() == "identifier" && text(x, src) == Some(name))
                });
            if on_param && runs_in(n, def) {
                found.push(n);
            }
            false
        });
        Some(read_calls(found, src))
    };
    params
        .iter()
        .copied()
        .filter_map(calls_on)
        .flatten()
        .collect()
}

/// The `K(..).method(..)` calls on each `K(..)` of `made`, calls of the class
/// of `method`, without those whose arguments are unknown and those in a `try`
/// or `with` statement, which may handle the error.
fn new_calls<'a>(made: &[Node], method: &str, src: &'a str) -> Vec<Call<'a>> {
    let call_on = |new: Node<'_>| {
        let function = new.parent().filter(|p| {
            p.kind() == "attribute"
                && p.child_by_field_name("object")
                    .is_some_and(|object| object.id() == new.id())
                && field_is(*p, "attribute", method, src)
        })?;
        let call = function.parent().filter(|p| {
            p.kind() == "call"
                && p.child_by_field_name("function")
                    .is_some_and(|f| f.id() == function.id())
        })?;
        let handled = std::iter::successors(call.parent(), |n| n.parent())
            .any(|n| matches!(n.kind(), "try_statement" | "with_statement"));
        (!handled).then(|| read_call(call, src)).flatten()
    };
    made.iter().copied().filter_map(call_on).collect()
}

/// The innermost `function_definition` around `node`.
fn function_around(node: Node) -> Option<Node> {
    std::iter::successors(node.parent(), |n| n.parent()).find(|n| n.kind() == "function_definition")
}

/// Whether something under `node` may bind `name`.
fn rebinds(node: Node, name: &str, src: &str) -> bool {
    any_under(node, |n| {
        n.kind() == "identifier"
            && text(n, src) == Some(name)
            && (is_bound(n)
                // `case [*x]` and `case y as x`.
                || n.parent()
                    .is_some_and(|p| matches!(p.kind(), "splat_pattern" | "as_pattern")))
    })
}

/// Whether a merged file may replace the method `name` of some class or
/// instance, or can't be read.
fn replaced(files: &[FileAnalysis], name: &str) -> bool {
    files.iter().any(|f| {
        let src = f.src[MERGED];
        if f.lang != Language::Python || !mentions(src, name) {
            return false;
        }
        let quoted = [format!("\"{name}\""), format!("'{name}'")];
        if mentions(src, "setattr") && quoted.iter().any(|q| src.contains(q)) {
            return true;
        }
        let Some(tree) = f.tree(MERGED).filter(|_| f.tree_ok(MERGED)) else {
            return true;
        };
        any_under(tree.root_node(), |n| {
            n.kind() == "attribute" && field_is(n, "attribute", name, src) && is_target(n)
        })
    })
}

/// Whether `class` is an undecorated statement of the module with one base,
/// given by its name, and no metaclass, class argument or type parameter.
fn plain_subclass(class: Node) -> bool {
    let Some(bases) = class.child_by_field_name("superclasses") else {
        return false;
    };
    let mut c = bases.walk();
    let mut bases = bases
        .named_children(&mut c)
        .filter(|b| b.kind() != "comment");
    let one = bases.next().is_some_and(|b| b.kind() == "identifier") && bases.next().is_none();
    one && class.child_by_field_name("type_parameters").is_none()
        && class.parent().is_some_and(|p| p.kind() == "module")
}

/// The `super(..)` in `call` if that is `super(..).__init__(..)`.
fn super_init<'t>(call: Node<'t>, src: &str) -> Option<Node<'t>> {
    if call.kind() != "call" {
        return None;
    }
    let function = call.child_by_field_name("function")?;
    if function.kind() != "attribute" || !field_is(function, "attribute", "__init__", src) {
        return None;
    }
    let object = function.child_by_field_name("object")?;
    (object.kind() == "call" && field_is(object, "function", "super", src)).then_some(object)
}

/// Whether nothing between `call` and the method `def` around it runs the
/// call on its own or may handle what it raises.
fn runs_in(call: Node, def: Node) -> bool {
    std::iter::successors(call.parent(), |n| n.parent())
        .take_while(|n| n.id() != def.id())
        .all(|n| {
            !matches!(
                n.kind(),
                "function_definition"
                    | "lambda"
                    | "class_definition"
                    | "list_comprehension"
                    | "set_comprehension"
                    | "dictionary_comprehension"
                    | "generator_expression"
                    | "try_statement"
                    | "with_statement"
            )
        })
}

/// The names of every class that one with several bases descends from in the
/// merged files: `super()` in it may then reach a class beside its own base.
/// `None` if a file replaces the `__init__` of a class. Files that can't be
/// read are left out.
fn forked<'a>(files: &[FileAnalysis<'a>]) -> Option<HashSet<&'a str>> {
    // The words in the base of each class with one, and in the name of each
    // import under another one.
    let mut above: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut todo: Vec<&str> = Vec::new();
    let python = |f: &&FileAnalysis| f.lang == Language::Python && f.tree_ok(MERGED);
    for f in files.iter().filter(python) {
        let src = f.src[MERGED];
        let quoted = ["\"__init__\"", "'__init__'"];
        if mentions(src, "setattr") && quoted.iter().any(|q| src.contains(q)) {
            return None;
        }
        let tree = f.tree(MERGED)?;
        let mut replaced = false;
        walk(&tree, |n| {
            let (name, bases) = match n.kind() {
                "class_definition" => ("name", "superclasses"),
                "aliased_import" => ("alias", "name"),
                "attribute" => {
                    replaced |= field_is(n, "attribute", "__init__", src) && is_target(n);
                    return;
                }
                _ => return,
            };
            let Some(bases) = n.child_by_field_name(bases) else {
                return;
            };
            let name = n.child_by_field_name(name).and_then(|n| text(n, src));
            let (Some(name), Some(listed)) = (name, text(bases, src)) else {
                return;
            };
            let words = listed
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .filter(|w| !w.is_empty());
            let several = n.kind() == "class_definition"
                && bases
                    .named_children(&mut bases.walk())
                    .filter(|b| !matches!(b.kind(), "comment" | "keyword_argument"))
                    .map(|b| if b.kind() == "list_splat" { 2 } else { 1 })
                    .sum::<usize>()
                    > 1;
            if several {
                todo.extend(words);
            } else {
                above.entry(name).or_default().extend(words);
            }
        });
        if replaced {
            return None;
        }
    }
    let mut out = HashSet::new();
    while let Some(name) = todo.pop() {
        if out.insert(name) {
            todo.extend(above.remove(name).into_iter().flatten());
        }
    }
    Some(out)
}

/// The arguments of the calls `found` in `src`, without those that are
/// unknown or whose `TypeError` is handled.
fn read_calls<'a>(found: Vec<Node>, src: &'a str) -> Vec<Call<'a>> {
    let guards = mentions(src, "TypeError");
    found
        .into_iter()
        .filter(|&call| !(guards && guarded(call, src)))
        .filter_map(|call| read_call(call, src))
        .collect()
}

/// Whether `module`, the name of a module that `f` imports, is `home` in
/// version `v` and no other file of the merge.
fn reaches<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    module: Node,
) -> bool {
    let paths = f.path.and_then(|p| py_module_paths(module, p, f.src[v]));
    let mut present = files.iter().filter(|m| {
        m.lang == Language::Python
            && !m.src[v].is_empty()
            && m.path
                .is_some_and(|p| paths.iter().flatten().any(|c| c == p))
    });
    match (present.next(), present.next()) {
        (Some(only), None) => std::ptr::eq(only, home),
        _ => false,
    }
}

/// The last part of the name that the module at `path` is imported by.
fn module_stem(path: &str) -> Option<&str> {
    let path = path.strip_suffix(".py")?;
    let path = path.strip_suffix("/__init__").unwrap_or(path);
    path.rsplit('/').next()
}

/// What one module of an `import` statement binds.
struct ModuleImport<'t, 'a> {
    /// The `dotted_name` of the module.
    module: Node<'t>,
    /// Its parts.
    parts: Vec<&'a str>,
    /// What the file calls it: `a.b`, or the alias.
    chain: Vec<&'a str>,
    /// What the first name of `chain` is bound to: `a` for `import a.b`,
    /// `a.b` for `import a.b as m`.
    target: Vec<&'a str>,
    top_level: bool,
}

/// The modules an `import_statement` imports; `None` if one can't be read.
fn module_imports<'t, 'a>(statement: Node<'t>, src: &'a str) -> Option<Vec<ModuleImport<'t, 'a>>> {
    let top_level = statement.parent().is_some_and(|p| p.kind() == "module");
    let read = |name: Node<'t>| {
        let (module, alias) = match name.kind() {
            "aliased_import" => (
                name.child_by_field_name("name")?,
                Some(text(name.child_by_field_name("alias")?, src)?),
            ),
            _ => (name, None),
        };
        let parts = module
            .named_children(&mut module.walk())
            .filter(|p| p.kind() == "identifier")
            .map(|p| text(p, src))
            .collect::<Option<Vec<_>>>()?;
        let (chain, target) = match alias {
            Some(alias) => (vec![alias], parts.clone()),
            None => (parts.clone(), vec![*parts.first()?]),
        };
        Some(ModuleImport {
            module,
            parts,
            chain,
            target,
            top_level,
        })
    };
    statement
        .children_by_field_name("name", &mut statement.walk())
        .map(read)
        .collect()
}

/// The calls in version `v` of `f` to `name`, a function or class of `home`,
/// through an imported module (`x.name(..)`), without those whose arguments
/// are unknown. `None` when the module's name may mean something else there,
/// or its `name` may be replaced. With `partial`, those a `functools.partial`
/// makes (`partial(x.name, ..)`) instead.
fn module_calls<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    name: &str,
    partial: bool,
) -> Option<Vec<Call<'a>>> {
    let src = f.src[v];
    let stem = home.path.and_then(module_stem);
    if std::ptr::eq(f, home)
        || f.path.is_none()
        || !mentions(src, name)
        || !stem.is_some_and(|stem| mentions(src, stem))
    {
        return Some(Vec::new());
    }
    let tree = f.tree(v)?;
    let mut imports = Vec::new();
    let mut unread = false;
    walk(&tree, |n| {
        if n.kind() == "import_statement" {
            match module_imports(n, src) {
                Some(more) => imports.extend(more),
                None => unread = true,
            }
        }
    });
    if unread {
        return None;
    }
    let kept: Vec<&ModuleImport> = imports
        .iter()
        .filter(|i| reaches(files, f, home, v, i.module))
        .collect();
    if kept.is_empty() {
        return Some(Vec::new());
    }
    let rebound = |k: &ModuleImport| {
        imports
            .iter()
            .any(|i| i.chain.first() == k.chain.first() && i.target != k.target)
    };
    // `pkg/__init__.py` may bind `x` of `import pkg.x` to something else.
    let hidden = |k: &ModuleImport| {
        files.iter().any(|m| {
            !std::ptr::eq(m, home)
                && m.path
                    .is_some_and(|p| p.rsplit('/').next() == Some("__init__.py"))
                && k.parts.iter().skip(1).any(|part| mentions(m.src[v], part))
        })
    };
    if kept.iter().any(|k| !k.top_level || rebound(k) || hidden(k))
        || ["setattr", "patch", "sys.modules"]
            .iter()
            .any(|word| mentions(src, word))
    {
        return None;
    }
    // `x.k` itself, a module on the way to it, or something in it
    // (`x.K.__init__`).
    let replaces = |target: &[&str]| {
        kept.iter().any(|k| {
            let full = k.chain.iter().copied().chain([name]);
            full.zip(target).all(|(a, b)| a == *b)
        })
    };
    let mut found = Vec::new();
    let mut aliases: Vec<&str> = Vec::new();
    let unsure = any_under(tree.root_node(), |n| match n.kind() {
        "wildcard_import" => true,
        "identifier" => {
            let id = text(n, src);
            let mut named = kept
                .iter()
                .filter(|k| k.chain.first().copied() == id)
                .peekable();
            if named.peek().is_none() || keeps_module(n) {
                return false;
            }
            match module_alias(n, src) {
                // For `import a.b`, `a` is the package.
                Some(alias) if named.all(|k| k.chain.len() == 1) => {
                    aliases.push(alias);
                    false
                }
                _ => true,
            }
        }
        "attribute" => is_target(n) && dotted(n, src).is_some_and(|t| replaces(&t)),
        "call" => {
            let function = if partial {
                partial_target(n, src)
            } else {
                n.child_by_field_name("function")
            };
            let callee = function.and_then(|function| dotted(function, src));
            if let Some((last, object)) = callee.as_deref().and_then(<[_]>::split_last) {
                if *last == name && kept.iter().any(|k| k.chain == object) {
                    found.push(n);
                }
            }
            false
        }
        _ => false,
    });
    if unsure || !aliases.is_empty() && !unused(files, f, v, &tree, &aliases) {
        return None;
    }
    if partial {
        return read_partials(files, &found, &tree, src, v);
    }
    Some(read_calls(found, src))
}

/// The `f` of `call` if that is `partial(f, ..)` or `functools.partial(f, ..)`.
fn partial_target<'t>(call: Node<'t>, src: &str) -> Option<Node<'t>> {
    if call.kind() != "call" {
        return None;
    }
    let function = dotted(call.child_by_field_name("function")?, src)?;
    if !matches!(function.as_slice(), ["partial"] | ["functools", "partial"]) {
        return None;
    }
    let args = call
        .child_by_field_name("arguments")
        .filter(|a| a.kind() == "argument_list")?;
    let mut c = args.walk();
    let first = args
        .named_children(&mut c)
        .find(|arg| arg.kind() != "comment");
    first
}

/// The calls that `found`, each a [`partial_target`] call in version `v` of a
/// file, make of their first argument, without those whose arguments are
/// unknown. `None` when they may not be made by `functools.partial`, or when
/// the file may handle the error where it calls the result.
fn read_partials<'a>(
    files: &[FileAnalysis],
    found: &[Node],
    tree: &Tree,
    src: &'a str,
    v: usize,
) -> Option<Vec<Call<'a>>> {
    if found.is_empty() {
        return Some(Vec::new());
    }
    let doubtful = ["TypeError", "setattr", "patch", "sys.modules"]
        .iter()
        .any(|word| mentions(src, word));
    let shadowed = || {
        files.iter().any(|m| {
            m.lang == Language::Python
                && !m.src[v].is_empty()
                && m.path.and_then(module_stem) == Some("functools")
        })
    };
    if doubtful || shadowed() {
        return None;
    }
    let made_by = |kind: &str| {
        found.iter().any(|call| {
            call.child_by_field_name("function")
                .is_some_and(|function| function.kind() == kind)
        })
    };
    for (kind, word) in [("identifier", "partial"), ("attribute", "functools")] {
        if made_by(kind) && !from_functools(tree, src, word) {
            return None;
        }
    }
    let calls = found.iter().filter_map(|&call| {
        let mut call = read_call(call, src)?;
        // The function itself.
        call.positional = call.positional.checked_sub(1)?;
        call.partial = true;
        Some(call)
    });
    Some(calls.collect())
}

/// Whether `word`, `partial` or `functools`, surely means that function or
/// module of the standard library all over the file: a top-level statement
/// imports it from there, and nothing else may bind it or replace
/// `functools.partial`.
fn from_functools(tree: &Tree, src: &str, word: &str) -> bool {
    let at_top = |statement: Node| statement.parent().is_some_and(|p| p.kind() == "module");
    let mut imported = false;
    let unsure = any_under(tree.root_node(), |n| {
        if n.kind() == "attribute" {
            return is_target(n) && dotted(n, src).is_some_and(|d| d == ["functools", "partial"]);
        }
        if n.kind() != "identifier" || text(n, src) != Some(word) {
            return false;
        }
        let Some(parent) = n.parent() else {
            return true;
        };
        match parent.kind() {
            "call" | "argument_list" | "keyword_argument" | "attribute" | "decorator"
            | "return_statement" => false,
            "dotted_name" if parent.named_child_count() == 1 => {
                let Some(statement) = parent.parent() else {
                    return true;
                };
                let good = match statement.kind() {
                    "import_statement" => word == "functools" && at_top(statement),
                    "import_from_statement" => match imported_from(parent) {
                        Some(module) => {
                            word == "partial"
                                && text(module, src) == Some("functools")
                                && at_top(statement)
                        }
                        // `from functools import wraps` binds neither.
                        None => return false,
                    },
                    _ => false,
                };
                imported |= good;
                !good
            }
            _ => true,
        }
    });
    imported && !unsure
}

/// The names of `a.b.c`; `None` for any other expression.
fn dotted<'a>(node: Node, src: &'a str) -> Option<Vec<&'a str>> {
    let mut out = Vec::new();
    let mut at = node;
    while at.kind() == "attribute" {
        out.push(text(at.child_by_field_name("attribute")?, src)?);
        at = at.child_by_field_name("object")?;
    }
    if at.kind() != "identifier" {
        return None;
    }
    out.push(text(at, src)?);
    out.reverse();
    Some(out)
}

/// Whether `name`, an `identifier` spelled like an imported module, neither
/// binds that name nor passes the module on. A top-level `import` binds it,
/// but [`module_calls`] has read those.
fn keeps_module(name: Node) -> bool {
    let Some(parent) = name.parent() else {
        return false;
    };
    let read = |n: Node| {
        n.kind() == "import_statement" && n.parent().is_some_and(|p| p.kind() == "module")
    };
    match parent.kind() {
        "attribute" => true,
        "keyword_argument" => parent
            .child_by_field_name("name")
            .is_some_and(|n| n.id() == name.id()),
        // The alias: `import a as x`.
        "aliased_import" => parent.parent().is_some_and(read),
        "dotted_name" => parent.parent().is_some_and(|p| match p.kind() {
            // `from .x import j` and `from z import x as j`.
            "relative_import" | "aliased_import" => true,
            "import_from_statement" => p
                .child_by_field_name("module_name")
                .is_some_and(|m| m.id() == parent.id()),
            _ => read(p),
        }),
        _ => false,
    }
}

/// The `Z` of a top-level statement `Z = x`, where `name` is that `x`. Such a
/// second name for a module is harmless while it is [`unused`]. `None` for any
/// other use of `name`.
fn module_alias<'a>(name: Node, src: &'a str) -> Option<&'a str> {
    let assignment = name.parent().filter(|p| p.kind() == "assignment")?;
    let statement = assignment
        .parent()
        .filter(|p| p.kind() == "expression_statement")?;
    let right = assignment.child_by_field_name("right")?;
    let left = assignment.child_by_field_name("left")?;
    let plain = right.id() == name.id()
        && left.kind() == "identifier"
        && assignment.child_by_field_name("type").is_none()
        && statement.parent().is_some_and(|p| p.kind() == "module");
    if plain {
        text(left, src)
    } else {
        None
    }
}

/// Whether nothing in version `v` uses the `aliases` that `f`, whose tree is
/// `tree`, gives a module: neither `f` itself, but for the assignments
/// [`module_alias`] found, nor another Python file of the merge. `Z.k = g`
/// would replace what `x.k(..)` calls, and `Z.k(..)` may be the same call.
fn unused<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    v: usize,
    tree: &Tree,
    aliases: &[&str],
) -> bool {
    let mut uses = 0;
    walk(tree, |n| {
        if n.kind() == "identifier" && text(n, f.src[v]).is_some_and(|t| aliases.contains(&t)) {
            uses += 1;
        }
    });
    uses == aliases.len()
        && !files.iter().any(|m| {
            m.lang == Language::Python
                && !std::ptr::eq(m, f)
                && aliases.iter().any(|alias| mentions(m.src[v], alias))
        })
}

/// The `self.name(..)` calls in the methods of the top-level class `class` of
/// `home`, without those whose arguments are unknown. `None` when `self` may
/// be something else.
fn method_calls<'a>(
    home: &FileAnalysis<'a>,
    v: usize,
    class: &str,
    name: &str,
) -> Option<Vec<Call<'a>>> {
    let src = home.src[v];
    let tree = home.tree(v)?;
    let (_, class, _) = definitions(tree.root_node(), src)
        .into_iter()
        .find(|(_, def, n)| def.kind() == "class_definition" && *n == class)?;
    let body = class.child_by_field_name("body")?;
    let guards = mentions(src, "TypeError");
    let mut out = Vec::new();
    for outer in body.named_children(&mut body.walk()) {
        let def = undecorated(outer);
        if def.kind() != "function_definition" || !takes_self(outer, def, src) {
            continue;
        }
        let Some(body) = def.child_by_field_name("body") else {
            continue;
        };
        let mut found = Vec::new();
        any_under(body, |n| {
            if n.kind() == "call" && is_self_call(n, name, src) && !own_self(n, def, src) {
                found.push(n);
            }
            false
        });
        if found.is_empty() {
            continue;
        }
        let rebound = any_under(body, |n| {
            n.kind() == "identifier" && text(n, src) == Some("self") && is_bound(n)
        });
        if rebound {
            return None;
        }
        out.extend(
            found
                .into_iter()
                .filter(|&call| !(guards && guarded(call, src)))
                .filter_map(|call| read_call(call, src)),
        );
    }
    Some(out)
}

/// Whether the method `def` gets its instance as `self`.
fn takes_self(outer: Node, def: Node, src: &str) -> bool {
    let first = def
        .child_by_field_name("parameters")
        .and_then(|p| py_param_list(p).into_iter().next());
    first.is_some_and(|p| param_name(p.node, src) == Some("self"))
        && !decorators(outer, src)
            .iter()
            .any(|d| matches!(*d, "staticmethod" | "classmethod"))
}

/// The name of a parameter, without the `*` or `**`.
fn param_name<'a>(param: Node, src: &'a str) -> Option<&'a str> {
    let name = match param.kind() {
        "typed_parameter" => param.named_child(0)?,
        "default_parameter" | "typed_default_parameter" => param.child_by_field_name("name")?,
        _ => param,
    };
    text(name, src).map(|t| t.trim_start_matches('*'))
}

fn is_self_call(call: Node, name: &str, src: &str) -> bool {
    let Some(f) = call
        .child_by_field_name("function")
        .filter(|f| f.kind() == "attribute")
    else {
        return false;
    };
    let field = |field| f.child_by_field_name(field).and_then(|n| text(n, src));
    field("object") == Some("self") && field("attribute") == Some(name)
}

/// Whether `call`, in the method `def`, is in a class, function or lambda of
/// its own that may give `self` another meaning.
fn own_self(call: Node, def: Node, src: &str) -> bool {
    std::iter::successors(call.parent(), |n| n.parent())
        .take_while(|n| n.id() != def.id())
        .any(|n| match n.kind() {
            "class_definition" => true,
            "function_definition" | "lambda" => {
                n.child_by_field_name("parameters").is_some_and(|p| {
                    py_param_list(p)
                        .iter()
                        .any(|p| param_name(p.node, src) == Some("self"))
                })
            }
            _ => false,
        })
}

/// Whether a `function_definition` or `class_definition` is a statement of the module itself.
fn top_level(def: Node) -> bool {
    let parent = match def.parent() {
        Some(p) if p.kind() == "decorated_definition" => p.parent(),
        p => p,
    };
    parent.is_some_and(|p| p.kind() == "module")
}

/// The module of the `from M import name` that `name`, a `dotted_name`, is
/// imported by without an alias.
fn imported_from(name: Node) -> Option<Node> {
    let statement = name.parent()?;
    if statement.kind() != "import_from_statement" {
        return None;
    }
    let module = statement.child_by_field_name("module_name")?;
    (module.id() != name.id()).then_some(module)
}

/// Whether `call` is in a `try` or `with` statement that names `TypeError`.
fn guarded(call: Node, src: &str) -> bool {
    std::iter::successors(call.parent(), |n| n.parent()).any(|n| {
        matches!(n.kind(), "try_statement" | "with_statement")
            && text(n, src).map_or(true, |t| mentions(t, "TypeError"))
    })
}

/// The arguments of a `call`; `None` if their number or names are unknown.
fn read_call<'a>(call: Node, src: &'a str) -> Option<Call<'a>> {
    let args = call
        .child_by_field_name("arguments")
        .filter(|a| a.kind() == "argument_list")?;
    let mut out = Call {
        positional: 0,
        keywords: Vec::new(),
        partial: false,
    };
    for arg in args.named_children(&mut args.walk()) {
        match arg.kind() {
            "comment" => {}
            "list_splat" | "dictionary_splat" | "parenthesized_list_splat" => return None,
            "keyword_argument" => out
                .keywords
                .push(text(arg.child_by_field_name("name")?, src)?),
            _ => out.positional += 1,
        }
    }
    Some(out)
}
