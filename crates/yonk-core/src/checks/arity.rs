//! Check 4, [`FindingKind::ArityMismatch`]: one side added or removed a
//! parameter of a function, the other side added calls with the old number
//! of arguments, and the merge kept them. Git merges this cleanly, and so
//! does an entity merge (the call and the definition are different
//! entities), but the result fails to compile (TypeScript, Go) or raises a
//! `TypeError` (Python).
//!
//! # What counts
//!
//! A signature is the range of positional argument counts a function
//! accepts. Parameters with a default, optional (`x?`) parameters, rest and
//! variadic parameters (`...rest`, `*args`, `xs ...T`) and keyword-only
//! parameters (after `*` in Python) are never counted as required, so valid
//! code never falls outside the range. A function whose arity can't be read
//! (an unknown parameter form, a Python decorator that may change the
//! signature, a JavaScript body that reads `arguments`, a name defined twice
//! with different signatures, as TypeScript overloads are) is skipped.
//! Python decorators known to keep the signature are read through:
//! `staticmethod`, `classmethod`, `abstractmethod`, `override`, and those of
//! [`PY_KEEPS_SIGNATURE`] (`functools.wraps(..)`, `functools.lru_cache`,
//! `contextlib.contextmanager`, `pytest.fixture`, `pytest.mark.*(..)`, ...)
//! when a top-level import binds the name the decorator uses.
//! So is a bare `@name` whose `name` is the module's own decorator that only
//! forwards the call (`@functools.wraps(fn) def w(*args, **kwargs): return
//! fn(*args, **kwargs)`, then `return w`), see [`py_own_wrapper`], or
//! such a decorator imported with `from M import name` from another Python
//! file of the merge (`M` relative, or absolute from the root or `src/`),
//! see [`py_imported_wrapper`]. A decorator imported from a module outside
//! the merge stays unknown.
//!
//! Calls are matched to definitions by name: a bare call `f(..)` to
//! free functions, a member call `x.f(..)` to methods (Python methods lose
//! their `self` or `cls`). A call is skipped when its argument count is not
//! plain: keyword, spread or splat arguments (`f(k=1)`, `f(...xs)`,
//! `f(*a)`, `f(xs...)`), a Go call whose only argument is another call (a
//! multi-value return), or a tagged template. So is a bare call whose name a
//! parameter or another local hides (`function g(f) { f(1) }`), see
//! [`shadows`]; a binding whose reach is not certain hides nothing.
//!
//! A constructor is matched to the calls that run it: the `constructor` of a
//! TypeScript or JavaScript class to `new K(..)`, the `__init__` of a Python
//! class to `K(..)`. Only a class at the top level of its file counts, and
//! its arity is unknown when it has no constructor of its own (an inherited
//! one is not looked up) or several (overloads), when it is `abstract` or
//! `declare`d, and in Python when it has a decorator (`dataclass` included),
//! a metaclass, a `__new__`, a decorated or conditional `__init__`, or a
//! base that may bring one of those: any but `object`, `Exception`,
//! `abc.ABC` and such a plain class of the same file (see [`py_class`]). A
//! JavaScript function of the same name makes the class ambiguous, and so
//! does another binding of the name in the class's own file
//! (`K = wrap(K)`). As class names repeat across files, a call counts only
//! in the file of the class or in one that imports the name from there,
//! unaliased: `import { K } from "./x"` or a default `import K`, by relative
//! path, and `from x import K` (see [`drop_foreign`]). A class reached
//! through a re-export, a path alias or `require` is not checked.
//!
//! A finding needs all of these, so the name heuristic stays quiet on
//! unrelated code: the signature is known in base, ours, theirs and the
//! merged result; exactly one side changed it, and the merged result kept
//! that side's version; every call to the name in base and in the unchanged
//! side fits the old signature, and every call in the changing side fits the
//! new one; and the merged file has more calls that fit the old signature
//! but not the new one than the changing side had.
//!
//! Only TypeScript, JavaScript, Python and Go are checked; other languages
//! yield no findings. Definitions and calls in files outside the merge are
//! invisible. A Go function is keyed by its package: a bare call `F(..)`
//! reaches the `F` of its own file's package, and a call `pkg.F(..)`
//! through an import reaches the `F` of the package of the merge whose
//! directory ends that import path (`example.com/m/internal/util` names
//! `internal/util`); a call through an import of a package outside the
//! merge is not matched to anything, not even to methods named `F`.
//!
//! # Cost
//!
//! Base, ours and theirs are walked once each, on the trees the checks
//! already hold, collecting definitions and calls. The merged tree is only
//! walked when some signature changed on exactly one side, and a tree is
//! walked again for locals and imports only when it calls a function or class
//! whose signature did, or defines such a class.

use super::{mentions, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
use crate::Language;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// Languages whose calls can reach each other's definitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Family {
    Js,
    Python,
    Go,
}

fn family(lang: Language) -> Option<Family> {
    if lang == Language::TypeScript || lang == Language::Tsx || lang == Language::JavaScript {
        Some(Family::Js)
    } else if lang == Language::Python {
        Some(Family::Python)
    } else if lang == Language::Go {
        Some(Family::Go)
    } else {
        None
    }
}

/// How a definition is called: `f(..)`, `x.f(..)` or `new K(..)`. A Python
/// class is called like a function, so it shares [`Callee::Function`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Callee {
    Function,
    Method,
    New,
}

/// The positional argument counts a definition accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sig {
    /// `min..=max` arguments; `max` is `None` for a variadic.
    Known { min: usize, max: Option<usize> },
    /// Not readable, or defined more than once with different arities.
    Unknown,
}

impl Sig {
    fn accepts(self, n: usize) -> bool {
        match self {
            Sig::Known { min, max } => n >= min && !matches!(max, Some(m) if n > m),
            Sig::Unknown => false,
        }
    }

    fn describe(self) -> String {
        match self {
            Sig::Known { min, max: None } => format!("at least {min} argument{}", plural(min)),
            Sig::Known { min, max: Some(m) } if m == min => {
                format!("{min} argument{}", plural(min))
            }
            Sig::Known { min, max: Some(m) } => format!("{min} to {m} arguments"),
            Sig::Unknown => "an unknown number of arguments".to_string(),
        }
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

/// How a definition is called, the package it is called in or through
/// (Go functions only: the file's `package` name; empty otherwise), and its
/// name.
type Key<'a> = (Callee, &'a str, &'a str);

/// What one version of one file defines and calls.
#[derive(Debug, Default)]
struct Collected<'a> {
    defs: HashMap<Key<'a>, Sig>,
    /// Calls with a plain argument count: the callee, that count, and the
    /// start byte of the callee's name.
    calls: Vec<(Key<'a>, usize, usize)>,
    /// The top-level classes whose constructor has a known signature.
    classes: HashSet<&'a str>,
}

/// Record `sig` for `key`; a second, different signature makes it unknown.
fn define<'a>(defs: &mut HashMap<Key<'a>, Sig>, key: Key<'a>, sig: Sig) {
    defs.entry(key)
        .and_modify(|s| {
            if *s != sig {
                *s = Sig::Unknown;
            }
        })
        .or_insert(sig);
}

/// Report calls the merge kept with an argument count that a signature
/// changed on one side no longer accepts.
pub(super) fn arity_mismatches(
    files: &[FileAnalysis],
    go_mods: &GoModules,
    py_repo: &[(&str, &str)],
    out: &mut Vec<Finding>,
) {
    // Go packages in the merge, per version, so `pkg.F(..)` reaches `F`.
    let packages = [BASE, OURS, THEIRS, MERGED].map(|v| GoPackages {
        dirs: go_packages(files, v),
        modules: &go_mods[v],
    });
    // Python modules of the merge, per version, for imported decorators,
    // plus the unchanged ones read from the repository (the same in every
    // version), each parsed once.
    let repo_trees: Vec<(&str, &str, Tree)> = py_repo
        .iter()
        .filter_map(|&(path, src)| {
            let parsed = crate::parse::parse_with_tree(Language::Python, src).ok()?;
            Some((path, src, parsed.tree))
        })
        .collect();
    let modules = [BASE, OURS, THEIRS, MERGED].map(|v| PyModules::new(files, v, &repo_trees));
    // (file, family, collected base / ours / theirs)
    let mut scanned = Vec::new();
    for f in files {
        let Some(fam) = family(f.lang) else { continue };
        let mut row: [Collected; 3] = Default::default();
        for (v, slot) in [BASE, OURS, THEIRS].into_iter().zip(row.iter_mut()) {
            let Some(c) = f.trees[v].as_ref().and_then(|t| {
                let py = PyScope {
                    path: f.path,
                    modules: Some(&modules[v]),
                };
                collect(fam, t, f.src[v], true, &packages[v], py)
            }) else {
                return; // A version can't be read: report nothing.
            };
            *slot = c;
        }
        scanned.push((f, fam, row));
    }
    if scanned.is_empty() {
        return;
    }

    // Signatures across all files of a family, per version.
    let mut sigs: [HashMap<(Family, Key), Sig>; 3] = Default::default();
    for (_, fam, row) in &scanned {
        for (v, c) in row.iter().enumerate() {
            for (&key, &sig) in &c.defs {
                merge_sig(&mut sigs[v], (*fam, key), sig);
            }
        }
    }
    // Names whose signature changed on exactly one side:
    // (family, key) -> (changing side, old, new).
    let mut changed: BTreeMap<(Family, Key), (MergeSide, Sig, Sig)> = BTreeMap::new();
    for (&fk, &base) in &sigs[0] {
        let (Some(&ours), Some(&theirs)) = (sigs[1].get(&fk), sigs[2].get(&fk)) else {
            continue;
        };
        if [base, ours, theirs].contains(&Sig::Unknown) {
            continue;
        }
        // `new K(..)` may run a function `K` as well as the class.
        let (fam, (callee, _, name)) = fk;
        let function = (fam, (Callee::Function, "", name));
        if callee == Callee::New && sigs.iter().any(|s| s.contains_key(&function)) {
            continue;
        }
        let side = match (ours != base, theirs != base) {
            (true, false) => (MergeSide::Ours, base, ours),
            (false, true) => (MergeSide::Theirs, base, theirs),
            _ => continue,
        };
        changed.insert(fk, side);
    }
    if changed.is_empty() {
        return;
    }

    // The merged result must have kept the changing side's signature.
    let mut merged = Vec::with_capacity(scanned.len());
    for (f, fam, _) in &scanned {
        let Some(c) = f.trees[MERGED].as_ref().and_then(|t| {
            let py = PyScope {
                path: f.path,
                modules: Some(&modules[MERGED]),
            };
            collect(*fam, t, f.src[MERGED], true, &packages[MERGED], py)
        }) else {
            return;
        };
        merged.push(c);
    }
    let mut merged_sigs: HashMap<(Family, Key), Sig> = HashMap::new();
    for ((_, fam, _), c) in scanned.iter().zip(&merged) {
        for (&key, &sig) in &c.defs {
            merge_sig(&mut merged_sigs, (*fam, key), sig);
        }
    }
    changed.retain(|fk, (_, _, new)| merged_sigs.get(fk) == Some(new));

    // The files whose class a changed constructor may be, per version.
    let mut homes: [Homes; 4] = Default::default();
    let mut ambiguous: HashSet<(Family, &str)> = HashSet::new();
    for ((f, fam, row), m) in scanned.iter().zip(&merged) {
        let [base, ours, theirs] = row;
        for (v, c) in [(BASE, base), (OURS, ours), (THEIRS, theirs), (MERGED, m)] {
            for &(cfam, key) in changed.keys() {
                let name = key.2;
                if cfam != *fam || !constructs(*fam, key) || !c.classes.contains(name) {
                    continue;
                }
                let home = f.trees[v]
                    .as_ref()
                    .and_then(|t| class_home(*fam, t.root_node(), name, f.src[v], f.path));
                match home {
                    Some(home) => homes[v].entry((*fam, name)).or_default().push(home),
                    None => {
                        ambiguous.insert((*fam, name));
                    }
                }
            }
        }
    }
    changed.retain(|&(fam, key), _| !constructs(fam, key) || !ambiguous.contains(&(fam, key.2)));

    // A call to a local of the same name is not a call to the function, and
    // neither is one to a class the file does not import.
    for ((f, fam, row), m) in scanned.iter_mut().zip(&mut merged) {
        let names: HashSet<Key> = changed
            .keys()
            .filter(|(cfam, key)| cfam == fam && key.0 != Callee::Method)
            .map(|&(_, key)| key)
            .collect();
        if names.is_empty() {
            continue;
        }
        let [base, ours, theirs] = row;
        for (v, c) in [(BASE, base), (OURS, ours), (THEIRS, theirs), (MERGED, m)] {
            if let Some(tree) = f.trees[v].as_ref() {
                drop_shadowed(*fam, tree, f.src[v], &names, c);
                drop_foreign(*fam, tree, f.src[v], f.path, &names, &homes[v], c);
            }
        }
    }

    // Every existing call must fit the signature its author saw; otherwise
    // the name also means something else and the check stays quiet.
    let row_index = |side: MergeSide| match side {
        MergeSide::Ours => 1,
        MergeSide::Theirs => 2,
    };
    changed.retain(|&(fam, key), &mut (side, old, new)| {
        let x = row_index(side);
        let y = row_index(side.other());
        scanned.iter().filter(|s| s.1 == fam).all(|(_, _, row)| {
            let fits = |c: &Collected, sig: Sig| {
                c.calls.iter().all(|&(k, n, _)| k != key || sig.accepts(n))
            };
            fits(&row[0], old) && fits(&row[y], old) && fits(&row[x], new)
        })
    });

    for (((f, fam, row), m), _) in scanned.iter().zip(&merged).zip(0..) {
        for (&(cfam, key), &(side, old, new)) in &changed {
            if cfam != *fam {
                continue;
            }
            let stale = |c: &Collected| {
                c.calls
                    .iter()
                    .filter(|&&(k, n, _)| k == key && old.accepts(n) && !new.accepts(n))
                    .count()
            };
            let kept = stale(m);
            let own = stale(&row[row_index(side)]);
            if kept <= own {
                continue;
            }
            let extra = kept - own;
            let (_, _, name) = key;
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::ArityMismatch,
                symbol: name.to_string(),
                side: Some(side),
                message: format!(
                    "{} changed `{name}` to take {}, but {} added {extra} call{} with {} that \
                     the merge kept",
                    side.name(),
                    new.describe(),
                    side.other().name(),
                    plural(extra),
                    old.describe(),
                ),
            });
        }
    }
}

fn merge_sig<'a>(map: &mut HashMap<(Family, Key<'a>), Sig>, fk: (Family, Key<'a>), sig: Sig) {
    map.entry(fk)
        .and_modify(|s| {
            if *s != sig {
                *s = Sig::Unknown;
            }
        })
        .or_insert(sig);
}

/// Walk `tree` (parsed from `src`) for definitions and calls. `None` if the
/// tree has a syntax error: its calls can't be trusted. `packages` are the
/// Go packages of the merge (see [`GoPackages`]); `py` is what the file's
/// Python decorators resolve against.
fn collect<'a>(
    fam: Family,
    tree: &Tree,
    src: &'a str,
    defs: bool,
    packages: &GoPackages<'a, '_>,
    py: PyScope,
) -> Option<Collected<'a>> {
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }
    let go = match fam {
        Family::Go => go_file(root, src, packages),
        _ => GoFile::default(),
    };
    let mut out = Collected::default();
    // Iterative walk: deep trees must not overflow the stack.
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        match fam {
            Family::Js => js_node(node, src, defs, &mut out),
            Family::Python => py_node(node, src, defs, py, &mut out),
            Family::Go => go_node(node, src, defs, &go, &mut out),
        }
        if cursor.goto_first_child() || cursor.goto_next_sibling() {
            continue;
        }
        loop {
            if !cursor.goto_parent() {
                return Some(out);
            }
            if cursor.goto_next_sibling() {
                break;
            }
        }
    }
}

fn text<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    src.get(n.byte_range())
}

// -------------------------------------------------------------- Classes

/// A file with the class a name stands for, and how it can be imported.
#[derive(Debug)]
struct Home<'a> {
    path: Option<&'a str>,
    /// `import { K } from ..` or `from .. import K` reaches it.
    named: bool,
    /// `import K from ..` reaches it.
    default: bool,
}

/// The homes of each class name whose constructor changed, in one version.
type Homes<'a> = HashMap<(Family, &'a str), Vec<Home<'a>>>;

/// Whether a call with `key` runs the constructor of a class of that name,
/// if there is one.
fn constructs(fam: Family, key: Key) -> bool {
    matches!(
        (fam, key.0),
        (Family::Js, Callee::New) | (Family::Python, Callee::Function)
    )
}

/// The file at `path` as a home of its top-level class `name`; `None` if it
/// binds the name to something else too.
fn class_home<'a>(
    fam: Family,
    root: Node,
    name: &str,
    src: &str,
    path: Option<&'a str>,
) -> Option<Home<'a>> {
    match fam {
        Family::Js => js_class_home(root, name, src, path),
        Family::Python => py_class_imports(root, name, src)?
            .is_empty()
            .then_some(Home {
                path,
                named: true,
                default: false,
            }),
        Family::Go => None,
    }
}

/// Remove from `c` the calls to those of `names` that are a class somewhere
/// in the merge (`homes`) which this file, at `path`, neither defines nor
/// imports from there. A name with no home is a plain function: its calls
/// stay. Reads `tree` only if it calls such a name.
fn drop_foreign<'a>(
    fam: Family,
    tree: &Tree,
    src: &str,
    path: Option<&str>,
    names: &HashSet<Key<'a>>,
    homes: &Homes<'a>,
    c: &mut Collected<'a>,
) {
    let root = tree.root_node();
    for &key in names {
        if !constructs(fam, key) || !c.calls.iter().any(|&(k, ..)| k == key) {
            continue;
        }
        let name = key.2;
        let Some(homes) = homes.get(&(fam, name)) else {
            continue;
        };
        let own = c.classes.contains(name);
        let reaches = match fam {
            Family::Js => own || path.is_some_and(|p| js_imports_class(root, name, src, p, homes)),
            Family::Python => py_class_imports(root, name, src).is_some_and(|modules| {
                if own || modules.is_empty() {
                    return own && modules.is_empty();
                }
                modules.iter().all(|&m| {
                    path.and_then(|p| py_module_paths(m, p, src))
                        .is_some_and(|paths| {
                            homes
                                .iter()
                                .any(|h| h.path.is_some_and(|p| paths.iter().any(|x| x == p)))
                        })
                })
            }),
            Family::Go => true,
        };
        if !reaches {
            c.calls.retain(|&(k, ..)| k != key);
        }
    }
}

// --------------------------------------------------------------- Locals

/// Remove from `c` the calls to one of `names` that reach a local instead.
/// Walks `tree` only if it has a call to one of them.
fn drop_shadowed<'a>(
    fam: Family,
    tree: &Tree,
    src: &'a str,
    names: &HashSet<Key<'a>>,
    c: &mut Collected<'a>,
) {
    let called: HashSet<&str> = c
        .calls
        .iter()
        .filter(|(key, ..)| names.contains(key))
        .map(|(key, ..)| key.2)
        .collect();
    if called.is_empty() {
        return;
    }
    let shadows = shadows(fam, tree, src, &called);
    if shadows.is_empty() {
        return;
    }
    c.calls.retain(|&(key, _, at)| {
        !names.contains(&key)
            || !shadows.get(key.2).is_some_and(|s| s.hides(at))
            // Go's `pkg.F(..)` names a field, which no local hides.
            || tree
                .root_node()
                .descendant_for_byte_range(at, at + key.2.len())
                .map_or(true, |n| n.kind() != "identifier")
    });
}

/// Where locals hide one top-level name.
#[derive(Debug, Default)]
struct Shadows {
    ranges: Vec<Range<usize>>,
    /// Python bodies that declare `global name`: inside one, the name is the
    /// top-level one again unless a scope nested in it binds it.
    globals: Vec<Range<usize>>,
}

impl Shadows {
    fn hides(&self, at: usize) -> bool {
        // Scopes nest, so the innermost one starts last.
        let inner = self
            .ranges
            .iter()
            .filter(|r| r.contains(&at))
            .max_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
        inner.is_some_and(|r| {
            !self
                .globals
                .iter()
                .any(|g| g.contains(&at) && r.start <= g.start && g.end <= r.end)
        })
    }
}

/// The text in which a parameter or local hides each of `names`. A top-level
/// binding hides nothing, and neither does a local function the check reads
/// as a definition ([`define`] then compares the signatures). A range too
/// wide would hide a broken call, so a form not known here is no shadow.
fn shadows<'a>(
    fam: Family,
    tree: &Tree,
    src: &'a str,
    names: &HashSet<&str>,
) -> HashMap<&'a str, Shadows> {
    let mut out: HashMap<&str, Shadows> = HashMap::new();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        if matches!(
            node.kind(),
            "identifier" | "shorthand_property_identifier_pattern"
        ) {
            if let Some(name) = text(node, src).filter(|n| names.contains(n)) {
                let ranges = match fam {
                    Family::Js => [js_shadow(node, src), None],
                    Family::Python => py_shadow(node),
                    Family::Go => [go_shadow(node), None],
                };
                for r in ranges.into_iter().flatten().filter(|r| !r.is_empty()) {
                    out.entry(name).or_default().ranges.push(r);
                }
                if fam == Family::Python {
                    if let Some(r) = py_global(node) {
                        out.entry(name).or_default().globals.push(r);
                    }
                }
            }
        }
        if cursor.goto_first_child() || cursor.goto_next_sibling() {
            continue;
        }
        loop {
            if !cursor.goto_parent() {
                return out;
            }
            if cursor.goto_next_sibling() {
                break;
            }
        }
    }
}

/// Whether `node` is the child of `parent` in `field`.
fn is_field(parent: Node, field: &str, node: Node) -> bool {
    let mut c = parent.walk();
    let found = parent
        .children_by_field_name(field, &mut c)
        .any(|n| n.id() == node.id());
    found
}

/// The nearest ancestor of `node` of one of `kinds`.
fn ancestor<'t>(node: Node<'t>, kinds: &[&str]) -> Option<Node<'t>> {
    let mut at = node.parent()?;
    while !kinds.contains(&at.kind()) {
        at = at.parent()?;
    }
    Some(at)
}

/// Where the JavaScript or TypeScript binding at `node` hides its name.
fn js_shadow(node: Node, src: &str) -> Option<Range<usize>> {
    // Out of the patterns, on the side that binds.
    let mut child = node;
    let mut parent = node.parent()?;
    while match parent.kind() {
        "array_pattern" | "object_pattern" | "rest_pattern" => true,
        "assignment_pattern" | "object_assignment_pattern" => is_field(parent, "left", child),
        "pair_pattern" => is_field(parent, "value", child),
        "required_parameter" | "optional_parameter" => is_field(parent, "pattern", child),
        _ => false,
    } {
        child = parent;
        parent = parent.parent()?;
    }
    match parent.kind() {
        "formal_parameters" => {
            // A function type or a signature has no body to hide it in.
            let func = parent.parent()?;
            func.child_by_field_name("body")?;
            Some(parent.start_byte()..func.end_byte())
        }
        "arrow_function" if is_field(parent, "parameter", child) => Some(parent.byte_range()),
        "catch_clause" if is_field(parent, "parameter", child) => Some(parent.byte_range()),
        // Without `const`, `let` or `var` the loop assigns to an outer name.
        "for_in_statement"
            if is_field(parent, "left", child) && parent.child_by_field_name("kind").is_some() =>
        {
            Some(parent.byte_range())
        }
        "variable_declarator" if is_field(parent, "name", child) => {
            let is_function = parent
                .child_by_field_name("value")
                .is_some_and(|v| JS_FUNCTION_VALUES.contains(&v.kind()));
            if is_function && child.kind() == "identifier" {
                return None; // Read as a definition.
            }
            // `const { f } = await import("./lib")` is the real `f`.
            if parent
                .child_by_field_name("value")
                .is_some_and(|v| js_loads_module(v, src))
            {
                return None;
            }
            if parent.parent()?.kind() == "variable_declaration" {
                let func = ancestor(parent, JS_VAR_SCOPES)?;
                return Some(func.child_by_field_name("body")?.byte_range());
            }
            let block = ancestor(parent, &["statement_block", "switch_body", "for_statement"])?;
            Some(block.byte_range())
        }
        _ => None,
    }
}

/// Whether `value` is `require(..)` or `import(..)`, awaited or not, or a
/// member of one.
fn js_loads_module(value: Node, src: &str) -> bool {
    let mut at = Some(value);
    while let Some(n) = at {
        at = match n.kind() {
            "await_expression" | "parenthesized_expression" => n.named_child(0),
            "member_expression" => n.child_by_field_name("object"),
            "call_expression" => {
                return n
                    .child_by_field_name("function")
                    .is_some_and(|f| f.kind() == "import" || text(f, src) == Some("require"));
            }
            _ => None,
        };
    }
    false
}

/// Values that make a `variable_declarator` a function definition.
const JS_FUNCTION_VALUES: &[&str] = &["arrow_function", "function_expression", "function"];

/// What a `var` is local to.
const JS_VAR_SCOPES: &[&str] = &[
    "function_declaration",
    "function_expression",
    "function",
    "generator_function_declaration",
    "generator_function",
    "arrow_function",
    "method_definition",
    "class_static_block",
    "internal_module",
    "module",
];

/// Where the Python binding at `node` hides its name: up to two ranges, as a
/// comprehension's first iterable is read outside it.
fn py_shadow(node: Node) -> [Option<Range<usize>>; 2] {
    let one = |r| [r, None];
    let Some((child, parent)) = py_out_of_pattern(node) else {
        return one(None);
    };
    match parent.kind() {
        "parameters" | "lambda_parameters" => {
            let body = parent.parent().and_then(|f| f.child_by_field_name("body"));
            one(body.map(|b| b.byte_range()))
        }
        "for_in_clause" if is_field(parent, "left", child) => {
            parent.parent().map_or([None, None], py_comprehension)
        }
        _ => one(py_statement_binds(parent, child)
            .then(|| py_body_around(parent))
            .flatten()),
    }
}

/// The outermost Python pattern or parameter around the name `node`, on the
/// side that binds, and that pattern's parent.
fn py_out_of_pattern(node: Node) -> Option<(Node, Node)> {
    let mut child = node;
    let mut parent = node.parent()?;
    while match parent.kind() {
        "pattern_list"
        | "tuple_pattern"
        | "list_pattern"
        | "list_splat_pattern"
        | "dictionary_splat_pattern"
        | "typed_parameter"
        | "as_pattern_target" => true,
        "default_parameter" | "typed_default_parameter" => is_field(parent, "name", child),
        _ => false,
    } {
        child = parent;
        parent = parent.parent()?;
    }
    Some((child, parent))
}

/// Whether the Python statement or expression `parent` binds its child
/// `child` in the scope around it.
fn py_statement_binds(parent: Node, child: Node) -> bool {
    match parent.kind() {
        "assignment" | "for_statement" => is_field(parent, "left", child),
        "as_pattern" => is_field(parent, "alias", child),
        "named_expression" | "class_definition" => is_field(parent, "name", child),
        "aliased_import" => is_field(parent, "alias", child),
        "dotted_name" => parent.parent().is_some_and(|s| match s.kind() {
            // `import a.b` binds the module `a`. `from m import f` binds
            // what may well be the changed `f`, so it hides nothing.
            "import_statement" => parent.named_child(0).is_some_and(|n| n.id() == child.id()),
            _ => false,
        }),
        _ => false,
    }
}

/// A Python comprehension without its first iterable.
fn py_comprehension(comp: Node) -> [Option<Range<usize>>; 2] {
    let mut c = comp.walk();
    let first = comp
        .named_children(&mut c)
        .find(|n| n.kind() == "for_in_clause");
    let Some(clause) = first else {
        return [None, None];
    };
    let mut c = clause.walk();
    let iterable = clause
        .children_by_field_name("right", &mut c)
        .map(|n| n.byte_range())
        .reduce(|a, b| a.start..b.end);
    let Some(iterable) = iterable else {
        return [None, None];
    };
    [
        Some(comp.start_byte()..iterable.start),
        Some(iterable.end..comp.end_byte()),
    ]
}

/// The body of the Python function or lambda whose local a binding at `node`
/// makes; `None` at the top level and in a class body, whose names its
/// methods don't see.
fn py_body_around(node: Node) -> Option<Range<usize>> {
    let mut child = node;
    loop {
        let parent = child.parent()?;
        // Defaults, annotations and base classes belong to the scope around.
        if is_field(parent, "body", child) {
            match parent.kind() {
                "function_definition" | "lambda" => return Some(child.byte_range()),
                "class_definition" => return None,
                _ => {}
            }
        }
        child = parent;
    }
}

/// The body in which a `global` statement at `node` declares its name.
fn py_global(node: Node) -> Option<Range<usize>> {
    let statement = node.parent().filter(|p| p.kind() == "global_statement")?;
    let scope = ancestor(statement, &["function_definition", "class_definition"])?;
    Some(scope.child_by_field_name("body")?.byte_range())
}

/// Where the Go binding at `node` hides its name. A local's scope starts
/// after its declaration: the `f(1)` of `f := f(1)` calls the outer `f`.
fn go_shadow(node: Node) -> Option<Range<usize>> {
    let parent = node.parent()?;
    let from = match parent.kind() {
        "parameter_declaration" | "variadic_parameter_declaration"
            if is_field(parent, "name", node) =>
        {
            // Parameters, results and the receiver; a function type or an
            // interface method has no body.
            let func = parent.parent()?.parent()?;
            return Some(func.child_by_field_name("body")?.byte_range());
        }
        "var_spec" | "const_spec" if is_field(parent, "name", node) => parent.end_byte(),
        "expression_list" => {
            let statement = parent.parent()?;
            let mut c = statement.walk();
            let declares = statement.children(&mut c).any(|n| n.kind() == ":=");
            match statement.kind() {
                "short_var_declaration" if is_field(statement, "left", parent) => {
                    statement.end_byte()
                }
                "range_clause" | "receive_statement"
                    if declares && is_field(statement, "left", parent) =>
                {
                    statement.end_byte()
                }
                "type_switch_statement" if is_field(statement, "alias", parent) => {
                    let value = statement.child_by_field_name("value")?;
                    return Some(value.end_byte()..statement.end_byte());
                }
                _ => return None,
            }
        }
        _ => return None,
    };
    let scope = ancestor(
        parent,
        &[
            "block",
            "for_statement",
            "if_statement",
            "expression_switch_statement",
            "type_switch_statement",
            "select_statement",
            "expression_case",
            "type_case",
            "communication_case",
            "default_case",
        ],
    )?;
    Some(from..scope.end_byte())
}

/// Positional parameters, in order, as "required" flags, plus whether a
/// variadic follows them; turned into a [`Sig`].
fn positional(required: &[bool], variadic: bool) -> Sig {
    // A required parameter after an optional one makes the optional one
    // required in practice (TypeScript counts it so).
    let min = required.iter().rposition(|&r| r).map_or(0, |i| i + 1);
    Sig::Known {
        min,
        max: (!variadic).then_some(required.len()),
    }
}

/// How one parameter is passed, as the readers [`js_param_list`],
/// [`py_param_list`] and [`go_param_list`] classify it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParamRole {
    /// Positional, and a call must pass it.
    Required,
    /// Positional, with a default or `?`.
    Optional,
    /// `...rest`, `*args`, `xs ...T`: any number of positional arguments.
    Variadic,
    /// Python: after `*` or `*args`, passed by name only.
    KeywordOnly,
    /// Python `**kwargs`.
    KeywordSplat,
    /// Python `/` or `*`: no parameter, but part of the signature.
    Separator,
    /// TypeScript `this: T`: typed, but not an argument.
    NotArgument,
    /// A form the reader does not know: the arity is unknown.
    Unknown,
}

/// One parameter read from a parameter list.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Param<'t> {
    /// The parameter's node (for Go, the whole declaration, shared by
    /// every name it declares).
    pub(crate) node: Node<'t>,
    /// Go: the one name of the declaration this entry stands for.
    pub(crate) name: Option<Node<'t>>,
    pub(crate) role: ParamRole,
}

/// The arity of a parameter list. Unknown if any parameter is, or if a
/// positional parameter (or another variadic) follows a variadic one.
fn sig_of(params: &[Param]) -> Sig {
    let mut required = Vec::new();
    let mut variadic = false;
    for p in params {
        match p.role {
            ParamRole::KeywordOnly | ParamRole::KeywordSplat | ParamRole::Separator => {}
            _ if variadic => return Sig::Unknown,
            ParamRole::Required => required.push(true),
            ParamRole::Optional => required.push(false),
            ParamRole::Variadic => variadic = true,
            ParamRole::NotArgument => {}
            ParamRole::Unknown => return Sig::Unknown,
        }
    }
    positional(&required, variadic)
}

// ------------------------------------------------------------ JS and TS

fn js_node<'a>(node: Node, src: &'a str, defs: bool, out: &mut Collected<'a>) {
    match node.kind() {
        "call_expression" => {
            let (Some(func), Some(args)) = (
                node.child_by_field_name("function"),
                node.child_by_field_name("arguments"),
            ) else {
                return;
            };
            if args.kind() != "arguments" {
                return; // A tagged template.
            }
            let key = match func.kind() {
                "identifier" => (Callee::Function, func),
                "member_expression" => match func.child_by_field_name("property") {
                    Some(p) => (Callee::Method, p),
                    None => return,
                },
                _ => return,
            };
            let Some(name) = text(key.1, src) else { return };
            if let Some(n) = js_arg_count(args) {
                out.calls.push(((key.0, "", name), n, key.1.start_byte()));
            }
        }
        "new_expression" => {
            let Some(class) = node
                .child_by_field_name("constructor")
                .filter(|c| c.kind() == "identifier")
            else {
                return;
            };
            let count = match node.child_by_field_name("arguments") {
                Some(args) if args.kind() == "arguments" => js_arg_count(args),
                Some(_) => None,
                None => Some(0), // `new K;`
            };
            if let (Some(name), Some(n)) = (text(class, src), count) {
                out.calls
                    .push(((Callee::New, "", name), n, class.start_byte()));
            }
        }
        _ if !defs => {}
        "class_declaration" | "abstract_class_declaration" | "class" => js_class(node, src, out),
        "function_declaration" | "generator_function_declaration" | "function_signature" => {
            js_define(
                node,
                node.child_by_field_name("name"),
                Callee::Function,
                src,
                out,
            );
        }
        "method_definition" | "method_signature" | "abstract_method_signature" => {
            // Getters and setters are not called; a constructor
            // runs via `new` and is read with its class ([`js_class`]).
            let mut c = node.walk();
            let accessor = node
                .children(&mut c)
                .any(|ch| matches!(ch.kind(), "get" | "set"));
            let name = node.child_by_field_name("name");
            if accessor || name.and_then(|n| text(n, src)) == Some("constructor") {
                return;
            }
            js_define(node, name, Callee::Method, src, out);
        }
        "variable_declarator" => {
            let (Some(name), Some(value)) = (
                node.child_by_field_name("name"),
                node.child_by_field_name("value"),
            ) else {
                return;
            };
            if name.kind() == "identifier" && JS_FUNCTION_VALUES.contains(&value.kind()) {
                js_define(value, Some(name), Callee::Function, src, out);
            }
        }
        _ => {}
    }
}

fn js_define<'a>(
    func: Node,
    name: Option<Node>,
    callee: Callee,
    src: &'a str,
    out: &mut Collected<'a>,
) {
    if let Some(name) = name.and_then(|n| text(n, src)) {
        define(&mut out.defs, (callee, "", name), js_sig(func, src));
    }
}

/// The signature of a JavaScript or TypeScript function node.
fn js_sig(func: Node, src: &str) -> Sig {
    // A body that reads `arguments` takes any number of them.
    let reads_arguments = func
        .child_by_field_name("body")
        .and_then(|b| text(b, src))
        .is_some_and(|b| mentions(b, "arguments"));
    if reads_arguments {
        Sig::Unknown
    } else if let Some(params) = func.child_by_field_name("parameters") {
        js_params(params, src)
    } else if func.child_by_field_name("parameter").is_some() {
        Sig::Known {
            min: 1,
            max: Some(1),
        } // `x => ..`
    } else {
        Sig::Unknown
    }
}

/// The number of arguments in an `arguments` node; `None` with a spread.
fn js_arg_count(args: Node) -> Option<usize> {
    let mut c = args.walk();
    let mut n = 0;
    for a in args.named_children(&mut c) {
        match a.kind() {
            "comment" => {}
            "spread_element" => return None,
            _ => n += 1,
        }
    }
    Some(n)
}

/// Define what `new K(..)` takes for the class at `node`. Known only for a
/// concrete class at the top level with exactly one `constructor`.
fn js_class<'a>(node: Node, src: &'a str, out: &mut Collected<'a>) {
    let Some(name) = node.child_by_field_name("name").and_then(|n| text(n, src)) else {
        return; // An anonymous class, or the `class` keyword itself.
    };
    let top_level = node.kind() == "class_declaration"
        && node
            .parent()
            .and_then(|p| match p.kind() {
                "export_statement" => p.parent(),
                _ => Some(p),
            })
            .is_some_and(|p| p.kind() == "program");
    let sig = match js_constructor(node, src) {
        Some(constructor) if top_level => js_sig(constructor, src),
        _ => Sig::Unknown,
    };
    if sig != Sig::Unknown {
        out.classes.insert(name);
    }
    define(&mut out.defs, (Callee::New, "", name), sig);
}

/// The one `constructor` of the class at `node`; `None` if it has none (it
/// may inherit one) or several (overloads).
fn js_constructor<'t>(node: Node<'t>, src: &str) -> Option<Node<'t>> {
    let body = node.child_by_field_name("body")?;
    let mut c = body.walk();
    let mut found = body.named_children(&mut c).filter(|m| {
        let mut c = m.walk();
        matches!(m.kind(), "method_definition" | "method_signature")
            && m.child_by_field_name("name").and_then(|n| text(n, src)) == Some("constructor")
            && !m.children(&mut c).any(|ch| ch.kind() == "static")
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// How the program at `root` exports its top-level class `name`; `None` if
/// a top-level statement assigns another value to it.
fn js_class_home<'a>(root: Node, name: &str, src: &str, path: Option<&'a str>) -> Option<Home<'a>> {
    let is_name = |n: Option<Node>| n.and_then(|n| text(n, src)) == Some(name);
    let mut home = Home {
        path,
        named: false,
        default: false,
    };
    let mut c = root.walk();
    for stmt in root.named_children(&mut c) {
        if stmt.kind() == "expression_statement" {
            let assigned = stmt
                .named_child(0)
                .filter(|e| e.kind() == "assignment_expression")
                .and_then(|e| e.child_by_field_name("left"));
            if is_name(assigned) {
                return None;
            }
        }
        // `export { K } from "./y"` exports the `K` of another file.
        if stmt.kind() != "export_statement" || stmt.child_by_field_name("source").is_some() {
            continue;
        }
        let mut c = stmt.walk();
        let default = stmt.children(&mut c).any(|n| n.kind() == "default");
        let mut c = stmt.walk();
        for item in stmt.named_children(&mut c) {
            match item.kind() {
                "class_declaration" if is_name(item.child_by_field_name("name")) => {
                    home.default |= default;
                    home.named |= !default;
                }
                "identifier" if default && is_name(Some(item)) => home.default = true,
                "export_clause" => {
                    let mut c = item.walk();
                    for spec in item.named_children(&mut c) {
                        if !is_name(spec.child_by_field_name("name")) {
                            continue;
                        }
                        match spec.child_by_field_name("alias") {
                            None => home.named = true,
                            Some(a) if text(a, src) == Some("default") => home.default = true,
                            Some(_) => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Some(home)
}

/// Whether a top-level import of the program at `root` (the file at `path`)
/// binds `name`, unaliased, to the class of one of `homes`.
fn js_imports_class(root: Node, name: &str, src: &str, path: &str, homes: &[Home]) -> bool {
    let mut c = root.walk();
    let found = root.named_children(&mut c).any(|stmt| {
        if stmt.kind() != "import_statement" {
            return false;
        }
        let Some((named, default)) = js_import_binds(stmt, name, src) else {
            return false;
        };
        let source = stmt
            .child_by_field_name("source")
            .and_then(|s| text(s, src))
            .map(|s| s.trim_matches(['"', '\'']));
        homes.iter().any(|h| {
            ((named && h.named) || (default && h.default))
                && source
                    .zip(h.path)
                    .is_some_and(|(s, home)| js_resolves_to(path, s, home))
        })
    });
    found
}

/// Whether the `import_statement` at `stmt` binds `name` as a named and as a
/// default import; `None` if neither.
fn js_import_binds(stmt: Node, name: &str, src: &str) -> Option<(bool, bool)> {
    let mut c = stmt.walk();
    let clause = stmt
        .named_children(&mut c)
        .find(|n| n.kind() == "import_clause")?;
    let (mut named, mut default) = (false, false);
    let mut c = clause.walk();
    for item in clause.named_children(&mut c) {
        match item.kind() {
            "identifier" => default |= text(item, src) == Some(name),
            "named_imports" => {
                let mut c = item.walk();
                named |= item.named_children(&mut c).any(|spec| {
                    spec.child_by_field_name("alias").is_none()
                        && spec.child_by_field_name("name").and_then(|n| text(n, src)) == Some(name)
                });
            }
            _ => {}
        }
    }
    (named || default).then_some((named, default))
}

/// Whether the relative import `source` in the file at `importer` names the
/// file at `home`: itself, with or without its extension, or the `index` of
/// a directory. A package or a path alias names nothing known.
fn js_resolves_to(importer: &str, source: &str, home: &str) -> bool {
    if !(matches!(source, "." | "..") || source.starts_with("./") || source.starts_with("../")) {
        return false;
    }
    let mut parts: Vec<&str> = importer.split('/').collect();
    parts.pop();
    for part in source.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return false; // Above the repository root.
                }
            }
            _ => parts.push(part),
        }
    }
    let directory = matches!(source.rsplit('/').next(), Some("" | "." | ".."));
    let home = js_stem(home);
    let target = parts.join("/");
    let index = if target.is_empty() {
        "index".to_string()
    } else {
        format!("{target}/index")
    };
    home == index || (!directory && home == js_stem(&target))
}

/// `path` without a JavaScript or TypeScript extension.
fn js_stem(path: &str) -> &str {
    match path.rsplit_once('.') {
        Some((stem, "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs")) => stem,
        _ => path,
    }
}

fn js_params(params: Node, src: &str) -> Sig {
    sig_of(&js_param_list(params, src))
}

/// The parameters of a JavaScript or TypeScript `formal_parameters` node,
/// comments dropped, each with how it is passed. The shared reader of the
/// arity check and the heads-up contracts (`headsup::contract`).
pub(crate) fn js_param_list<'t>(params: Node<'t>, src: &str) -> Vec<Param<'t>> {
    let mut out = Vec::new();
    let mut c = params.walk();
    for p in params.named_children(&mut c) {
        let role = match p.kind() {
            "comment" => continue,
            "identifier" | "object_pattern" | "array_pattern" => ParamRole::Required,
            "assignment_pattern" | "optional_parameter" => ParamRole::Optional,
            "rest_pattern" => ParamRole::Variadic,
            "required_parameter" => {
                let pattern = p
                    .child_by_field_name("pattern")
                    .or_else(|| p.child_by_field_name("name"));
                match pattern.map(|n| n.kind()) {
                    // TypeScript's `this: T` is not an argument.
                    Some("this") => ParamRole::NotArgument,
                    Some("rest_pattern") => ParamRole::Variadic,
                    _ if pattern.and_then(|n| text(n, src)) == Some("this") => {
                        ParamRole::NotArgument
                    }
                    Some(_) if p.child_by_field_name("value").is_none() => ParamRole::Required,
                    Some(_) => ParamRole::Optional,
                    None => ParamRole::Unknown,
                }
            }
            _ => ParamRole::Unknown,
        };
        out.push(Param {
            node: p,
            name: None,
            role,
        });
    }
    out
}

// --------------------------------------------------------------- Python

fn py_node<'a>(node: Node, src: &'a str, defs: bool, py: PyScope, out: &mut Collected<'a>) {
    match node.kind() {
        "call" => {
            let (Some(func), Some(args)) = (
                node.child_by_field_name("function"),
                node.child_by_field_name("arguments"),
            ) else {
                return;
            };
            let key = match func.kind() {
                "identifier" => (Callee::Function, func),
                "attribute" => match func.child_by_field_name("attribute") {
                    Some(a) => (Callee::Method, a),
                    None => return,
                },
                _ => return,
            };
            let Some(name) = text(key.1, src) else { return };
            let n = match args.kind() {
                "generator_expression" => 1,
                "argument_list" => {
                    let mut c = args.walk();
                    let mut n = 0;
                    for a in args.named_children(&mut c) {
                        match a.kind() {
                            "comment" => {}
                            "keyword_argument" | "list_splat" | "dictionary_splat" => return,
                            _ => n += 1,
                        }
                    }
                    n
                }
                _ => return,
            };
            out.calls.push(((key.0, "", name), n, key.1.start_byte()));
        }
        "function_definition" if defs => py_define(node, src, py, out),
        "class_definition" if defs => py_class(node, src, out),
        _ => {}
    }
}

/// Define what `K(..)` takes for the class at `node`: the parameters of its
/// `__init__` without `self`. Known only for a plain class (see
/// [`py_plain_class`]) with an `__init__` of its own, whose bases are all
/// `object`, `Exception`, `abc.ABC` or plain classes of the same module. Any
/// other base may bring a metaclass or a `__new__` (with `Enum`, `K(1)` is a
/// lookup).
fn py_class<'a>(node: Node, src: &'a str, out: &mut Collected<'a>) {
    let Some(name) = node.child_by_field_name("name").and_then(|n| text(n, src)) else {
        return;
    };
    let sig = py_constructor(node, src)
        .and_then(|init| init.child_by_field_name("parameters"))
        .map_or(Sig::Unknown, |params| py_params(params, true));
    if sig != Sig::Unknown {
        out.classes.insert(name);
    }
    define(&mut out.defs, (Callee::Function, "", name), sig);
}

/// The `__init__` that alone decides what calling the class at `node` takes.
fn py_constructor<'t>(node: Node<'t>, src: &str) -> Option<Node<'t>> {
    // Not decorated, nested, local or conditional.
    let module = node.parent().filter(|p| p.kind() == "module")?;
    let init = py_plain_class(node, src)??;
    // Each class once, so a cycle of names ends.
    let mut seen = vec![node.id()];
    let mut todo = vec![node];
    while let Some(class) = todo.pop() {
        let Some(bases) = class.child_by_field_name("superclasses") else {
            continue;
        };
        for base in only_named_children(bases)? {
            let name = text(base, src)?;
            match base.kind() {
                "attribute"
                    if name == "abc.ABC"
                        && py_import_binding(module, "abc", src).as_deref() == Some("abc") => {}
                "identifier" => match py_top_level(module, name, src) {
                    PyTopLevel::Class(b) => {
                        if !seen.contains(&b.id()) {
                            py_plain_class(b, src)?;
                            seen.push(b.id());
                            todo.push(b);
                        }
                    }
                    PyTopLevel::Unbound if matches!(name, "object" | "Exception") => {}
                    _ if py_import_binding(module, name, src).as_deref() == Some("abc.ABC") => {}
                    _ => return None,
                },
                // `metaclass=M`, `*bases`, `Generic[T]`, `ns.Base`.
                _ => return None,
            }
        }
    }
    Some(init)
}

/// The class body's own `__init__`, if any. `None` when the body may bind
/// `__new__`, or `__init__` other than by one undecorated `def`.
fn py_plain_class<'t>(class: Node<'t>, src: &str) -> Option<Option<Node<'t>>> {
    let mut init = None;
    let mut c = class.walk();
    let body = class.child_by_field_name("body")?;
    for stmt in body.named_children(&mut c) {
        let def = match stmt.kind() {
            "comment" => continue,
            "decorated_definition" => stmt.child_by_field_name("definition"),
            _ => Some(stmt),
        };
        let method = def
            .filter(|d| d.kind() == "function_definition")
            .and_then(|d| d.child_by_field_name("name"))
            .and_then(|n| text(n, src));
        match method {
            Some("__init__") if init.is_none() && stmt.kind() == "function_definition" => {
                init = Some(stmt);
            }
            Some("__init__" | "__new__") => return None,
            Some(_) => {} // Its body may well call `cls.__new__(cls)`.
            None => {
                let docstring = stmt.kind() == "expression_statement"
                    && stmt.named_child_count() == 1
                    && stmt.named_child(0).is_some_and(|e| e.kind() == "string");
                let t = text(stmt, src)?;
                if !docstring && (mentions(t, "__init__") || mentions(t, "__new__")) {
                    return None;
                }
            }
        }
    }
    Some(init)
}

/// What the top level of a Python module makes of a name.
enum PyTopLevel<'t> {
    /// No statement seen to bind it: a builtin.
    Unbound,
    /// One undecorated class, and nothing else.
    Class(Node<'t>),
    /// Anything else, or not certain.
    Other,
}

fn py_top_level<'t>(module: Node<'t>, name: &str, src: &str) -> PyTopLevel<'t> {
    let has = |n: Option<Node>| {
        n.and_then(|n| text(n, src))
            .is_some_and(|t| mentions(t, name))
    };
    let mut class = None;
    let mut unsure = false;
    let mut c = module.walk();
    for stmt in module.named_children(&mut c) {
        let binds = match stmt.kind() {
            "comment" => false,
            "class_definition" if has(stmt.child_by_field_name("name")) => {
                let again = class.is_some();
                class = Some(stmt);
                again
            }
            "class_definition" => false,
            "function_definition" => has(stmt.child_by_field_name("name")),
            "decorated_definition" => has(stmt
                .child_by_field_name("definition")
                .and_then(|d| d.child_by_field_name("name"))),
            "import_statement" | "import_from_statement" => has(Some(stmt)),
            "expression_statement" => {
                // `a = b = ..` nests on the right.
                let mut at = stmt.named_child(0);
                let mut binds = false;
                while let Some(a) = at.filter(|a| a.kind() == "assignment") {
                    binds |= has(a.child_by_field_name("left"));
                    at = a.child_by_field_name("right");
                }
                binds
            }
            // `if`, `try`, ...: a class they mention may be rebound there;
            // a builtin (`except Exception:`) is only read.
            _ => {
                unsure |= has(Some(stmt));
                false
            }
        };
        if binds {
            return PyTopLevel::Other;
        }
    }
    match class {
        None => PyTopLevel::Unbound,
        Some(_) if unsure => PyTopLevel::Other,
        Some(class) => PyTopLevel::Class(class),
    }
}

/// The `module_name` of every `from M import name`, at any depth, in the
/// module at `root`. `None` when `name` may stand for something else than a
/// class defined here or imported so: another import binds it, a statement
/// at module or class level or a `global` rebinds it, or the module has a
/// `from .. import *`. Bindings local to a function are left to [`shadows`].
fn py_class_imports<'t>(root: Node<'t>, name: &str, src: &str) -> Option<Vec<Node<'t>>> {
    let mut modules = Vec::new();
    let mut c = root.walk();
    loop {
        let n = c.node();
        if n.kind() == "wildcard_import" {
            return None;
        }
        if n.kind() == "identifier" && text(n, src) == Some(name) {
            let (child, parent) = py_out_of_pattern(n)?;
            let from = parent.parent().filter(|s| {
                parent.kind() == "dotted_name"
                    && s.kind() == "import_from_statement"
                    && is_field(*s, "name", parent)
            });
            if let Some(from) = from {
                modules.push(from.child_by_field_name("module_name")?);
            } else if parent.kind() == "global_statement" {
                return None;
            } else if parent.kind() != "class_definition" && py_statement_binds(parent, child) {
                let import = matches!(parent.kind(), "aliased_import" | "dotted_name");
                if import || py_body_around(parent).is_none() {
                    return None;
                }
            }
        }
        if c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                return Some(modules);
            }
        }
    }
}

fn py_define<'a>(node: Node, src: &'a str, py: PyScope, out: &mut Collected<'a>) {
    let Some(name) = node.child_by_field_name("name").and_then(|n| text(n, src)) else {
        return;
    };
    // Dunder methods are called by the runtime; `__init__`, which `K(..)`
    // runs, is read with its class ([`py_class`]).
    if name.starts_with("__") && name.ends_with("__") {
        return;
    }
    let outer = node
        .parent()
        .filter(|p| p.kind() == "decorated_definition")
        .unwrap_or(node);
    let in_class = outer
        .parent()
        .filter(|p| p.kind() == "block")
        .and_then(|b| b.parent())
        .is_some_and(|c| c.kind() == "class_definition");
    let callee = if in_class {
        Callee::Method
    } else {
        Callee::Function
    };
    let mut is_static = false;
    let mut opaque = false;
    if outer.id() != node.id() {
        let mut c = outer.walk();
        for d in outer.named_children(&mut c) {
            if d.kind() != "decorator" {
                continue;
            }
            let t = text(d, src).unwrap_or("");
            match t.trim_start_matches('@').trim() {
                "staticmethod" => is_static = true,
                "classmethod" | "abstractmethod" | "abc.abstractmethod" | "override"
                | "typing.override" => {}
                _ if py_keeps_signature(d, src, py) => {}
                // Any other decorator may change the signature.
                _ => opaque = true,
            }
        }
    }
    let sig = match node.child_by_field_name("parameters") {
        Some(params) if !opaque => py_params(params, in_class && !is_static),
        _ => Sig::Unknown,
    };
    define(&mut out.defs, (callee, "", name), sig);
}

/// Decorators of the standard library and pytest that return a function
/// called with the same arguments as the one they decorate, by qualified
/// name: (name, may be used bare as `@name`, may be called as `@name(..)`).
const PY_KEEPS_SIGNATURE: &[(&str, bool, bool)] = &[
    // `@wraps(fn)` on a wrapper only copies `fn`'s metadata onto it.
    ("functools.wraps", false, true),
    ("functools.cache", true, false),
    ("functools.lru_cache", true, true),
    ("contextlib.contextmanager", true, false),
    ("contextlib.asynccontextmanager", true, false),
    ("typing.final", true, false),
    ("typing_extensions.final", true, false),
    ("typing_extensions.override", true, false),
    ("pytest.fixture", true, true),
];

/// Whether `decorator` (a `decorator` node) is one of
/// [`PY_KEEPS_SIGNATURE`], a `pytest.mark` marker, or a bare `@name` whose
/// `name` is a pass-through wrapper of the module's own (see
/// [`py_own_wrapper`]) or one imported from another module of the merge (see
/// [`py_imported_wrapper`]). Library names are resolved through the module's
/// top-level imports (`from functools import wraps`, `import pytest as pt`).
/// A name no import binds is never trusted as a library decorator: it may be
/// a decorator of the project's own.
fn py_keeps_signature(decorator: Node, src: &str, py: PyScope) -> bool {
    let Some(module) = py_module(decorator) else {
        return false;
    };
    if let Some((qualified, called)) = py_decorator_name(decorator, module, src) {
        if called && qualified.starts_with("pytest.mark.") {
            return true;
        }
        if PY_KEEPS_SIGNATURE
            .iter()
            .any(|&(name, bare, call)| name == qualified && if called { call } else { bare })
        {
            return true;
        }
    }
    match decorator.named_child(0) {
        Some(id) if id.kind() == "identifier" => text(id, src).is_some_and(|name| {
            py_own_wrapper(module, name, src) || py_imported_wrapper(module, name, src, py)
        }),
        _ => false,
    }
}

/// The Python modules of the merge in one version, and the unchanged ones
/// read from the repository, by path, for decorators imported from another
/// module (see [`py_imported_wrapper`]).
#[derive(Debug, Default)]
struct PyModules<'f> {
    /// Path -> (root node, source). Files that don't exist in the version
    /// (empty) or don't parse cleanly are left out.
    files: HashMap<&'f str, (Node<'f>, &'f str)>,
    /// Module path -> name -> whether [`py_own_wrapper`] holds, so each
    /// imported decorator's module is walked once per version.
    wrappers: RefCell<HashMap<&'f str, HashMap<String, bool>>>,
}

impl<'f> PyModules<'f> {
    /// The modules of `files` in version `v`, and the unchanged modules of
    /// `repo` (path, source, tree) that no file of the merge shadows.
    fn new(files: &'f [FileAnalysis<'_>], v: usize, repo: &'f [(&'f str, &'f str, Tree)]) -> Self {
        let mut out = PyModules::default();
        let mut add = |path: &'f str, src: &'f str, tree: &'f Tree| {
            let root = tree.root_node();
            if !src.is_empty() && root.kind() == "module" && !root.has_error() {
                out.files.insert(path, (root, src));
            }
        };
        let merge_paths: Vec<&str> = files.iter().filter_map(|f| f.path).collect();
        for f in files.iter().filter(|f| f.lang == Language::Python) {
            if let (Some(path), Some(tree)) = (f.path, f.trees[v].as_deref()) {
                add(path, f.src[v], tree);
            }
        }
        for (path, src, tree) in repo {
            if !merge_paths.contains(path) {
                add(path, src, tree);
            }
        }
        out
    }

    /// Whether `name` is a pass-through wrapper of the module at `path`
    /// (see [`py_own_wrapper`]); `false` if no such module is in the merge.
    fn wrapper(&self, path: &str, name: &str) -> bool {
        let Some((&path, &(root, src))) = self.files.get_key_value(path) else {
            return false;
        };
        if let Some(&known) = self
            .wrappers
            .borrow()
            .get(path)
            .and_then(|names| names.get(name))
        {
            return known;
        }
        let ok = py_own_wrapper(root, name, src);
        self.wrappers
            .borrow_mut()
            .entry(path)
            .or_default()
            .insert(name.to_string(), ok);
        ok
    }
}

/// What a Python file's decorators resolve against: the file's path and
/// the modules of the merge in the same version. The default (no path, no
/// modules) resolves no imported decorator.
#[derive(Debug, Clone, Copy, Default)]
struct PyScope<'s, 'f> {
    path: Option<&'s str>,
    modules: Option<&'s PyModules<'f>>,
}

/// Whether the bare `@name` is a pass-through wrapper (see
/// [`py_own_wrapper`]) that the module imports from another module of the
/// merge, in the same version, or from an unchanged module of the
/// repository ([`py_decorator_modules`], bead yonk-hpd5): the module's only
/// binding of `name` is one top-level `from M import target [as name]`, and
/// `target` is a pass-through wrapper of the module `M` names.
///
/// `M` is resolved conservatively, to a path of the merge (or the
/// repository's unchanged files): a relative
/// import (`from .deco import logged`, `from .. import logged`) from the
/// importing file's directory, an absolute one (`from app.deco import
/// logged`) from the repository root or `src/`, as `M.py` or
/// `M/__init__.py`. Exactly one candidate must be a Python file of the
/// merge or repository; none (a library) or several leave
/// the decorator untrusted. So that `name` cannot mean something else at
/// the decorator, it may appear in the module only in that import and as
/// bare `@name` decorators, and the module has no `from .. import *`.
fn py_imported_wrapper(module: Node, name: &str, src: &str, py: PyScope) -> bool {
    let (Some(path), Some(modules)) = (py.path, py.modules) else {
        return false;
    };
    let Some((stmt, target)) = py_from_import(module, name, src) else {
        return false;
    };
    if !py_only_imported(module, stmt, name, src) {
        return false;
    }
    let Some(candidates) = stmt
        .child_by_field_name("module_name")
        .and_then(|m| py_module_paths(m, path, src))
    else {
        return false;
    };
    let mut present = candidates
        .iter()
        .filter(|c| modules.files.contains_key(c.as_str()));
    match (present.next(), present.next()) {
        (Some(only), None) => modules.wrapper(only, target),
        _ => false,
    }
}

/// The paths a bare `@name` decorator of the Python files of `files` may be
/// imported from, in any version: the candidates (see [`py_module_paths`])
/// of the module of each top-level `from M import target [as name]` that
/// binds a decorator's name. Sorted, without duplicates; the caller reads
/// the ones the merge does not hold from the repository (bead yonk-hpd5).
pub(super) fn py_decorator_modules(files: &[FileAnalysis]) -> Vec<String> {
    let mut out = Vec::new();
    for f in files.iter().filter(|f| f.lang == Language::Python) {
        let Some(path) = f.path else { continue };
        for v in [BASE, OURS, THEIRS, MERGED] {
            let (Some(tree), src) = (f.trees[v].as_deref(), f.src[v]) else {
                continue;
            };
            let module = tree.root_node();
            let mut names: Vec<&str> = Vec::new();
            super::walk(tree, |n| {
                if n.kind() == "decorator" {
                    if let Some(name) = n
                        .named_child(0)
                        .filter(|id| id.kind() == "identifier")
                        .and_then(|id| text(id, src))
                    {
                        names.push(name);
                    }
                }
            });
            names.sort_unstable();
            names.dedup();
            for name in names {
                let Some((stmt, _)) = py_from_import(module, name, src) else {
                    continue;
                };
                if let Some(paths) = stmt
                    .child_by_field_name("module_name")
                    .and_then(|m| py_module_paths(m, path, src))
                {
                    out.extend(paths);
                }
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The last top-level statement of `module` that binds `name`, when it is
/// `from M import target [as name]` with `target` one identifier, as that
/// statement and `target`.
fn py_from_import<'t, 's>(
    module: Node<'t>,
    name: &str,
    src: &'s str,
) -> Option<(Node<'t>, &'s str)> {
    let mut found = None;
    let mut c = module.walk();
    for stmt in module.named_children(&mut c) {
        if !matches!(stmt.kind(), "import_statement" | "import_from_statement") {
            continue;
        }
        let mut c = stmt.walk();
        for item in stmt.children_by_field_name("name", &mut c) {
            let (target, local) = match item.kind() {
                "aliased_import" => (
                    item.child_by_field_name("name"),
                    item.child_by_field_name("alias").and_then(|a| text(a, src)),
                ),
                // `import a.b` binds `a`.
                "dotted_name" => (
                    Some(item),
                    text(item, src).map(|t| t.split('.').next().unwrap_or(t).trim()),
                ),
                _ => continue,
            };
            if local != Some(name) {
                continue;
            }
            found = (stmt.kind() == "import_from_statement")
                .then_some(target)
                .flatten()
                .filter(|t| t.kind() == "dotted_name" && t.named_child_count() == 1)
                .and_then(|t| text(t, src))
                .map(|t| (stmt, t));
        }
    }
    found
}

/// Whether `name` appears in `module` only inside `stmt` (its import) and
/// as bare `@name` decorators, and no wildcard import could rebind it.
fn py_only_imported(module: Node, stmt: Node, name: &str, src: &str) -> bool {
    let inside = stmt.byte_range();
    let mut c = module.walk();
    loop {
        let n = c.node();
        if n.kind() == "wildcard_import" {
            return false;
        }
        if n.kind() == "identifier"
            && text(n, src) == Some(name)
            && !(inside.start <= n.start_byte() && n.end_byte() <= inside.end)
            && !n.parent().is_some_and(|p| p.kind() == "decorator")
        {
            return false;
        }
        if c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                return true;
            }
        }
    }
}

/// The paths the module named by `module_name` (the `module_name` of a
/// `from .. import`, imported by the file at `importer`) may live at.
/// `None` when it can't be read or climbs above the repository root.
fn py_module_paths(module_name: Node, importer: &str, src: &str) -> Option<Vec<String>> {
    let dotted = |n: Node| -> Option<Vec<&str>> {
        let mut c = n.walk();
        let parts: Option<Vec<&str>> = n
            .named_children(&mut c)
            .map(|p| (p.kind() == "identifier").then(|| text(p, src)).flatten())
            .collect();
        parts.filter(|p| !p.is_empty())
    };
    let module_files = |dir: &str, parts: &[&str]| -> Vec<String> {
        let rel = parts.join("/");
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        if rel.is_empty() {
            vec![format!("{prefix}__init__.py")]
        } else {
            vec![
                format!("{prefix}{rel}.py"),
                format!("{prefix}{rel}/__init__.py"),
            ]
        }
    };
    match module_name.kind() {
        "dotted_name" => {
            let parts = dotted(module_name)?;
            let mut out = module_files("", &parts);
            out.extend(module_files("src", &parts));
            Some(out)
        }
        "relative_import" => {
            let mut c = module_name.walk();
            let mut level = 0;
            let mut parts = Vec::new();
            for ch in module_name.named_children(&mut c) {
                match ch.kind() {
                    "import_prefix" => level = text(ch, src)?.matches('.').count(),
                    "dotted_name" => parts = dotted(ch)?,
                    _ => return None,
                }
            }
            if level == 0 {
                return None;
            }
            // `.` is the importer's own directory; each further dot climbs one.
            let mut dir = importer.rsplit_once('/').map_or("", |(d, _)| d);
            for _ in 1..level {
                if dir.is_empty() {
                    return None;
                }
                dir = dir.rsplit_once('/').map_or("", |(d, _)| d);
            }
            Some(module_files(dir, &parts))
        }
        _ => None,
    }
}

/// The qualified name of the decorator `decorator` uses, resolved through
/// the module's top-level imports, and whether it is called (`@name(..)`).
/// `None` when the name is not an identifier or dotted name, or no import
/// binds its head.
fn py_decorator_name(decorator: Node, module: Node, src: &str) -> Option<(String, bool)> {
    let expr = decorator.named_child(0)?;
    let (callee, called) = match expr.kind() {
        "call" => (expr.child_by_field_name("function")?, true),
        _ => (expr, false),
    };
    if !matches!(callee.kind(), "identifier" | "attribute") {
        return None;
    }
    let dotted: String = text(callee, src)?.split_whitespace().collect();
    let (head, rest) = dotted.split_once('.').unwrap_or((dotted.as_str(), ""));
    let bound = py_import_binding(module, head, src)?;
    let qualified = if rest.is_empty() {
        bound
    } else {
        format!("{bound}.{rest}")
    };
    Some((qualified, called))
}

/// Whether `name` is the module's own decorator that only forwards the call,
/// so a function it decorates keeps its signature. It must be exactly:
///
/// ```python
/// def name(fn):
///     """An optional docstring."""
///     @functools.wraps(fn)
///     def w(*args, **kwargs):
///         return fn(*args, **kwargs)
///     return w
/// ```
///
/// a top-level, undecorated, synchronous `def`, where `wraps` resolves to
/// `functools.wraps` through the imports. Anything else (another statement,
/// other parameters, a changed argument list) is not trusted. So that the
/// name cannot mean something else at the call site, `name` must appear in
/// the module only as that `def`'s name and as bare `@name` decorators: an
/// import, assignment, second definition, parameter or any other use of the
/// identifier, anywhere in the module, or a wildcard import makes it
/// untrusted.
fn py_own_wrapper(module: Node, name: &str, src: &str) -> bool {
    let mut def = None;
    let mut ok = true;
    let mut c = module.walk();
    'walk: loop {
        let n = c.node();
        // `from m import *` may rebind the name.
        if n.kind() == "wildcard_import" {
            ok = false;
            break;
        }
        if n.kind() == "identifier" && text(n, src) == Some(name) {
            let parent = n.parent();
            let is_def_name = parent.is_some_and(|p| {
                p.kind() == "function_definition"
                    && p.child_by_field_name("name")
                        .is_some_and(|x| x.id() == n.id())
            });
            if is_def_name && def.is_none() {
                def = parent;
            } else if !parent.is_some_and(|p| p.kind() == "decorator") {
                ok = false;
                break;
            }
        }
        if c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                break 'walk;
            }
        }
    }
    match def {
        Some(def) if ok => py_is_forwarding_wrapper(def, module, src),
        _ => false,
    }
}

/// The shape check of [`py_own_wrapper`] on its `function_definition`.
fn py_is_forwarding_wrapper(def: Node, module: Node, src: &str) -> bool {
    // Top-level, undecorated, not `async def`.
    if def.parent().map(|p| p.id()) != Some(module.id())
        || def.child(0).map(|c| c.kind()) != Some("def")
    {
        return false;
    }
    let Some(fn_name) = def
        .child_by_field_name("parameters")
        .and_then(|p| only_named_children(p).filter(|v| v.len() == 1))
        .and_then(|v| {
            (v[0].kind() == "identifier")
                .then(|| text(v[0], src))
                .flatten()
        })
    else {
        return false;
    };
    let Some(mut body) = def
        .child_by_field_name("body")
        .and_then(only_named_children)
    else {
        return false;
    };
    // An optional docstring.
    if body.first().is_some_and(|s| {
        s.kind() == "expression_statement"
            && s.named_child_count() == 1
            && s.named_child(0).is_some_and(|e| e.kind() == "string")
    }) {
        body.remove(0);
    }
    let [inner, ret] = body[..] else {
        return false;
    };
    // `return w`
    let Some(inner_def) = (inner.kind() == "decorated_definition")
        .then(|| inner.child_by_field_name("definition"))
        .flatten()
        .filter(|d| {
            d.kind() == "function_definition" && d.child(0).map(|c| c.kind()) == Some("def")
        })
    else {
        return false;
    };
    let Some(w) = inner_def
        .child_by_field_name("name")
        .and_then(|n| text(n, src))
    else {
        return false;
    };
    if w == fn_name || !py_returns_identifier(ret, w, src) {
        return false;
    }
    // Exactly one decorator: `@wraps(fn)`, `wraps` being `functools.wraps`.
    let Some(decorators) = only_named_children(inner) else {
        return false;
    };
    let [deco, _definition] = decorators[..] else {
        return false;
    };
    if deco.kind() != "decorator"
        || py_decorator_name(deco, module, src) != Some(("functools.wraps".to_string(), true))
    {
        return false;
    }
    // `def name(wraps): @wraps(wraps)` would read the parameter, not the
    // import: the names in `@wraps(..)` must not be locals of `name`.
    let head = deco
        .named_child(0)
        .and_then(|call| call.child_by_field_name("function"))
        .and_then(|f| text(f, src))
        .and_then(|t| t.split('.').next())
        .map(str::trim);
    if head == Some(fn_name) || head == Some(w) {
        return false;
    }
    let wraps_args = deco
        .named_child(0)
        .and_then(|call| call.child_by_field_name("arguments"))
        .and_then(only_named_children);
    if !matches!(wraps_args.as_deref(), Some([a]) if a.kind() == "identifier" && text(*a, src) == Some(fn_name))
    {
        return false;
    }
    // `(*args, **kwargs)`
    let Some(params) = inner_def
        .child_by_field_name("parameters")
        .and_then(only_named_children)
    else {
        return false;
    };
    let [star, star2] = params[..] else {
        return false;
    };
    let (Some(args), Some(kwargs)) = (
        splat_name(star, "list_splat_pattern", src),
        splat_name(star2, "dictionary_splat_pattern", src),
    ) else {
        return false;
    };
    if args == kwargs || args == fn_name || kwargs == fn_name {
        return false;
    }
    // A body of exactly `return fn(*args, **kwargs)`.
    let Some(stmts) = inner_def
        .child_by_field_name("body")
        .and_then(only_named_children)
    else {
        return false;
    };
    let [stmt] = stmts[..] else {
        return false;
    };
    let Some(call) = (stmt.kind() == "return_statement" && stmt.named_child_count() == 1)
        .then(|| stmt.named_child(0))
        .flatten()
        .filter(|c| c.kind() == "call")
    else {
        return false;
    };
    let callee_ok = call
        .child_by_field_name("function")
        .is_some_and(|f| f.kind() == "identifier" && text(f, src) == Some(fn_name));
    let Some(call_args) = call
        .child_by_field_name("arguments")
        .and_then(only_named_children)
    else {
        return false;
    };
    callee_ok
        && matches!(call_args[..], [a, b]
            if splat_name(a, "list_splat", src) == Some(args)
                && splat_name(b, "dictionary_splat", src) == Some(kwargs))
}

/// The named children of `n`, comments left out; `None` if any is an error.
fn only_named_children(n: Node) -> Option<Vec<Node>> {
    let mut c = n.walk();
    let v: Vec<Node> = n
        .named_children(&mut c)
        .filter(|x| x.kind() != "comment")
        .collect();
    (!v.iter().any(|x| x.is_error() || x.is_missing())).then_some(v)
}

/// `name` when `n` is a `kind` node (`*name`, `**name`) over one identifier.
fn splat_name<'a>(n: Node, kind: &str, src: &'a str) -> Option<&'a str> {
    if n.kind() != kind || n.named_child_count() != 1 {
        return None;
    }
    n.named_child(0)
        .filter(|i| i.kind() == "identifier")
        .and_then(|i| text(i, src))
}

/// Whether `stmt` is `return name`.
fn py_returns_identifier(stmt: Node, name: &str, src: &str) -> bool {
    stmt.kind() == "return_statement"
        && stmt.named_child_count() == 1
        && stmt
            .named_child(0)
            .is_some_and(|e| e.kind() == "identifier" && text(e, src) == Some(name))
}

/// The `module` node `node` sits in.
fn py_module(node: Node) -> Option<Node> {
    let mut n = node;
    while let Some(p) = n.parent() {
        n = p;
    }
    (n.kind() == "module").then_some(n)
}

/// What the module's top-level imports bind `name` to: `import a.b` binds
/// `a` to `a`, `import a as x` binds `x` to `a`, `from a import b as x`
/// binds `x` to `a.b`. The last import of the name wins; relative imports
/// (`from . import x`) bind nothing known.
fn py_import_binding(module: Node, name: &str, src: &str) -> Option<String> {
    let mut found = None;
    let mut c = module.walk();
    for stmt in module.named_children(&mut c) {
        let from = match stmt.kind() {
            "import_statement" => None,
            "import_from_statement" => {
                let m = stmt.child_by_field_name("module_name");
                Some(
                    m.filter(|m| m.kind() == "dotted_name")
                        .and_then(|m| text(m, src)),
                )
            }
            _ => continue,
        };
        let mut c = stmt.walk();
        for item in stmt.children_by_field_name("name", &mut c) {
            let (target, local) = match item.kind() {
                "aliased_import" => {
                    let (Some(t), Some(a)) = (
                        item.child_by_field_name("name").and_then(|n| text(n, src)),
                        item.child_by_field_name("alias").and_then(|n| text(n, src)),
                    ) else {
                        continue;
                    };
                    (t, a)
                }
                "dotted_name" => {
                    let Some(t) = text(item, src) else { continue };
                    // `import a.b` binds `a`.
                    (t, t.split('.').next().unwrap_or(t))
                }
                _ => continue,
            };
            if local != name {
                continue;
            }
            found = match from {
                None if item.kind() == "dotted_name" => Some(local.to_string()),
                None => Some(target.to_string()),
                Some(Some(m)) => Some(format!("{m}.{target}")),
                // A relative import: unknown.
                Some(None) => None,
            };
        }
    }
    found
}

fn py_params(params: Node, bound: bool) -> Sig {
    let list = py_param_list(params);
    if bound {
        // `self` / `cls` is bound by the member call: drop the first
        // positional parameter, which needs one.
        match list
            .iter()
            .position(|p| matches!(p.role, ParamRole::Required | ParamRole::Optional))
        {
            Some(i) => {
                let mut rest = list;
                rest.remove(i);
                return sig_of(&rest);
            }
            None if list.iter().any(|p| p.role == ParamRole::Variadic) => {}
            None => return Sig::Unknown,
        }
    }
    sig_of(&list)
}

/// The parameters of a Python `parameters` node, comments dropped, each
/// with how it is passed. The shared reader of the arity check and the
/// heads-up contracts (`headsup::contract`).
pub(crate) fn py_param_list(params: Node) -> Vec<Param> {
    let mut out = Vec::new();
    let mut keyword_only = false;
    let mut c = params.walk();
    for p in params.named_children(&mut c) {
        let role = match p.kind() {
            "comment" => continue,
            "positional_separator" => ParamRole::Separator,
            "keyword_separator" => {
                keyword_only = true;
                ParamRole::Separator
            }
            "dictionary_splat_pattern" => ParamRole::KeywordSplat,
            "list_splat_pattern" => {
                keyword_only = true;
                ParamRole::Variadic
            }
            // Keyword-only parameters are passed by name, never counted.
            "identifier" | "tuple_pattern" | "default_parameter" | "typed_default_parameter"
                if keyword_only =>
            {
                ParamRole::KeywordOnly
            }
            "identifier" | "tuple_pattern" => ParamRole::Required,
            "default_parameter" | "typed_default_parameter" => ParamRole::Optional,
            "typed_parameter" => {
                let mut c = p.walk();
                let splat = p.named_children(&mut c).find_map(|ch| match ch.kind() {
                    "list_splat_pattern" => Some(true),
                    "dictionary_splat_pattern" => Some(false),
                    _ => None,
                });
                match splat {
                    Some(true) => {
                        keyword_only = true;
                        ParamRole::Variadic
                    }
                    Some(false) => ParamRole::KeywordSplat,
                    None if keyword_only => ParamRole::KeywordOnly,
                    None => ParamRole::Required,
                }
            }
            _ => ParamRole::Unknown,
        };
        out.push(Param {
            node: p,
            name: None,
            role,
        });
    }
    out
}

// ------------------------------------------------------------------- Go

fn go_node<'a>(node: Node, src: &'a str, defs: bool, go: &GoFile<'a>, out: &mut Collected<'a>) {
    match node.kind() {
        "call_expression" => {
            let (Some(func), Some(args)) = (
                node.child_by_field_name("function"),
                node.child_by_field_name("arguments"),
            ) else {
                return;
            };
            let key = match func.kind() {
                "identifier" => (Callee::Function, go.package, func),
                "selector_expression" => {
                    let Some(field) = func.child_by_field_name("field") else {
                        return;
                    };
                    let operand = func
                        .child_by_field_name("operand")
                        .filter(|o| o.kind() == "identifier")
                        .and_then(|o| text(o, src));
                    match operand.and_then(|o| go.imports.get(o)) {
                        // `pkg.F(..)`: a function of that package.
                        Some(&Some(package)) => (Callee::Function, package, field),
                        // A package outside the merge: nothing to match.
                        Some(None) => return,
                        None => (Callee::Method, "", field),
                    }
                }
                _ => return,
            };
            let Some(name) = text(key.2, src) else { return };
            let mut c = args.walk();
            let mut n = 0;
            let mut only_call = false;
            for a in args.named_children(&mut c) {
                match a.kind() {
                    "comment" => {}
                    "variadic_argument" => return,
                    k => {
                        n += 1;
                        only_call = n == 1 && k == "call_expression";
                    }
                }
            }
            if n == 1 && only_call {
                return; // `f(g())` may spread a multi-value result.
            }
            out.calls
                .push(((key.0, key.1, name), n, key.2.start_byte()));
        }
        "function_declaration" if defs => {
            go_define(node, (Callee::Function, go.package), src, out);
        }
        "method_declaration" | "method_elem" if defs => {
            go_define(node, (Callee::Method, ""), src, out);
        }
        _ => {}
    }
}

/// Each Go file's directory and `package` name, for one version: a
/// directory maps to its package (`None` when its files disagree).
type Packages<'a> = HashMap<&'a str, Option<&'a str>>;

/// One version's Go packages of the merge (by directory) and the modules
/// whose `go.mod` is in the merge, which resolve import paths exactly.
#[derive(Debug)]
struct GoPackages<'a, 'm> {
    dirs: Packages<'a>,
    modules: &'m [(&'m str, &'m str)],
}

/// The Go modules whose `go.mod` is in the merge, per version (base, ours,
/// theirs, merged): the `go.mod`'s directory (`""` at the root) and its
/// module path.
pub(super) type GoModules<'a> = [Vec<(&'a str, &'a str)>; 4];

/// The Go modules of `files` (see [`GoModules`]), from each `go.mod`'s
/// `module` line, per version (bead yonk-pb2m).
pub(super) fn go_modules<'a>(files: &[super::FileVersions<'a>]) -> GoModules<'a> {
    let mut out: GoModules = Default::default();
    for f in files {
        let dir = match f.path.rsplit_once('/') {
            Some((dir, "go.mod")) => dir,
            None if f.path == "go.mod" => "",
            _ => continue,
        };
        for (v, text) in [f.base, f.ours, f.theirs, f.merged].into_iter().enumerate() {
            if let Some(module) = go_mod_module(text) {
                out[v].push((dir, module));
            }
        }
    }
    out
}

/// The module path in a `go.mod`'s `module` directive (`module
/// example.com/m`, quoted or not, a trailing comment dropped).
fn go_mod_module(text: &str) -> Option<&str> {
    text.lines().find_map(|line| {
        let line = line.split("//").next()?.trim();
        let rest = line.strip_prefix("module")?;
        if !rest.starts_with(char::is_whitespace) {
            return None;
        }
        let path = rest.trim().trim_matches(|c| c == '"' || c == '`');
        (!path.is_empty() && !path.contains(char::is_whitespace)).then_some(path)
    })
}

/// The Go packages of the merge in version `v`, by directory. Files
/// without a path (a one-file check) are left out; files at the root have
/// the directory `""`, which only a `go.mod` can name (see
/// [`go_import_target`]).
fn go_packages<'a>(files: &[FileAnalysis<'a>], v: usize) -> Packages<'a> {
    let mut out: Packages = HashMap::new();
    for f in files.iter().filter(|f| family(f.lang) == Some(Family::Go)) {
        let Some(path) = f.path else {
            continue;
        };
        let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
        let Some(tree) = f.trees[v].as_ref() else {
            continue;
        };
        let Some(package) = go_package_name(tree.root_node(), f.src[v]) else {
            continue;
        };
        out.entry(dir)
            .and_modify(|p| {
                if *p != Some(package) {
                    *p = None;
                }
            })
            .or_insert(Some(package));
    }
    out
}

/// The name in a Go file's `package` clause.
fn go_package_name<'a>(root: Node, src: &'a str) -> Option<&'a str> {
    let mut c = root.walk();
    let clause = root
        .named_children(&mut c)
        .find(|n| n.kind() == "package_clause")?;
    let mut c = clause.walk();
    let name = clause
        .named_children(&mut c)
        .find(|n| n.kind() == "package_identifier")?;
    text(name, src)
}

/// What a Go file's calls resolve against: its own package's name, and the
/// names its imports bind, each with the package of the merge it imports
/// (`None`: a package outside the merge).
#[derive(Debug, Default)]
struct GoFile<'a> {
    package: &'a str,
    imports: HashMap<&'a str, Option<&'a str>>,
}

fn go_file<'a>(root: Node, src: &'a str, packages: &GoPackages<'a, '_>) -> GoFile<'a> {
    let mut out = GoFile {
        package: go_package_name(root, src).unwrap_or(""),
        imports: HashMap::new(),
    };
    let mut c = root.walk();
    for decl in root
        .named_children(&mut c)
        .filter(|n| n.kind() == "import_declaration")
    {
        let mut c = decl.walk();
        let mut specs: Vec<Node> = Vec::new();
        for n in decl.named_children(&mut c) {
            match n.kind() {
                "import_spec" => specs.push(n),
                "import_spec_list" => {
                    let mut c = n.walk();
                    specs.extend(
                        n.named_children(&mut c)
                            .filter(|s| s.kind() == "import_spec"),
                    );
                }
                _ => {}
            }
        }
        for spec in specs {
            let Some(path) = spec
                .child_by_field_name("path")
                .and_then(|p| text(p, src))
                .map(|p| p.trim_matches(|c| c == '"' || c == '`'))
            else {
                continue;
            };
            let package = go_import_target(path, packages);
            // Without an alias an import binds its package's own name: the
            // `package` clause's for a package of the merge, else a guess
            // from the path.
            let local = match spec.child_by_field_name("name") {
                Some(n) if n.kind() == "package_identifier" => text(n, src),
                // `.` and `_` imports bind no name.
                Some(_) => None,
                None => package.or_else(|| go_import_name(path)),
            };
            if let Some(local) = local {
                out.imports.insert(local, package);
            }
        }
    }
    out
}

/// The name an import binds without an alias: its path's last element,
/// skipping a major-version suffix (`example.com/mod/v2` binds `mod`).
fn go_import_name(path: &str) -> Option<&str> {
    let mut parts = path.rsplit('/');
    let last = parts.next()?;
    let major =
        last.len() > 1 && last.starts_with('v') && last[1..].bytes().all(|b| b.is_ascii_digit());
    let name = if major { parts.next()? } else { last };
    (!name.is_empty()).then_some(name)
}

/// The package of the merge an import path names. With a `go.mod` of the
/// merge whose module path is the import path or a prefix of it (the
/// longest one), exactly: the package in that module's directory plus the
/// rest of the path (`example.com/m/internal/util` in module `example.com/m`
/// at the root names `internal/util`); a path outside every such module
/// names no package of the merge (bead yonk-pb2m). Without a `go.mod`, the
/// one package whose directory is a whole-element suffix of the path.
fn go_import_target<'a>(path: &str, packages: &GoPackages<'a, '_>) -> Option<&'a str> {
    if !packages.modules.is_empty() {
        let (dir, module) = packages
            .modules
            .iter()
            .filter(|(_, m)| {
                path.strip_prefix(m)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
            .max_by_key(|(_, m)| m.len())?;
        let rest = path[module.len()..].trim_start_matches('/');
        let target = match (dir.is_empty(), rest.is_empty()) {
            (true, _) => rest.to_owned(),
            (false, true) => (*dir).to_owned(),
            (false, false) => format!("{dir}/{rest}"),
        };
        return packages.dirs.get(target.as_str()).copied().flatten();
    }
    let mut found = None;
    for (&dir, &package) in &packages.dirs {
        let tail = !dir.is_empty()
            && path.len() >= dir.len()
            && path.ends_with(dir)
            && (path.len() == dir.len() || path.as_bytes()[path.len() - dir.len() - 1] == b'/');
        if tail {
            if found.is_some() {
                return None; // Two directories match: ambiguous.
            }
            found = Some(package?);
        }
    }
    found
}

fn go_define<'a>(
    node: Node,
    (callee, package): (Callee, &'a str),
    src: &'a str,
    out: &mut Collected<'a>,
) {
    let Some(name) = node.child_by_field_name("name").and_then(|n| text(n, src)) else {
        return;
    };
    let sig = match node.child_by_field_name("parameters") {
        Some(params) => go_params(params),
        None => Sig::Unknown,
    };
    define(&mut out.defs, (callee, package, name), sig);
}

fn go_params(params: Node) -> Sig {
    sig_of(&go_param_list(params))
}

/// The parameters of a Go `parameter_list`, comments dropped: one entry
/// per declared name (`a, b int` is two, each with its `name`), one for an
/// unnamed parameter or a variadic one. The shared reader of the arity
/// check and the heads-up contracts (`headsup::contract`).
pub(crate) fn go_param_list(params: Node) -> Vec<Param> {
    let mut out = Vec::new();
    let mut c = params.walk();
    for p in params.named_children(&mut c) {
        match p.kind() {
            "comment" => {}
            "parameter_declaration" => {
                let before = out.len();
                let mut c = p.walk();
                out.extend(p.children_by_field_name("name", &mut c).map(|n| Param {
                    node: p,
                    name: Some(n),
                    role: ParamRole::Required,
                }));
                if out.len() == before {
                    out.push(Param {
                        node: p,
                        name: None,
                        role: ParamRole::Required,
                    });
                }
            }
            kind => out.push(Param {
                node: p,
                name: None,
                role: if kind == "variadic_parameter_declaration" {
                    ParamRole::Variadic
                } else {
                    ParamRole::Unknown
                },
            }),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{check, check_merge, FileVersions};
    use super::*;

    /// One merge of one file: base, ours, theirs, merged, and the symbol an
    /// arity finding must name (`None`: no arity finding at all).
    struct Case {
        name: &'static str,
        lang: Language,
        base: &'static str,
        ours: &'static str,
        theirs: &'static str,
        merged: &'static str,
        expect: Option<&'static str>,
    }

    fn run(cases: &[Case]) {
        for c in cases {
            let findings = check(c.lang, c.base, c.ours, c.theirs, c.merged);
            let arity: Vec<&Finding> = findings
                .iter()
                .filter(|f| f.kind == FindingKind::ArityMismatch)
                .collect();
            match c.expect {
                Some(sym) => {
                    assert_eq!(arity.len(), 1, "{}: {findings:#?}", c.name);
                    assert_eq!(arity[0].symbol, sym, "{}", c.name);
                }
                None => assert!(arity.is_empty(), "{}: {findings:#?}", c.name),
            }
        }
    }

    #[test]
    fn added_required_parameter_vs_old_arity_call() {
        run(&[
            Case {
                name: "ts: ours adds a parameter, theirs adds a call",
                lang: Language::TypeScript,
                base: "function greet(name: string): string {\n  return name;\n}\n\nfunction main() {\n  return 0;\n}\n",
                ours: "function greet(name: string, greeting: string): string {\n  return greeting + name;\n}\n\nfunction main() {\n  return 0;\n}\n",
                theirs: "function greet(name: string): string {\n  return name;\n}\n\nfunction main() {\n  return greet(\"x\");\n}\n",
                merged: "function greet(name: string, greeting: string): string {\n  return greeting + name;\n}\n\nfunction main() {\n  return greet(\"x\");\n}\n",
                expect: Some("greet"),
            },
            Case {
                name: "python: theirs adds a parameter, ours adds a call",
                lang: Language::Python,
                base: "def area(w):\n    return w * w\n\n\ndef main():\n    return 0\n",
                ours: "def area(w):\n    return w * w\n\n\ndef main():\n    return area(2)\n",
                theirs: "def area(w, h):\n    return w * h\n\n\ndef main():\n    return 0\n",
                merged: "def area(w, h):\n    return w * h\n\n\ndef main():\n    return area(2)\n",
                expect: Some("area"),
            },
            Case {
                name: "go: ours adds a parameter, theirs adds a call",
                lang: Language::Go,
                base: "package p\n\nfunc Add(a int) int {\n\treturn a\n}\n\nfunc Main() int {\n\treturn 0\n}\n",
                ours: "package p\n\nfunc Add(a, b int) int {\n\treturn a + b\n}\n\nfunc Main() int {\n\treturn 0\n}\n",
                theirs: "package p\n\nfunc Add(a int) int {\n\treturn a\n}\n\nfunc Main() int {\n\treturn Add(1)\n}\n",
                merged: "package p\n\nfunc Add(a, b int) int {\n\treturn a + b\n}\n\nfunc Main() int {\n\treturn Add(1)\n}\n",
                expect: Some("Add"),
            },
            Case {
                name: "python method: ours adds a parameter, theirs adds a call",
                lang: Language::Python,
                base: "class C:\n    def run(self, a):\n        return a\n\n\ndef main(c):\n    return 0\n",
                ours: "class C:\n    def run(self, a, b):\n        return a + b\n\n\ndef main(c):\n    return 0\n",
                theirs: "class C:\n    def run(self, a):\n        return a\n\n\ndef main(c):\n    return c.run(1)\n",
                merged: "class C:\n    def run(self, a, b):\n        return a + b\n\n\ndef main(c):\n    return c.run(1)\n",
                expect: Some("run"),
            },
            Case {
                name: "go method: theirs removes a parameter, ours adds a call",
                lang: Language::Go,
                base: "package p\n\ntype T struct{}\n\nfunc (t T) Do(a, b int) int {\n\treturn a\n}\n\nfunc Main(t T) int {\n\treturn 0\n}\n",
                ours: "package p\n\ntype T struct{}\n\nfunc (t T) Do(a, b int) int {\n\treturn a\n}\n\nfunc Main(t T) int {\n\treturn t.Do(1, 2)\n}\n",
                theirs: "package p\n\ntype T struct{}\n\nfunc (t T) Do(a int) int {\n\treturn a\n}\n\nfunc Main(t T) int {\n\treturn 0\n}\n",
                merged: "package p\n\ntype T struct{}\n\nfunc (t T) Do(a int) int {\n\treturn a\n}\n\nfunc Main(t T) int {\n\treturn t.Do(1, 2)\n}\n",
                expect: Some("Do"),
            },
            Case {
                name: "js arrow: ours removes a parameter, theirs adds a call",
                lang: Language::JavaScript,
                base: "const f = (a, b) => a + b;\n\nfunction main() {\n  return 0;\n}\n",
                ours: "const f = (a) => a;\n\nfunction main() {\n  return 0;\n}\n",
                theirs: "const f = (a, b) => a + b;\n\nfunction main() {\n  return f(1, 2);\n}\n",
                merged: "const f = (a) => a;\n\nfunction main() {\n  return f(1, 2);\n}\n",
                expect: Some("f"),
            },
        ]);
    }

    #[test]
    fn optional_default_rest_and_variadic_parameters_are_never_required() {
        run(&[
            Case {
                name: "ts optional parameter",
                lang: Language::TypeScript,
                base: "function g(a: number) {\n  return a;\n}\n\nfunction main() {\n  return 0;\n}\n",
                ours: "function g(a: number, b?: number) {\n  return a;\n}\n\nfunction main() {\n  return 0;\n}\n",
                theirs: "function g(a: number) {\n  return a;\n}\n\nfunction main() {\n  return g(1);\n}\n",
                merged: "function g(a: number, b?: number) {\n  return a;\n}\n\nfunction main() {\n  return g(1);\n}\n",
                expect: None,
            },
            Case {
                name: "ts default parameter",
                lang: Language::TypeScript,
                base: "function g(a: number) {\n  return a;\n}\n\nfunction main() {\n  return 0;\n}\n",
                ours: "function g(a: number, b: number = 2) {\n  return a + b;\n}\n\nfunction main() {\n  return 0;\n}\n",
                theirs: "function g(a: number) {\n  return a;\n}\n\nfunction main() {\n  return g(1);\n}\n",
                merged: "function g(a: number, b: number = 2) {\n  return a + b;\n}\n\nfunction main() {\n  return g(1);\n}\n",
                expect: None,
            },
            Case {
                name: "ts rest parameter",
                lang: Language::TypeScript,
                base: "function g(a: number) {\n  return a;\n}\n\nfunction main() {\n  return 0;\n}\n",
                ours: "function g(a: number, ...more: number[]) {\n  return a;\n}\n\nfunction main() {\n  return 0;\n}\n",
                theirs: "function g(a: number) {\n  return a;\n}\n\nfunction main() {\n  return g(1);\n}\n",
                merged: "function g(a: number, ...more: number[]) {\n  return a;\n}\n\nfunction main() {\n  return g(1);\n}\n",
                expect: None,
            },
            Case {
                name: "js default and rest parameters",
                lang: Language::JavaScript,
                base: "function g(a) {\n  return a;\n}\n\nfunction main() {\n  return 0;\n}\n",
                ours: "function g(a, b = 1, ...rest) {\n  return a;\n}\n\nfunction main() {\n  return 0;\n}\n",
                theirs: "function g(a) {\n  return a;\n}\n\nfunction main() {\n  return g(1);\n}\n",
                merged: "function g(a, b = 1, ...rest) {\n  return a;\n}\n\nfunction main() {\n  return g(1);\n}\n",
                expect: None,
            },
            Case {
                name: "python default parameter",
                lang: Language::Python,
                base: "def g(a):\n    return a\n\n\ndef main():\n    return 0\n",
                ours: "def g(a, b=1, c: int = 2):\n    return a\n\n\ndef main():\n    return 0\n",
                theirs: "def g(a):\n    return a\n\n\ndef main():\n    return g(1)\n",
                merged: "def g(a, b=1, c: int = 2):\n    return a\n\n\ndef main():\n    return g(1)\n",
                expect: None,
            },
            Case {
                name: "python *args, **kwargs and keyword-only",
                lang: Language::Python,
                base: "def g(a):\n    return a\n\n\ndef main():\n    return 0\n",
                ours: "def g(a, *args, key, **kwargs):\n    return a\n\n\ndef main():\n    return 0\n",
                theirs: "def g(a):\n    return a\n\n\ndef main():\n    return g(1)\n",
                merged: "def g(a, *args, key, **kwargs):\n    return a\n\n\ndef main():\n    return g(1)\n",
                expect: None,
            },
            Case {
                name: "python bare * keyword-only",
                lang: Language::Python,
                base: "def g(a):\n    return a\n\n\ndef main():\n    return 0\n",
                ours: "def g(a, *, strict: bool):\n    return a\n\n\ndef main():\n    return 0\n",
                theirs: "def g(a):\n    return a\n\n\ndef main():\n    return g(1)\n",
                merged: "def g(a, *, strict: bool):\n    return a\n\n\ndef main():\n    return g(1)\n",
                expect: None,
            },
            Case {
                name: "python keyword argument call is skipped",
                lang: Language::Python,
                base: "def g(a):\n    return a\n\n\ndef main():\n    return 0\n",
                ours: "def g(a, b):\n    return a\n\n\ndef main():\n    return 0\n",
                theirs: "def g(a):\n    return a\n\n\ndef main():\n    return g(1, **extra)\n",
                merged: "def g(a, b):\n    return a\n\n\ndef main():\n    return g(1, **extra)\n",
                expect: None,
            },
            Case {
                name: "go variadic parameter",
                lang: Language::Go,
                base: "package p\n\nfunc Sum(a int) int {\n\treturn a\n}\n\nfunc Main() int {\n\treturn 0\n}\n",
                ours: "package p\n\nfunc Sum(a int, more ...int) int {\n\treturn a\n}\n\nfunc Main() int {\n\treturn 0\n}\n",
                theirs: "package p\n\nfunc Sum(a int) int {\n\treturn a\n}\n\nfunc Main() int {\n\treturn Sum(1)\n}\n",
                merged: "package p\n\nfunc Sum(a int, more ...int) int {\n\treturn a\n}\n\nfunc Main() int {\n\treturn Sum(1)\n}\n",
                expect: None,
            },
            Case {
                name: "go call spreading a multi-value result",
                lang: Language::Go,
                base: "package p\n\nfunc Add(a int) int {\n\treturn a\n}\n\nfunc Main() int {\n\treturn 0\n}\n",
                ours: "package p\n\nfunc Add(a, b int) int {\n\treturn a + b\n}\n\nfunc Main() int {\n\treturn 0\n}\n",
                theirs: "package p\n\nfunc Add(a int) int {\n\treturn a\n}\n\nfunc Main() int {\n\treturn Add(two())\n}\n",
                merged: "package p\n\nfunc Add(a, b int) int {\n\treturn a + b\n}\n\nfunc Main() int {\n\treturn Add(two())\n}\n",
                expect: None,
            },
            Case {
                name: "python decorator known to keep the signature (bead yonk-tr0z)",
                lang: Language::Python,
                base: "import functools\n\n\n@functools.lru_cache\ndef g(a):\n    return a\n\n\ndef main():\n    return 0\n",
                ours: "import functools\n\n\n@functools.lru_cache\ndef g(a, b):\n    return a\n\n\ndef main():\n    return 0\n",
                theirs: "import functools\n\n\n@functools.lru_cache\ndef g(a):\n    return a\n\n\ndef main():\n    return g(1)\n",
                merged: "import functools\n\n\n@functools.lru_cache\ndef g(a, b):\n    return a\n\n\ndef main():\n    return g(1)\n",
                expect: Some("g"),
            },
            Case {
                name: "python decorator of the project's own that forwards the call (bead yonk-62nx)",
                lang: Language::Python,
                base: "from functools import wraps\n\n\ndef logged(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n\n\n@logged\ndef g(a):\n    return a\n\n\ndef main():\n    return 0\n",
                ours: "from functools import wraps\n\n\ndef logged(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n\n\n@logged\ndef g(a, b):\n    return a\n\n\ndef main():\n    return 0\n",
                theirs: "from functools import wraps\n\n\ndef logged(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n\n\n@logged\ndef g(a):\n    return a\n\n\ndef main():\n    return g(1)\n",
                merged: "from functools import wraps\n\n\ndef logged(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n\n\n@logged\ndef g(a, b):\n    return a\n\n\ndef main():\n    return g(1)\n",
                expect: Some("g"),
            },
            Case {
                name: "python decorator may change the signature",
                lang: Language::Python,
                base: "@wrap\ndef g(a):\n    return a\n\n\ndef main():\n    return 0\n",
                ours: "@wrap\ndef g(a, b):\n    return a\n\n\ndef main():\n    return 0\n",
                theirs: "@wrap\ndef g(a):\n    return a\n\n\ndef main():\n    return g(1)\n",
                merged: "@wrap\ndef g(a, b):\n    return a\n\n\ndef main():\n    return g(1)\n",
                expect: None,
            },
        ]);
    }

    #[test]
    fn both_sides_agreeing_on_the_new_signature_is_no_finding() {
        run(&[
            Case {
                name: "ts: both add the parameter, theirs calls with it",
                lang: Language::TypeScript,
                base: "function greet(name: string) {\n  return name;\n}\n\nfunction main() {\n  return 0;\n}\n",
                ours: "function greet(name: string, greeting: string) {\n  return greeting + name;\n}\n\nfunction main() {\n  return 0;\n}\n",
                theirs: "function greet(name: string, greeting: string) {\n  return greeting + name;\n}\n\nfunction main() {\n  return greet(\"x\", \"hi\");\n}\n",
                merged: "function greet(name: string, greeting: string) {\n  return greeting + name;\n}\n\nfunction main() {\n  return greet(\"x\", \"hi\");\n}\n",
                expect: None,
            },
            Case {
                name: "python: both add the parameter",
                lang: Language::Python,
                base: "def area(w):\n    return w * w\n\n\ndef main():\n    return 0\n",
                ours: "def area(w, h):\n    return w * h\n\n\ndef main():\n    return area(2, 3)\n",
                theirs: "def area(w, h):\n    return w * h\n\n\ndef main():\n    return 0\n",
                merged: "def area(w, h):\n    return w * h\n\n\ndef main():\n    return area(2, 3)\n",
                expect: None,
            },
            Case {
                name: "go: both add the parameter",
                lang: Language::Go,
                base: "package p\n\nfunc Add(a int) int {\n\treturn a\n}\n\nfunc Main() int {\n\treturn 0\n}\n",
                ours: "package p\n\nfunc Add(a, b int) int {\n\treturn a + b\n}\n\nfunc Main() int {\n\treturn 0\n}\n",
                theirs: "package p\n\nfunc Add(a, b int) int {\n\treturn a + b\n}\n\nfunc Main() int {\n\treturn Add(1, 2)\n}\n",
                merged: "package p\n\nfunc Add(a, b int) int {\n\treturn a + b\n}\n\nfunc Main() int {\n\treturn Add(1, 2)\n}\n",
                expect: None,
            },
            Case {
                name: "go: the other side's call already uses the new arity",
                lang: Language::Go,
                base: "package p\n\nfunc Add(a int) int {\n\treturn a\n}\n\nfunc Main() int {\n\treturn 0\n}\n",
                ours: "package p\n\nfunc Add(a, b int) int {\n\treturn a + b\n}\n\nfunc Main() int {\n\treturn 0\n}\n",
                theirs: "package p\n\nfunc Add(a int) int {\n\treturn a\n}\n\nfunc Main() int {\n\treturn 0\n}\n\nfunc Other() int {\n\treturn 1\n}\n",
                merged: "package p\n\nfunc Add(a, b int) int {\n\treturn a + b\n}\n\nfunc Main() int {\n\treturn 0\n}\n\nfunc Other() int {\n\treturn 1\n}\n",
                expect: None,
            },
        ]);
    }

    #[test]
    fn guards_against_unrelated_names_and_resolutions() {
        run(&[
            Case {
                // Base already calls a same-named method with another arity
                // (`d.get(k)` on a dict): the name is ambiguous.
                name: "python method name used elsewhere with another arity",
                lang: Language::Python,
                base: "class C:\n    def get(self, a):\n        return a\n\n\ndef main(c, d):\n    return d.get(1, 2)\n",
                ours: "class C:\n    def get(self, a, b, z):\n        return a\n\n\ndef main(c, d):\n    return d.get(1, 2)\n",
                theirs: "class C:\n    def get(self, a):\n        return a\n\n\ndef main(c, d):\n    return d.get(1, 2) + c.get(1)\n",
                merged: "class C:\n    def get(self, a, b, z):\n        return a\n\n\ndef main(c, d):\n    return d.get(1, 2) + c.get(1)\n",
                expect: None,
            },
            Case {
                name: "resolution kept the old signature",
                lang: Language::Python,
                base: "def g(a):\n    return a\n\n\ndef main():\n    return 0\n",
                ours: "def g(a, b):\n    return a\n\n\ndef main():\n    return 0\n",
                theirs: "def g(a):\n    return a\n\n\ndef main():\n    return g(1)\n",
                merged: "def g(a):\n    return a\n\n\ndef main():\n    return g(1)\n",
                expect: None,
            },
            Case {
                name: "ts overloads are skipped",
                lang: Language::TypeScript,
                base: "function g(a: number): number;\nfunction g(a: number, b?: number): number {\n  return a;\n}\n\nfunction main() {\n  return 0;\n}\n",
                ours: "function g(a: number, c: number): number;\nfunction g(a: number, b?: number): number {\n  return a;\n}\n\nfunction main() {\n  return 0;\n}\n",
                theirs: "function g(a: number): number;\nfunction g(a: number, b?: number): number {\n  return a;\n}\n\nfunction main() {\n  return g(1);\n}\n",
                merged: "function g(a: number, c: number): number;\nfunction g(a: number, b?: number): number {\n  return a;\n}\n\nfunction main() {\n  return g(1);\n}\n",
                expect: None,
            },
            Case {
                name: "js body reading `arguments`",
                lang: Language::JavaScript,
                base: "function g(a) {\n  return arguments.length;\n}\n\nfunction main() {\n  return 0;\n}\n",
                ours: "function g(a, b) {\n  return arguments.length;\n}\n\nfunction main() {\n  return 0;\n}\n",
                theirs: "function g(a) {\n  return arguments.length;\n}\n\nfunction main() {\n  return g(1);\n}\n",
                merged: "function g(a, b) {\n  return arguments.length;\n}\n\nfunction main() {\n  return g(1);\n}\n",
                expect: None,
            },
            Case {
                name: "merged text with conflict markers",
                lang: Language::Python,
                base: "def g(a):\n    return a\n\n\ndef main():\n    return 0\n",
                ours: "def g(a, b):\n    return a\n\n\ndef main():\n    return 0\n",
                theirs: "def g(a):\n    return a\n\n\ndef main():\n    return g(1)\n",
                merged: "def g(a, b):\n    return a\n\n\ndef main():\n<<<<<<< ours\n    return 0\n=======\n    return g(1)\n>>>>>>> theirs\n",
                expect: None,
            },
        ]);
    }

    /// A call to a parameter or local named like the changed function is not
    /// a call to it (`property_arity.rs` shrank to the TypeScript parameter),
    /// but a local that does not reach the call hides nothing.
    #[test]
    fn calls_to_a_shadowing_local_are_no_finding() {
        let (ts, js, py, go) = (
            Language::TypeScript,
            Language::JavaScript,
            Language::Python,
            Language::Go,
        );
        // Theirs adds a function that calls `f(1)` while ours gives `f` a
        // second parameter: (language, the added function, is `f` broken).
        let cases = [
            (ts, "function g(f: any) {\n  return f(1);\n}\n", false),
            (ts, "function g({ a: [f] }: any) {\n  return f(1);\n}\n", false),
            (ts, "function g({ f = 2 }: any) {\n  return f(1);\n}\n", false),
            (ts, "function g(...f: any) {\n  return f(1);\n}\n", false),
            (ts, "class A {\n  m(f?: any) {\n    return f(1);\n  }\n}\n", false),
            (js, "const g = f => f(1);\n", false),
            (js, "function g(f, x = f(1)) {}\n", false),
            (ts, "function g() {\n  const f = h();\n  return f(1);\n}\n", false),
            (ts, "function g() {\n  const { f } = h();\n  return () => f(1);\n}\n", false),
            (ts, "function g() {\n  if (x) {\n    var f = h();\n  }\n  f(1);\n}\n", false),
            (ts, "function g() {\n  try {} catch (f) {\n    f(1);\n  }\n}\n", false),
            (ts, "function g() {\n  for (const f of xs) f(1);\n}\n", false),
            (ts, "function g() {\n  for (let f = h(); ; ) f(1);\n}\n", false),
            (ts, "function g() {\n  switch (x) {\n    case 1:\n      let f = h();\n      f(1);\n  }\n}\n", false),
            (ts, "function g() {\n  {\n    const f = 1;\n  }\n  return f(1);\n}\n", true),
            (ts, "function g() {\n  if (x) {\n    let f = h();\n  }\n  f(1);\n}\n", true),
            (ts, "function g() {\n  for (const f of xs) {}\n  f(1);\n}\n", true),
            (ts, "function g() {\n  try {} catch (f) {}\n  f(1);\n}\n", true),
            (ts, "function g({ f: a, b = f(1) }: any) {}\n", true),
            (ts, "function g(cb: (f: number) => void) {\n  f(1);\n}\n", true),
            (ts, "function g() {\n  xs.map((f) => f);\n  f(1);\n}\n", true),
            (py, "def g(f):\n    return f(1)\n", false),
            (py, "def g(a, f: int = 2):\n    return f(1)\n", false),
            (py, "def g(*f):\n    return f(1)\n", false),
            (py, "g = lambda f: f(1)\n", false),
            (py, "def g():\n    f = h()\n    return f(1)\n", false),
            (py, "def g():\n    a, (b, f) = h()\n    return lambda: f(1)\n", false),
            (py, "def g():\n    for f in xs:\n        f(1)\n", false),
            (py, "def g():\n    with h() as f:\n        f(1)\n", false),
            (py, "def g():\n    try:\n        pass\n    except E as f:\n        f(1)\n", false),
            (py, "def g():\n    if (f := h()):\n        f(1)\n", false),
            (py, "def g():\n    [0 for x in xs if (f := x)]\n    f(1)\n", false),
            (py, "def g():\n    from m import h as f\n    f(1)\n", false),
            (py, "def g():\n    import m as f\n    f(1)\n", false),
            (py, "def g():\n    class f:\n        pass\n    f(1)\n", false),
            (py, "def g():\n    return [f(1) for f in xs]\n", false),
            (py, "def g():\n    global f\n    return lambda f: f(1)\n", false),
            (py, "def g():\n    return [f for f in f(1)]\n", true),
            (py, "def g():\n    a = [f for f in xs]\n    return f(1)\n", true),
            (py, "def g(f=f(1)):\n    pass\n", true),
            // Imported inside a function, it is still the changed `f`.
            (py, "def g():\n    from m import f\n    f(1)\n", true),
            (js, "function g() {\n  const { f } = require('./m');\n  f(1);\n}\n", true),
            (ts, "async function g() {\n  const { f } = await import('./m');\n  f(1);\n}\n", true),
            (ts, "async function g() {\n  const f = (await import('./m')).f;\n  f(1);\n}\n", true),
            (py, "def g():\n    from m import f as h\n    f(1)\n", true),
            (py, "def g():\n    global f\n    f = f(1)\n", true),
            (py, "def g():\n    f = 1\n\n    def h():\n        global f\n        return f(1)\n", true),
            (py, "class A:\n    f = 1\n\n    def m(self):\n        return f(1)\n", true),
            (go, "func g(f func(int)) {\n\tf(1)\n}\n", false),
            (go, "func g(f ...int) {\n\tf(1)\n}\n", false),
            (go, "func (f T) g() {\n\tf(1)\n}\n", false),
            (go, "func g() (f func(int)) {\n\tf(1)\n\treturn\n}\n", false),
            (go, "func g() {\n\ta, f := h()\n\tf(1)\n}\n", false),
            (go, "func g() {\n\tvar f = h()\n\tf(1)\n}\n", false),
            (go, "func g() {\n\tif f := h(); true {\n\t\tf(1)\n\t}\n}\n", false),
            (go, "func g() {\n\tfor _, f := range xs {\n\t\tf(1)\n\t}\n}\n", false),
            (go, "func g() {\n\tfor f := h(); ; {\n\t\tf(1)\n\t}\n}\n", false),
            (go, "func g() {\n\tswitch f := x.(type) {\n\tdefault:\n\t\tf(1)\n\t}\n}\n", false),
            (go, "func g() {\n\tselect {\n\tcase f := <-ch:\n\t\tf(1)\n\t}\n}\n", false),
            (go, "func g() {\n\tf := f(1)\n\tuse(f)\n}\n", true),
            (go, "func g() {\n\tvar f = f(1)\n\tuse(f)\n}\n", true),
            (go, "func g() {\n\tif x {\n\t\tf := 1\n\t\tuse(f)\n\t}\n\tf(1)\n}\n", true),
            (go, "func g() {\n\tif f := h(); f {\n\t}\n\tf(1)\n}\n", true),
            (go, "func g() {\n\tfor _, f := range f(1) {\n\t\tuse(f)\n\t}\n}\n", true),
            (go, "func g() {\n\tswitch x {\n\tcase 1:\n\t\tf := 1\n\t\tuse(f)\n\tcase 2:\n\t\tf(1)\n\t}\n}\n", true),
            (go, "func g(cb func(f int)) {\n\tf(1)\n}\n", true),
        ];
        for (lang, added, broken) in cases {
            let (old, new) = match lang {
                Language::Python => (
                    "def f(a):\n    return a\n\n\n",
                    "def f(a, b):\n    return a\n\n\n",
                ),
                Language::Go => (
                    "package p\n\nfunc f(a int) int {\n\treturn a\n}\n\n",
                    "package p\n\nfunc f(a, b int) int {\n\treturn a\n}\n\n",
                ),
                _ => (
                    "function f(a) {\n  return a;\n}\n\n",
                    "function f(a, b) {\n  return a;\n}\n\n",
                ),
            };
            let theirs = format!("{old}{added}");
            let merged = format!("{new}{added}");
            let tree = crate::parse::parse_with_tree(lang, &merged).unwrap().tree;
            assert!(!tree.root_node().has_error(), "{added}");
            let found = check(lang, old, new, &theirs, &merged)
                .iter()
                .filter(|f| f.kind == FindingKind::ArityMismatch)
                .count();
            assert_eq!(found, usize::from(broken), "{added}");
        }
    }

    /// No local hides the `F` of `pkg.F(..)`, and calls to a local don't
    /// make the name ambiguous.
    #[test]
    fn shadows_leave_other_calls_alone() {
        let lib = ["(a int)", "(a, b int)"].map(|p| format!("package util\n\nfunc F{p} {{}}\n"));
        let head = "package main\n\nimport \"example.com/m/util\"\n\n";
        let call = format!("{head}func g(F int) {{\n\tutil.F(1)\n}}\n");
        let files = [
            FileVersions {
                path: "util/util.go",
                base: &lib[0],
                ours: &lib[1],
                theirs: &lib[0],
                merged: &lib[1],
            },
            FileVersions {
                path: "main.go",
                base: head,
                ours: head,
                theirs: &call,
                merged: &call,
            },
        ];
        assert_eq!(arity_in(&files).len(), 1);

        // Base calls a local `f` with three arguments: the call theirs adds
        // to the real `f` is still found.
        let local = "function h(f) {\n  f(1, 2, 3);\n}\n";
        let [old, new] = ["(a)", "(a, b)"].map(|p| format!("function f{p} {{}}\n{local}"));
        let added = "function g() {\n  f(1);\n}\n";
        let found = check(
            Language::JavaScript,
            &old,
            &new,
            &format!("{old}{added}"),
            &format!("{new}{added}"),
        );
        let arity = |f: &&Finding| f.kind == FindingKind::ArityMismatch;
        assert_eq!(found.iter().filter(arity).count(), 1, "{found:#?}");
    }

    /// The "no finding" cases above rely on these signatures being read,
    /// not skipped as unknown.
    #[test]
    fn signatures_are_read() {
        // (language, source, callee, name, expected signature)
        let k = |min, max| Sig::Known { min, max };
        let cases: Vec<(Language, &str, Callee, &str, Sig)> = vec![
            (
                Language::TypeScript,
                "function g(a: number, b?: number) {}\n",
                Callee::Function,
                "g",
                k(1, Some(2)),
            ),
            (
                Language::TypeScript,
                "function g(a: number, b: number = 2) {}\n",
                Callee::Function,
                "g",
                k(1, Some(2)),
            ),
            (
                Language::TypeScript,
                "function g(this: T, a: number, ...m: number[]) {}\n",
                Callee::Function,
                "g",
                k(1, None),
            ),
            (
                Language::TypeScript,
                "class C {\n  run(a: number, b = 1) {}\n}\n",
                Callee::Method,
                "run",
                k(1, Some(2)),
            ),
            (
                Language::JavaScript,
                "function g(a, b = 1, ...rest) {}\n",
                Callee::Function,
                "g",
                k(1, None),
            ),
            (
                Language::JavaScript,
                "const g = x => x;\n",
                Callee::Function,
                "g",
                k(1, Some(1)),
            ),
            (
                Language::Python,
                "def g(a, b=1, c: int = 2):\n    pass\n",
                Callee::Function,
                "g",
                k(1, Some(3)),
            ),
            (
                Language::Python,
                "def g(a, *args, key, **kwargs):\n    pass\n",
                Callee::Function,
                "g",
                k(1, None),
            ),
            (
                Language::Python,
                "def g(a, *, strict: bool):\n    pass\n",
                Callee::Function,
                "g",
                k(1, Some(1)),
            ),
            (
                Language::Python,
                "class C:\n    def m(self, a):\n        pass\n",
                Callee::Method,
                "m",
                k(1, Some(1)),
            ),
            (
                Language::Python,
                "class C:\n    @staticmethod\n    def m(a):\n        pass\n",
                Callee::Method,
                "m",
                k(1, Some(1)),
            ),
            (
                Language::Python,
                "@wrap\ndef g(a):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\ndef deco(fn):\n    @wraps(fn)\n    def inner(a, b):\n        return fn(a, b)\n\n    return inner\n",
                Callee::Function,
                "inner",
                k(2, Some(2)),
            ),
            (
                Language::Python,
                "import functools\n\n\n@functools.lru_cache(maxsize=None)\ndef g(a):\n    pass\n",
                Callee::Function,
                "g",
                k(1, Some(1)),
            ),
            (
                Language::Python,
                "import functools as ft\n\n\n@ft.cache\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                k(1, Some(2)),
            ),
            (
                Language::Python,
                "from contextlib import contextmanager\n\n\n@contextmanager\ndef g(a):\n    yield a\n",
                Callee::Function,
                "g",
                k(1, Some(1)),
            ),
            (
                Language::Python,
                "import pytest\n\n\n@pytest.fixture\ndef db(tmp):\n    pass\n",
                Callee::Function,
                "db",
                k(1, Some(1)),
            ),
            (
                Language::Python,
                "import pytest as pt\n\n\n@pt.fixture(scope='module')\ndef db(tmp):\n    pass\n",
                Callee::Function,
                "db",
                k(1, Some(1)),
            ),
            (
                Language::Python,
                "import pytest\n\n\n@pytest.mark.parametrize('a', [1, 2])\n@pytest.mark.slow()\ndef test_x(a):\n    pass\n",
                Callee::Function,
                "test_x",
                k(1, Some(1)),
            ),
            (
                Language::Python,
                "from pytest import fixture\n\n\n@fixture()\ndef db(tmp):\n    pass\n",
                Callee::Function,
                "db",
                k(1, Some(1)),
            ),
            (
                Language::Python,
                "def deco(fn):\n    @wraps(fn)\n    def inner(a, b):\n        return fn(a, b)\n\n    return inner\n",
                Callee::Function,
                "inner",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from mylib import wraps\n\n\n@wraps(f)\ndef g(a):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "import functools\n\n\n@functools.wraps\ndef g(a):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "import functools\n\n\n@functools.partial(print, 1)\ndef g(a):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "@pytest.fixture\ndef db(tmp):\n    pass\n",
                Callee::Function,
                "db",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from . import fixture\n\n\n@fixture\ndef db(tmp):\n    pass\n",
                Callee::Function,
                "db",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "import pytest\n\n\n@pytest.mark.slow\n@pytest.fixture\ndef db(tmp):\n    pass\n",
                Callee::Function,
                "db",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "import pytest\nimport functools\n\n\n@pytest.fixture\n@functools.partial(print)\ndef db(tmp):\n    pass\n",
                Callee::Function,
                "db",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\ndef deco(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                k(1, Some(2)),
            ),
            (
                Language::Python,
                "import functools\n\n\ndef deco(fn):\n    \"\"\"Log calls.\"\"\"\n    # forward everything\n    @functools.wraps(fn)\n    def inner(*a, **kw):\n        return fn(*a, **kw)\n    return inner\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                k(1, Some(2)),
            ),
            (
                Language::Python,
                "import functools as ft\n\n\n@deco\n@ft.cache\ndef g(a, b=1):\n    pass\n\n\ndef deco(f):\n    @ft.wraps(f)\n    def w(*args, **kwargs):\n        return f(*args, **kwargs)\n    return w\n",
                Callee::Function,
                "g",
                k(1, Some(2)),
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\ndef deco(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(1, *args, **kwargs)\n\n    return w\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\ndef deco(fn):\n    @wraps(fn)\n    def w(x, *args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\ndef deco(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        print(1)\n        return fn(*args, **kwargs)\n\n    return w\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\ndef deco(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    w.calls = 0\n    return w\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\ndef deco(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*kwargs, **args)\n\n    return w\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\ndef deco(fn):\n        def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from mylib import wraps\n\n\ndef deco(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\ndef deco(fn, n=1):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\nasync def deco(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\ndef deco(fn):\n    @wraps(fn)\n    async def w(*args, **kwargs):\n        return await fn(*args, **kwargs)\n\n    return w\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\ndef deco(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return fn\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\ndef deco(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n\n\ndeco = other\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\ndef deco(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n\n\nfrom x import deco\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\ndef deco(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n\n\ndef deco(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\ndef deco(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n\n\n@deco(1)\ndef h():\n    pass\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\ndef deco(wraps):\n    @wraps(wraps)\n    def w(*args, **kwargs):\n        return wraps(*args, **kwargs)\n\n    return w\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\ndef deco(fn):\n    \"\"\"Doc.\"\"\"\n    @wraps(fn)\n    def fn(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return fn\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "from functools import wraps\n\n\n@functools.cache\ndef deco(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "class C:\n    @staticmethod\n    def deco(fn):\n        return fn\n\n\nfrom functools import wraps\n\n\ndef deco(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Python,
                "@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
            (
                Language::Go,
                "package p\n\nfunc S(a, b int, more ...int) int {\n\treturn a\n}\n",
                Callee::Function,
                "S",
                k(2, None),
            ),
            (
                Language::Go,
                "package p\n\nfunc (t T) Do(int, string) {}\n",
                Callee::Method,
                "Do",
                k(2, Some(2)),
            ),
            (
                // A wildcard import may rebind `deco`.
                Language::Python,
                "from functools import wraps\n\n\ndef deco(fn):\n    @wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n\n\nfrom helpers import *\n\n\n@deco\ndef g(a, b=1):\n    pass\n",
                Callee::Function,
                "g",
                Sig::Unknown,
            ),
        ];
        for (lang, src, callee, name, want) in cases {
            let parsed = crate::parse::parse_with_tree(lang, src).expect(src);
            let fam = family(lang).expect("supported");
            let got = collect(
                fam,
                &parsed.tree,
                src,
                true,
                &GoPackages {
                    dirs: HashMap::new(),
                    modules: &[],
                },
                PyScope::default(),
            )
            .expect(src);
            // Go functions are keyed by their package (`package p`).
            let package = if lang == Language::Go && callee == Callee::Function {
                "p"
            } else {
                ""
            };
            assert_eq!(got.defs.get(&(callee, package, name)), Some(&want), "{src}");
        }
    }

    #[test]
    fn rust_and_other_languages_yield_no_findings() {
        let base = "fn g(a: i32) -> i32 {\n    a\n}\n\nfn main() {}\n";
        let ours = "fn g(a: i32, b: i32) -> i32 {\n    a + b\n}\n\nfn main() {}\n";
        let theirs = "fn g(a: i32) -> i32 {\n    a\n}\n\nfn main() {\n    g(1);\n}\n";
        let merged = "fn g(a: i32, b: i32) -> i32 {\n    a + b\n}\n\nfn main() {\n    g(1);\n}\n";
        let findings = check_merge(&[FileVersions {
            path: "src/lib.rs",
            base,
            ours,
            theirs,
            merged,
        }]);
        assert!(
            findings
                .iter()
                .all(|f| f.kind != FindingKind::ArityMismatch),
            "{findings:#?}"
        );
    }

    #[test]
    fn calls_in_another_file_are_reported_there() {
        let lib_base = "export function greet(name: string) {\n  return name;\n}\n";
        let lib_new = "export function greet(name: string, greeting: string) {\n  return greeting + name;\n}\n";
        let app_base =
            "import { greet } from './lib';\n\nexport function main() {\n  return 0;\n}\n";
        let app_theirs =
            "import { greet } from './lib';\n\nexport function main() {\n  return greet('x');\n}\n";
        let findings = check_merge(&[
            FileVersions {
                path: "src/lib.ts",
                base: lib_base,
                ours: lib_new,
                theirs: lib_base,
                merged: lib_new,
            },
            FileVersions {
                path: "src/app.ts",
                base: app_base,
                ours: app_base,
                theirs: app_theirs,
                merged: app_theirs,
            },
        ]);
        let arity: Vec<&Finding> = findings
            .iter()
            .filter(|f| f.kind == FindingKind::ArityMismatch)
            .collect();
        assert_eq!(arity.len(), 1, "{findings:#?}");
        assert_eq!(arity[0].path.as_deref(), Some("src/app.ts"));
        assert_eq!(arity[0].side, Some(MergeSide::Ours));
        assert!(
            arity[0].message.contains("2 arguments") && arity[0].message.contains("1 argument"),
            "{}",
            arity[0].message
        );
    }

    /// The arity findings of a multi-file merge, as (path, symbol).
    fn arity_in(files: &[FileVersions]) -> Vec<(String, String)> {
        check_merge(files)
            .into_iter()
            .filter(|f| f.kind == FindingKind::ArityMismatch)
            .map(|f| (f.path.unwrap_or_default(), f.symbol))
            .collect()
    }

    /// `util/util.go` (package util) where ours adds a parameter to `F`.
    fn util_go<'a>(base: &'a str, ours: &'a str) -> FileVersions<'a> {
        FileVersions {
            path: "util/util.go",
            base,
            ours,
            theirs: base,
            merged: ours,
        }
    }

    const UTIL_BASE: &str = "package util\n\nfunc F(a int) int {\n\treturn a\n}\n";
    const UTIL_OURS: &str = "package util\n\nfunc F(a, b int) int {\n\treturn a + b\n}\n";

    /// `cmd/main.go` with `imports`, where theirs adds `call` to `Main`.
    fn main_go(imports: &str, call: &str) -> (String, String) {
        let base = format!("package main\n\n{imports}\n\nfunc Main() int {{\n\treturn 0\n}}\n");
        let theirs =
            format!("package main\n\n{imports}\n\nfunc Main() int {{\n\treturn {call}\n}}\n");
        (base, theirs)
    }

    /// A pass-through decorator, as `name` in its module.
    fn passthrough(name: &str) -> String {
        format!(
            "import functools\n\n\ndef {name}(fn):\n    @functools.wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n"
        )
    }

    /// Bead yonk-4ffl: a pass-through decorator imported from another Python
    /// module of the merge keeps the decorated function's signature, in each
    /// version resolved against that version of the module. Each case is a
    /// views module at `views` whose `header` imports the decorator used as
    /// `@deco`, where ours adds a parameter to the decorated `g` and theirs
    /// adds an old-arity call, plus the other modules of the merge (the same
    /// in every version unless the case says otherwise).
    #[test]
    fn python_decorator_imported_from_another_module() {
        let logged_src = passthrough("logged");
        let logged = logged_src.as_str();
        let deco_src = passthrough("deco");
        let not_passthrough = "import functools\n\n\ndef logged(fn):\n    @functools.wraps(fn)\n    def w(*args, **kwargs):\n        return fn(1, *args, **kwargs)\n\n    return w\n";
        let reexport = "from .impl import logged\n";
        struct C<'a> {
            name: &'a str,
            views: &'a str,
            header: &'a str,
            deco: &'a str,
            /// (path, base and ours, theirs and merged)
            modules: Vec<(&'a str, &'a str, &'a str)>,
            found: bool,
        }
        fn same<'a>(path: &'a str, src: &'a str) -> (&'a str, &'a str, &'a str) {
            (path, src, src)
        }
        let cases = vec![
            C {
                name: "relative import from the same package",
                views: "app/views.py",
                header: "from .deco import logged",
                deco: "@logged",
                modules: vec![same("app/deco.py", logged)],
                found: true,
            },
            C {
                name: "absolute import from the root",
                views: "app/views.py",
                header: "from app.deco import logged",
                deco: "@logged",
                modules: vec![same("app/deco.py", logged)],
                found: true,
            },
            C {
                name: "absolute import, src layout",
                views: "src/app/views.py",
                header: "from app.deco import logged",
                deco: "@logged",
                modules: vec![same("src/app/deco.py", logged)],
                found: true,
            },
            C {
                name: "imported under an alias",
                views: "app/views.py",
                header: "from app.deco import logged as log",
                deco: "@log",
                modules: vec![same("app/deco.py", logged)],
                found: true,
            },
            C {
                name: "from the package itself",
                views: "app/views.py",
                header: "from . import logged",
                deco: "@logged",
                modules: vec![same("app/__init__.py", logged)],
                found: true,
            },
            C {
                name: "two levels up, into a package's __init__",
                views: "app/web/views.py",
                header: "from ..util import logged",
                deco: "@logged",
                modules: vec![same("app/util/__init__.py", logged)],
                found: true,
            },
            C {
                name: "stacked with a library decorator",
                views: "app/views.py",
                header: "import functools\nfrom .deco import logged",
                deco: "@logged\n@functools.cache",
                modules: vec![same("app/deco.py", logged)],
                found: true,
            },
            C {
                name: "module outside the merge",
                views: "app/views.py",
                header: "from .deco import logged",
                deco: "@logged",
                modules: vec![],
                found: false,
            },
            C {
                name: "module of another directory",
                views: "app/views.py",
                header: "from .deco import logged",
                deco: "@logged",
                modules: vec![same("lib/deco.py", logged)],
                found: false,
            },
            C {
                name: "not a pass-through",
                views: "app/views.py",
                header: "from .deco import logged",
                deco: "@logged",
                modules: vec![same("app/deco.py", not_passthrough)],
                found: false,
            },
            C {
                name: "theirs makes it not a pass-through",
                views: "app/views.py",
                header: "from .deco import logged",
                deco: "@logged",
                modules: vec![("app/deco.py", logged, not_passthrough)],
                found: false,
            },
            C {
                name: "theirs deletes the module",
                views: "app/views.py",
                header: "from .deco import logged",
                deco: "@logged",
                modules: vec![("app/deco.py", logged, "")],
                found: false,
            },
            C {
                name: "a re-export is not followed",
                views: "app/views.py",
                header: "from .deco import logged",
                deco: "@logged",
                modules: vec![same("app/deco.py", reexport), same("app/impl.py", logged)],
                found: false,
            },
            C {
                name: "ambiguous: root and src",
                views: "app/views.py",
                header: "from app.deco import logged",
                deco: "@logged",
                modules: vec![same("app/deco.py", logged), same("src/app/deco.py", logged)],
                found: false,
            },
            C {
                name: "ambiguous: module and package",
                views: "app/views.py",
                header: "from .deco import logged",
                deco: "@logged",
                modules: vec![
                    same("app/deco.py", logged),
                    same("app/deco/__init__.py", logged),
                ],
                found: false,
            },
            C {
                name: "climbs above the root",
                views: "app/views.py",
                header: "from ...deco import logged",
                deco: "@logged",
                modules: vec![same("deco.py", logged)],
                found: false,
            },
            C {
                name: "a dotted decorator is not resolved",
                views: "app/views.py",
                header: "import app.deco",
                deco: "@app.deco.logged",
                modules: vec![same("app/deco.py", logged)],
                found: false,
            },
            C {
                name: "a module object, not the decorator",
                views: "app/views.py",
                header: "from app import deco",
                deco: "@deco",
                modules: vec![same("app/deco.py", &deco_src)],
                found: false,
            },
            C {
                name: "called decorator",
                views: "app/views.py",
                header: "from .deco import logged",
                deco: "@logged()",
                modules: vec![same("app/deco.py", logged)],
                found: false,
            },
            C {
                name: "the name is reassigned",
                views: "app/views.py",
                header: "from .deco import logged\n\nlogged = print",
                deco: "@logged",
                modules: vec![same("app/deco.py", logged)],
                found: false,
            },
            C {
                name: "imported twice",
                views: "app/views.py",
                header: "from .deco import logged\nfrom .other import logged",
                deco: "@logged",
                modules: vec![same("app/deco.py", logged), same("app/other.py", logged)],
                found: false,
            },
            C {
                name: "a wildcard import may rebind it",
                views: "app/views.py",
                header: "from .deco import logged\nfrom .helpers import *",
                deco: "@logged",
                modules: vec![same("app/deco.py", logged)],
                found: false,
            },
            C {
                name: "imported only inside a function",
                views: "app/views.py",
                header: "def setup():\n    from .deco import logged",
                deco: "@logged",
                modules: vec![same("app/deco.py", logged)],
                found: false,
            },
        ];
        for c in &cases {
            let base = format!(
                "{}\n\n\n{}\ndef g(a):\n    return a\n\n\ndef main():\n    return 0\n",
                c.header, c.deco
            );
            let ours = format!(
                "{}\n\n\n{}\ndef g(a, b):\n    return a + b\n\n\ndef main():\n    return 0\n",
                c.header, c.deco
            );
            let theirs = format!(
                "{}\n\n\n{}\ndef g(a):\n    return a\n\n\ndef main():\n    return g(1)\n",
                c.header, c.deco
            );
            let merged = format!(
                "{}\n\n\n{}\ndef g(a, b):\n    return a + b\n\n\ndef main():\n    return g(1)\n",
                c.header, c.deco
            );
            let mut files = vec![FileVersions {
                path: c.views,
                base: &base,
                ours: &ours,
                theirs: &theirs,
                merged: &merged,
            }];
            files.extend(c.modules.iter().map(|&(path, old, new)| FileVersions {
                path,
                base: old,
                ours: old,
                theirs: new,
                merged: new,
            }));
            let want = if c.found {
                vec![(c.views.to_string(), "g".to_string())]
            } else {
                vec![]
            };
            assert_eq!(arity_in(&files), want, "{}", c.name);

            // Bead yonk-hpd5: the modules the merge did not change, read
            // from the repository instead, resolve the same way.
            let (changed, unchanged): (Vec<_>, Vec<_>) =
                c.modules.iter().partition(|(_, old, new)| old != new);
            let mut files = files[..1].to_vec();
            files.extend(changed.iter().map(|&&(path, old, new)| FileVersions {
                path,
                base: old,
                ours: old,
                theirs: new,
                merged: new,
            }));
            let repo = FakeRepo {
                files: unchanged.iter().map(|&&(p, t, _)| (p, t)).collect(),
                asked: Default::default(),
            };
            let found: Vec<(String, String)> = super::super::check_merge_in(&files, &repo)
                .into_iter()
                .filter(|f| f.kind == FindingKind::ArityMismatch)
                .map(|f| (f.path.unwrap_or_default(), f.symbol))
                .collect();
            assert_eq!(found, want, "{} (from the repository)", c.name);
            assert!(repo.asked.borrow().len() <= 1, "{}: one read", c.name);
        }
    }

    /// Bead yonk-hpd5: a decorator module the merge holds is read from the
    /// merge, never from the repository, and the repository is asked only
    /// for the import's candidate modules.
    #[test]
    fn python_decorator_module_from_the_repository() {
        let logged = passthrough("logged");
        let not_passthrough = "def logged(fn):\n    return lambda *a: fn(1, *a)\n";
        let views = |sig: &str, call: &str| {
            format!(
                "from .deco import logged\n\n\n@logged\ndef g({sig}):\n    return 0\n\n\ndef main():\n    return {call}\n"
            )
        };
        let (base, ours, theirs, merged) = (
            views("a", "0"),
            views("a, b", "0"),
            views("a", "g(1)"),
            views("a, b", "g(1)"),
        );
        let main = FileVersions {
            path: "app/views.py",
            base: &base,
            ours: &ours,
            theirs: &theirs,
            merged: &merged,
        };
        let finds = |files: &[FileVersions], repo: &FakeRepo| {
            super::super::check_merge_in(files, repo)
                .iter()
                .any(|f| f.kind == FindingKind::ArityMismatch)
        };
        let repo = |text| FakeRepo {
            files: vec![("app/deco.py", text)],
            asked: Default::default(),
        };
        let logged = logged.as_str();
        // From the repository: found, after one read of both candidates.
        let r = repo(logged);
        assert!(finds(&[main], &r));
        assert_eq!(
            *r.asked.borrow(),
            [vec![
                "app/deco.py".to_string(),
                "app/deco/__init__.py".to_string()
            ]]
        );
        // The merge's own copy (here not a pass-through) wins.
        let deco = FileVersions {
            path: "app/deco.py",
            base: not_passthrough,
            ours: not_passthrough,
            theirs: not_passthrough,
            merged: not_passthrough,
        };
        let r = repo(logged);
        assert!(!finds(&[main, deco], &r));
        assert!(r.asked.borrow().concat().iter().all(|p| p != "app/deco.py"));
        // A repository copy that is not a pass-through: Unknown.
        assert!(!finds(&[main], &repo(not_passthrough)));
        // Without a repository: as before, Unknown.
        assert!(!super::super::check_merge(&[main])
            .iter()
            .any(|f| f.kind == FindingKind::ArityMismatch));
    }

    /// Bead yonk-0v7a: `pkg.F(..)` through an import of a package of the
    /// merge is a call of that package's `F`.
    #[test]
    fn go_package_qualified_calls_reach_the_package_function() {
        for (imports, call) in [
            ("import \"example.com/m/util\"", "util.F(1)"),
            (
                "import (\n\t\"fmt\"\n\tu \"example.com/m/util\"\n)",
                "u.F(1)",
            ),
            // Two stale calls in one statement.
            ("import \"example.com/m/util\"", "util.F(1) + util.F(2)"),
        ] {
            let (base, theirs) = main_go(imports, call);
            let found = arity_in(&[
                util_go(UTIL_BASE, UTIL_OURS),
                FileVersions {
                    path: "cmd/main.go",
                    base: &base,
                    ours: &base,
                    theirs: &theirs,
                    merged: &theirs,
                },
            ]);
            assert_eq!(
                found,
                [("cmd/main.go".to_owned(), "F".to_owned())],
                "{imports} / {call}"
            );
        }
        // The call already fits the new signature: nothing to report.
        let (base, theirs) = main_go("import \"example.com/m/util\"", "util.F(1, 2)");
        let found = arity_in(&[
            util_go(UTIL_BASE, UTIL_OURS),
            FileVersions {
                path: "cmd/main.go",
                base: &base,
                ours: &base,
                theirs: &theirs,
                merged: &theirs,
            },
        ]);
        assert!(found.is_empty(), "{found:?}");
    }

    /// A call through an import that names no package of the merge, or
    /// another package with a function of the same name, is never matched.
    #[test]
    fn go_calls_into_other_packages_are_not_matched() {
        // `F` of package other (dir other/) keeps one parameter.
        let other = "package other\n\nfunc F(a int) int {\n\treturn a\n}\n";
        // A type of the merge whose method `F` ours changed: a call through
        // an external import `lib.F(1)` is no method call.
        let t_base =
            "package util\n\ntype T struct{}\n\nfunc (t T) F(a int) int {\n\treturn a\n}\n";
        let t_ours =
            "package util\n\ntype T struct{}\n\nfunc (t T) F(a, b int) int {\n\treturn a\n}\n";
        for (lib, imports, call) in [
            (
                util_go(UTIL_BASE, UTIL_OURS),
                "import \"example.com/m/other\"",
                "other.F(1)",
            ),
            (
                util_go(UTIL_BASE, UTIL_OURS),
                "import \"example.com/x/lib\"",
                "lib.F(1)",
            ),
            (
                util_go(t_base, t_ours),
                "import \"example.com/x/lib\"",
                "lib.F(1)",
            ),
        ] {
            let (base, theirs) = main_go(imports, call);
            let found = arity_in(&[
                lib,
                FileVersions {
                    path: "other/other.go",
                    base: other,
                    ours: other,
                    theirs: other,
                    merged: other,
                },
                FileVersions {
                    path: "cmd/main.go",
                    base: &base,
                    ours: &base,
                    theirs: &theirs,
                    merged: &theirs,
                },
            ]);
            assert!(found.is_empty(), "{imports} / {call}: {found:?}");
        }
    }

    /// A bare `F(..)` reaches its own package's `F`: another package's `F`,
    /// unchanged, no longer hides the stale call.
    #[test]
    fn go_bare_calls_stay_in_their_package() {
        let other = "package other\n\nfunc F(a int) int {\n\treturn a\n}\n\nfunc G() int {\n\treturn F(1)\n}\n";
        let use_base = "package util\n\nfunc Use() int {\n\treturn 0\n}\n";
        let use_theirs = "package util\n\nfunc Use() int {\n\treturn F(1)\n}\n";
        let found = arity_in(&[
            util_go(UTIL_BASE, UTIL_OURS),
            FileVersions {
                path: "util/use.go",
                base: use_base,
                ours: use_base,
                theirs: use_theirs,
                merged: use_theirs,
            },
            FileVersions {
                path: "other/other.go",
                base: other,
                ours: other,
                theirs: other,
                merged: other,
            },
        ]);
        assert_eq!(found, [("util/use.go".to_owned(), "F".to_owned())]);
    }

    #[test]
    fn go_import_names() {
        for (path, want) in [
            ("fmt", Some("fmt")),
            ("example.com/m/util", Some("util")),
            ("example.com/mod/v2", Some("mod")),
            ("example.com/m/v", Some("v")),
            ("", None),
        ] {
            assert_eq!(go_import_name(path), want, "{path}");
        }
        let packages: Packages = HashMap::from([
            ("internal/util", Some("util")),
            ("pkg/a", None),
            ("x", Some("x")),
        ]);
        for (path, want) in [
            ("example.com/m/internal/util", Some("util")),
            ("example.com/m/notinternal/util", None),
            ("example.com/m/pkg/a", None),
            ("x", Some("x")),
            ("example.com/m/xx", None),
        ] {
            let packages = GoPackages {
                dirs: packages.clone(),
                modules: &[],
            };
            assert_eq!(go_import_target(path, &packages), want, "{path}");
        }
    }

    /// Bead yonk-pb2m: with the module's `go.mod` in the merge, an import
    /// path resolves exactly. An external package whose path happens to end
    /// in a directory of the merge (`github.com/other/util`) is no longer
    /// taken for it, and an import of the module's own package still is.
    #[test]
    fn go_mod_resolves_import_paths_exactly() {
        let go_mod = FileVersions {
            path: "go.mod",
            base: "module example.com/m\n\ngo 1.22\n",
            ours: "module example.com/m\n\ngo 1.22\n",
            theirs: "module example.com/m\n\ngo 1.23\n",
            merged: "module example.com/m\n\ngo 1.23\n",
        };
        // (import, call, finding with go.mod, finding without)
        for (imports, call, with, without) in [
            ("import \"example.com/m/util\"", "util.F(1)", true, true),
            ("import \"github.com/other/util\"", "util.F(1)", false, true),
            ("import \"example.com/mm/util\"", "util.F(1)", false, true),
        ] {
            let (base, theirs) = main_go(imports, call);
            let main = FileVersions {
                path: "cmd/main.go",
                base: &base,
                ours: &base,
                theirs: &theirs,
                merged: &theirs,
            };
            let util = util_go(UTIL_BASE, UTIL_OURS);
            let found = arity_in(&[go_mod, util, main]);
            assert_eq!(!found.is_empty(), with, "{imports}: {found:?}");
            let found = arity_in(&[util, main]);
            assert_eq!(
                !found.is_empty(),
                without,
                "{imports} (no go.mod): {found:?}"
            );
        }
    }

    /// A repository whose unchanged files are `files`; it records the paths
    /// asked for.
    struct FakeRepo<'a> {
        files: Vec<(&'a str, &'a str)>,
        asked: std::cell::RefCell<Vec<Vec<String>>>,
    }

    impl super::super::RepoFiles for FakeRepo<'_> {
        fn read(&self, paths: &[String]) -> Vec<Option<String>> {
            self.asked.borrow_mut().push(paths.to_vec());
            paths
                .iter()
                .map(|p| {
                    self.files
                        .iter()
                        .find(|(q, _)| q == p)
                        .map(|(_, t)| t.to_string())
                })
                .collect()
        }
    }

    /// Bead yonk-x9h4: a `go.mod` the merge did not change, read from the
    /// repository, resolves import paths exactly too, a nested module's
    /// longest prefix wins, and a `go.mod` of the merge is never replaced
    /// by the repository's copy.
    #[test]
    fn unchanged_go_mod_from_the_repository() {
        let arity_with = |files: &[FileVersions], repo: &FakeRepo| -> Vec<String> {
            super::super::check_merge_in(files, repo)
                .into_iter()
                .filter(|f| f.kind == FindingKind::ArityMismatch)
                .map(|f| f.path.unwrap_or_default())
                .collect()
        };
        const ROOT: (&str, &str) = ("go.mod", "module example.com/m\n\ngo 1.22\n");
        // (repository go.mod files, import, finding)
        type Files = &'static [(&'static str, &'static str)];
        let cases: &[(Files, &str, bool)] = &[
            (&[ROOT], "import \"example.com/m/util\"", true),
            (&[ROOT], "import \"github.com/other/util\"", false),
            (&[ROOT], "import \"example.com/mm/util\"", false),
            // No go.mod anywhere: the suffix rule, as before.
            (&[], "import \"github.com/other/util\"", true),
            // A go.mod in `cmd/` (the importer's own module) and one at the
            // ROOT: `util` is in the ROOT module.
            (
                &[ROOT, ("cmd/go.mod", "module example.com/tool\n")],
                "import \"example.com/m/util\"",
                true,
            ),
            (
                &[ROOT, ("cmd/go.mod", "module example.com/tool\n")],
                "import \"github.com/other/util\"",
                false,
            ),
            // A go.mod without a module line names no module.
            (
                &[("go.mod", "go 1.22\n")],
                "import \"github.com/other/util\"",
                true,
            ),
        ];
        for (repo_files, imports, want) in cases {
            let (base, theirs) = main_go(imports, "util.F(1)");
            let main = FileVersions {
                path: "cmd/main.go",
                base: &base,
                ours: &base,
                theirs: &theirs,
                merged: &theirs,
            };
            let util = util_go(UTIL_BASE, UTIL_OURS);
            let repo = FakeRepo {
                files: repo_files.to_vec(),
                asked: Default::default(),
            };
            let found = arity_with(&[util, main], &repo);
            assert_eq!(
                !found.is_empty(),
                *want,
                "{repo_files:?} {imports}: {found:?}"
            );
            // One read, of the go.mod paths at and above each Go file.
            let mut asked = repo.asked.borrow().concat();
            asked.sort();
            assert_eq!(asked, ["cmd/go.mod", "go.mod", "util/go.mod"]);
        }

        // The merge's own go.mod wins over the repository's: theirs moved
        // the module, so the old path no longer names `util`.
        let (base, theirs) = main_go("import \"example.com/m/util\"", "util.F(1)");
        let main = FileVersions {
            path: "cmd/main.go",
            base: &base,
            ours: &base,
            theirs: &theirs,
            merged: &theirs,
        };
        let moved = "module example.com/moved\n";
        let go_mod = FileVersions {
            path: "go.mod",
            base: moved,
            ours: moved,
            theirs: moved,
            merged: moved,
        };
        let repo = FakeRepo {
            files: vec![ROOT],
            asked: Default::default(),
        };
        let util = util_go(UTIL_BASE, UTIL_OURS);
        assert!(arity_with(&[go_mod, util, main], &repo).is_empty());
        assert!(!repo.asked.borrow().concat().contains(&"go.mod".to_string()));

        // No Go file: the repository is not read at all.
        let py = FileVersions {
            path: "a.py",
            base: "x = 1\n",
            ours: "x = 2\n",
            theirs: "x = 1\n",
            merged: "x = 2\n",
        };
        let repo = FakeRepo {
            files: vec![ROOT],
            asked: Default::default(),
        };
        assert!(arity_with(&[py], &repo).is_empty());
        assert!(repo.asked.borrow().is_empty());
    }

    #[test]
    fn go_mod_module_lines() {
        for (text, want) in [
            ("module example.com/m\n", Some("example.com/m")),
            (
                "// c\nmodule \"example.com/m\" // here\n",
                Some("example.com/m"),
            ),
            (
                "go 1.22\nmodule\texample.com/m/v2\n",
                Some("example.com/m/v2"),
            ),
            ("modules x\n", None),
            ("module\n", None),
            ("", None),
        ] {
            assert_eq!(go_mod_module(text), want, "{text:?}");
        }
    }

    #[test]
    fn go_import_targets_with_modules() {
        let dirs: Packages = HashMap::from([
            ("", Some("m")),
            ("internal/util", Some("util")),
            ("tools", Some("tools")),
            ("tools/gen", Some("gen")),
            ("pkg/a", None),
        ]);
        // Module `example.com/m` at the root, and a nested module in tools/.
        let modules = [("", "example.com/m"), ("tools", "example.com/m/tools")];
        let packages = GoPackages {
            dirs,
            modules: &modules,
        };
        for (path, want) in [
            ("example.com/m", Some("m")),
            ("example.com/m/internal/util", Some("util")),
            ("example.com/m/tools", Some("tools")),
            ("example.com/m/tools/gen", Some("gen")),
            // A directory that is no package of the merge, or whose files
            // disagree on the package name.
            ("example.com/m/util", None),
            ("example.com/m/pkg/a", None),
            // Outside every module: never a package of the merge.
            ("example.com/other/internal/util", None),
            ("internal/util", None),
            ("example.com/mx", None),
        ] {
            assert_eq!(go_import_target(path, &packages), want, "{path}");
        }
    }

    /// The first node of `kind` in `src`, parsed as `lang`, handed to `f`.
    fn with_first<R>(lang: Language, src: &str, kind: &str, f: impl FnOnce(Node) -> R) -> R {
        let parsed = crate::parse::parse_with_tree(lang, src).expect("parses");
        let mut stack = vec![parsed.tree.root_node()];
        while let Some(n) = stack.pop() {
            if n.kind() == kind {
                return f(n);
            }
            let mut c = n.walk();
            let children: Vec<Node> = n.children(&mut c).collect();
            stack.extend(children.into_iter().rev());
        }
        panic!("no {kind} in {src:?}");
    }

    /// The shared parameter readers: every parameter (comments dropped)
    /// with its role, Go names one per entry, and the arity derived from
    /// them.
    #[test]
    fn param_lists_classify_every_parameter() {
        use ParamRole::*;
        let k = |min, max| Sig::Known { min, max };
        // (language, source, list kind, roles, Go names, arity)
        type Case<'a> = (
            Language,
            &'a str,
            &'a str,
            Vec<ParamRole>,
            Vec<&'a str>,
            Sig,
        );
        let cases: Vec<Case> = vec![
            (
                Language::TypeScript,
                "function f(this: T, a: number, /* c */ b?: string, c = 1, ...r: number[]) {}\n",
                "formal_parameters",
                vec![NotArgument, Required, Optional, Optional, Variadic],
                vec![],
                k(1, None),
            ),
            (
                Language::JavaScript,
                "function f({a}, [b], c) {}\n",
                "formal_parameters",
                vec![Required, Required, Required],
                vec![],
                k(3, Some(3)),
            ),
            (
                Language::TypeScript,
                "function f(...r: number[], a: number) {}\n",
                "formal_parameters",
                vec![Variadic, Required],
                vec![],
                Sig::Unknown,
            ),
            (
                Language::Python,
                "def f(a, b: int, /, c=1, *args, d, e: int = 2, **kw):\n    pass\n",
                "parameters",
                vec![
                    Required,
                    Required,
                    Separator,
                    Optional,
                    Variadic,
                    KeywordOnly,
                    KeywordOnly,
                    KeywordSplat,
                ],
                vec![],
                k(2, None),
            ),
            (
                Language::Python,
                "def f(a, *, b, **kw: int):\n    pass\n",
                "parameters",
                vec![Required, Separator, KeywordOnly, KeywordSplat],
                vec![],
                k(1, Some(1)),
            ),
            (
                Language::Go,
                "package p\n\nfunc f(a, b int, c string, xs ...int) {}\n",
                "parameter_list",
                vec![Required, Required, Required, Variadic],
                vec!["a", "b", "c"],
                k(3, None),
            ),
            (
                Language::Go,
                "package p\n\nfunc f(int, string) {}\n",
                "parameter_list",
                vec![Required, Required],
                vec![],
                k(2, Some(2)),
            ),
        ];
        for (lang, src, kind, roles, names, sig) in cases {
            with_first(lang, src, kind, |list| {
                let params = match lang {
                    Language::Python => py_param_list(list),
                    Language::Go => go_param_list(list),
                    _ => js_param_list(list, src),
                };
                let got: Vec<ParamRole> = params.iter().map(|p| p.role).collect();
                assert_eq!(got, roles, "{src}");
                let got: Vec<&str> = params
                    .iter()
                    .filter_map(|p| p.name.and_then(|n| text(n, src)))
                    .collect();
                assert_eq!(got, names, "{src}");
                assert_eq!(sig_of(&params), sig, "{src}");
            });
        }
        // A bound Python method drops `self`, from the same list.
        with_first(
            Language::Python,
            "def m(self, a, b=1):\n    pass\n",
            "parameters",
            |l| {
                assert_eq!(py_params(l, true), k(1, Some(2)));
            },
        );
        with_first(
            Language::Python,
            "def m(*args):\n    pass\n",
            "parameters",
            |l| {
                assert_eq!(py_params(l, true), k(0, None));
            },
        );
        with_first(
            Language::Python,
            "def m():\n    pass\n",
            "parameters",
            |l| {
                assert_eq!(py_params(l, true), Sig::Unknown);
            },
        );
    }
}
