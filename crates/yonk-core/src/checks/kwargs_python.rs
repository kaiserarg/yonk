//! Python keyword arguments: one side renamed or removed a parameter of a
//! function (or changed how it can be passed) while the other side added a
//! call that passes it by name. The edits don't touch, so the merge is clean,
//! and the call raises a `TypeError` at runtime. It is reported as a
//! [`FindingKind::ArityMismatch`]: [`arity`](super::arity) counts positional
//! arguments and skips every call that has a keyword argument, and this check
//! covers those.
//!
//! # What counts
//!
//! The function is a top-level `def` whose parameters are known in all four
//! versions, changed on exactly one side, and merged as that side wrote them.
//! A call is one to its bare name, in its own file or in a file of the merge
//! that imports it with `from M import name`. A finding needs a merged call
//! with a keyword argument that fits the old parameters and not the new ones,
//! while every call in base, ours and theirs fits the parameters of its own
//! version. The rest is unknown, and reports nothing:
//!
//! - a function that takes `**kwargs`, is defined twice, or has a decorator
//!   that may change its signature (arity's rules);
//! - a file that uses the name in any way but calling it, passing it on or
//!   returning it (a parameter, an assignment, a nested `def`, an import
//!   under another name, ...), or that has a star import;
//! - a call with `*args` or `**kwargs`, or inside a `try` or `with` statement
//!   that names `TypeError`.
//!
//! Methods, classes and calls through a module (`mod.k(..)`) are not followed.
//!
//! # Cost
//!
//! Only the top-level statements are read unless one side changed a
//! function's parameters. Then the merged trees that mention the function are
//! walked, and the other versions only if a call there no longer fits.

use super::arity::{
    py_keeps_signature, py_module_paths, py_param_list, ParamRole, PyModules, PyScope,
};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::Language;
use std::collections::{BTreeSet, HashMap};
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

/// A top-level function of one version.
#[derive(Debug)]
struct Function<'t, 'a> {
    /// The `function_definition`, or the `decorated_definition` around it.
    outer: Node<'t>,
    params: Vec<P<'a>>,
}

/// The arguments of one call.
#[derive(Debug)]
struct Call<'a> {
    positional: usize,
    keywords: Vec<&'a str>,
}

pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    // Built only once a call no longer fits.
    let mut modules: Option<[PyModules; 4]> = None;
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
        for (&name, b) in &base {
            let (Some(b), Some(Some(o)), Some(Some(t)), Some(Some(m))) =
                (b, ours.get(name), theirs.get(name), merged.get(name))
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
            let Some(broken) = broken_calls(files, home, name, &b.params, &new.params) else {
                continue;
            };
            if broken.is_empty() {
                continue;
            }
            let fits = [(BASE, &b.params), (OURS, &o.params), (THEIRS, &t.params)]
                .into_iter()
                .all(|(v, params)| {
                    files.iter().filter(|f| readable(f)).all(|f| {
                        match calls(files, f, home, v, name) {
                            Some(calls) => calls.iter().all(|c| misfit(params, c).is_none()),
                            // Unknown in a caller only silences that caller.
                            None => !std::ptr::eq(f, home),
                        }
                    })
                });
            if !fits {
                continue;
            }
            let modules = modules.get_or_insert_with(|| {
                [BASE, OURS, THEIRS, MERGED].map(|v| PyModules::new(files, v, &[]))
            });
            let plain = [b, o, t, m].iter().zip(&*modules).zip(home.src).all(
                |((function, modules), src)| {
                    let scope = PyScope {
                        path: home.path,
                        modules: Some(modules),
                    };
                    let mut c = function.outer.walk();
                    let mut children = function.outer.named_children(&mut c);
                    children.all(|d| d.kind() != "decorator" || py_keeps_signature(d, src, scope))
                },
            );
            if !plain {
                continue;
            }
            for (f, count, rejected) in broken {
                let known = [BASE, OURS, THEIRS]
                    .into_iter()
                    .all(|v| calls(files, f, home, v, name).is_some());
                let repeated = out.iter().any(|x| {
                    x.kind == FindingKind::ArityMismatch
                        && x.path.as_deref() == f.path
                        && x.symbol == name
                });
                if known && !repeated {
                    out.push(finding(f.path, name, side, count, &rejected));
                }
            }
        }
    }
}

fn finding(
    path: Option<&str>,
    name: &str,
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
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: name.to_string(),
        side: Some(side),
        message: format!(
            "{} changed the parameters of `{name}`, but {} added {count} call{plural} {what}, \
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

/// The top-level functions of the version with this `tree` and `src`, by
/// name; `None` for one whose parameters are unknown or that is defined
/// twice.
fn functions<'t, 'a>(tree: &'t Tree, src: &'a str) -> HashMap<&'a str, Option<Function<'t, 'a>>> {
    let mut out = HashMap::new();
    let root = tree.root_node();
    for outer in root.named_children(&mut root.walk()) {
        let def = match outer.kind() {
            "decorated_definition" => outer.child_by_field_name("definition"),
            _ => Some(outer),
        };
        let Some(def) = def.filter(|d| d.kind() == "function_definition") else {
            continue;
        };
        let Some(name) = def.child_by_field_name("name").and_then(|n| text(n, src)) else {
            continue;
        };
        let function = def
            .child_by_field_name("parameters")
            .and_then(|p| read_params(p, src))
            .map(|params| Function { outer, params });
        out.entry(name)
            .and_modify(|known| *known = None)
            .or_insert(function);
    }
    out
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
    let missing = open
        .iter()
        .any(|p| p.required && !call.keywords.iter().any(|k| takes(p, k)));
    (too_many || missing || !rejected.is_empty()).then_some(rejected)
}

/// The files whose merged text has calls with keyword arguments that fit
/// `old` but not `new`, with their number and the rejected keywords. `None`
/// if the function's own file is unknown.
fn broken_calls<'f, 'a>(
    files: &'f [FileAnalysis<'a>],
    home: &FileAnalysis<'a>,
    name: &str,
    old: &[P],
    new: &[P],
) -> Option<Vec<(&'f FileAnalysis<'a>, usize, BTreeSet<&'a str>)>> {
    let mut out = Vec::new();
    for f in files.iter().filter(|f| readable(f)) {
        let Some(calls) = calls(files, f, home, MERGED, name) else {
            if std::ptr::eq(f, home) {
                return None;
            }
            continue;
        };
        let bad: Vec<_> = calls
            .iter()
            .filter(|c| !c.keywords.is_empty() && misfit(old, c).is_none())
            .filter_map(|c| misfit(new, c))
            .collect();
        if !bad.is_empty() {
            out.push((f, bad.len(), bad.into_iter().flatten().collect()));
        }
    }
    Some(out)
}

/// The calls in version `v` of `f` to the top-level function `name` of
/// `home`, without those whose arguments are unknown. `None` when the name
/// may mean something else there.
fn calls<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    name: &str,
) -> Option<Vec<Call<'a>>> {
    let src = f.src[v];
    if !mentions(src, name) {
        return Some(Vec::new());
    }
    let tree = f.tree(v)?;
    let mut unsure = false;
    let mut defs = 0;
    let mut imports = Vec::new();
    let mut found = Vec::new();
    walk(&tree, |node| {
        if node.kind() == "wildcard_import" {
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
            "argument_list" | "keyword_argument" | "attribute" | "decorator"
            | "return_statement" => {}
            "function_definition" if top_level(parent) => defs += 1,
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
    let reaches = match (defs, imports.as_slice()) {
        (_, []) => defs == 1 && std::ptr::eq(f, home),
        (0, [module]) => {
            let paths = f.path.and_then(|p| py_module_paths(*module, p, src));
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
        _ => return None,
    };
    if !reaches {
        return Some(Vec::new());
    }
    let guards = mentions(src, "TypeError");
    Some(
        found
            .into_iter()
            .filter(|&call| !(guards && guarded(call, src)))
            .filter_map(|call| read_call(call, src))
            .collect(),
    )
}

/// Whether a `function_definition` is a statement of the module itself.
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
