//! Check 4, [`FindingKind::ArityMismatch`]: one side added or removed a
//! parameter of a function, the other side added calls with the old number
//! of arguments, and the merge kept them. Git merges this cleanly, and so
//! does an entity merge (the call and the definition are different
//! entities), but the result fails to compile (TypeScript, Go, Java, Rust)
//! or raises a `TypeError` (Python).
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
//! merged result; exactly one side changed it (for Python functions that
//! both changed, see below), and the merged result kept that side's version;
//! every call to the name in base and in the unchanged side fits the old
//! signature, and every call in the changing side fits the new one; and the
//! merged file has more calls that fit the old signature but not the new one
//! than the changing side had.
//!
//! Only TypeScript, JavaScript, Python, Go, Java and Rust are checked; other
//! languages yield no findings. Definitions and calls in files outside the
//! merge are invisible. A Go function is keyed by its package, which is a
//! directory and a `package` name: `cmd/a` and `cmd/b` may both be `package
//! main`, and `util` may hold `package util_test` too. A bare call `F(..)`
//! reaches the `F` of its own file's package, and a call `pkg.F(..)`
//! through an import reaches the `F` of the package of the merge whose
//! directory ends that import path (`example.com/m/internal/util` names
//! `internal/util`); a call through an import of a package outside the
//! merge is not matched to anything, not even to methods named `F`. Nor is
//! one whose package name a local hides (`func h(pkg T) { pkg.F(1) }`).
//!
//! # Go results
//!
//! Go has no way to take only some of a function's results, so the number of
//! results is checked like the number of parameters, as a signature of its
//! own ([`Callee::Results`]), against the number of values that the use of a
//! call takes. Two uses are judged: a call that is the whole right side of
//! `a, b := f()`, `a = f()` or `var a = f()` takes one per variable (`_` is
//! one), and an operand of a binary or unary expression (`f() + 1`, `!f()`,
//! `<-f()`, also in parentheses) takes exactly one. A call statement, and a
//! call that may pass every result on (`return f()`, `g(f())`), fit any number.
//!
//! The results of a method are checked the same way ([`Callee::MethodResults`]),
//! for `x := k.Get()` and `k.Get() + 1` where the type of `k` is certain, as
//! other types may have a `Get` too. The function around the call must bind
//! `k` once, by its receiver, a parameter or a `var` with the type `K`, `*K`,
//! `a.K` or `*a.K`, or by a declaration with the value `K{..}` or `&K{..}`
//! ([`go_receiver_type`]). `K` must be declared once in its package, in a file
//! of the merge, and be neither an alias nor generic. The finding names the
//! lines of the calls.
//!
//! Still missed: a call whose results no longer suit the `return` or the call
//! that takes them all (`return f()`, `g(f())`), one value among several
//! (`g(f(), 1)`, `a, b := f(), 1`), `a += f()`, `f()++`, `range f()`,
//! `if f()`, `f().x` and `xs[f()]`; the methods of interfaces and generic
//! types, promoted methods, package-level variables, fields (`s.k.Get()`),
//! chained calls (`mk().Get()`), a variable bound twice in the function or
//! from a call (`k := mk()`), and types whose declaration is outside the merge.
//!
//! # Java
//!
//! Java overloads by argument count, so a name of a type has a set of
//! accepted counts ([`JavaCounts`]), a varargs parameter accepting every
//! count from its position on, and a call breaks only if no overload of the
//! merged type takes its count. Methods and constructors belong to their
//! type (by file and path, `Outer.Inner`), and a call is matched to a type,
//! not just a name:
//!
//! - `k(..)` to the innermost type around it that has a `k`, `this.k(..)` to
//!   the innermost type, `X.k(..)` to the type `X` unless the file has a
//!   variable `X`. Methods inherited from types of the merge are followed. A
//!   type with a supertype outside the merge may inherit an overload, so
//!   such calls on it are skipped; so are calls inside an anonymous class,
//!   methods `Object` or every enum has, and a method that a type and its
//!   supertype both declare.
//! - `x.k(..)` and `this.x.k(..)` to the written type of `x`: a parameter
//!   (also of a lambda), a local, a `for` variable, a resource, a record
//!   component or a field, declared in the innermost type around the call
//!   ([`JavaFile::variable`]). As that type and those around it may inherit a
//!   nested type of the same name, all their supertypes must be in the merge
//!   ([`JavaVersion::inherits_no_type`]). The finding names the lines of the
//!   calls.
//! - `new K(..)`, `this(..)` and enum constants to the constructors of the
//!   type: the declared ones, a record's components, or the implicit one
//!   without parameters. They are unknown when a Lombok annotation adds some.
//!   `super(..)` and `o.super(..)` go to those of the direct superclass, if
//!   it is in the merge.
//! - A simple type name is the one type of that name in the file, if in
//!   scope there, else the one a single-type import names, else the one of
//!   the file's own package. Types of a file without a `package` are matched
//!   only within that file. A type parameter of that name hides it, and two
//!   declarations of it in the file make it ambiguous. A nested type that a
//!   class inherits from outside the merge is not seen.
//!
//! Not followed: calls on a variable whose type is not written or not a plain
//! name (`var`, an untyped lambda parameter, an enum constant, an array), on
//! a pattern or `catch` variable or any variable that shares its name with a
//! pattern variable of the file, on one inherited or declared outside the
//! innermost type, and in or on a type with a supertype outside the merge
//! (the JDK included); chained receivers (`a.b.k(1)`, `f().k(1)`,
//! `new K().k(1)`), `super.k(..)`, `o.new K(..)`, qualified type names
//! (`a.K`), method references, and the implicit `super()` of a constructor or
//! class that writes none. A syntax error in any Java file of the merge turns
//! the Java check off.
//!
//! # Rust
//!
//! Rust has no defaults and no overloads, so a function takes one exact
//! count ([`RustSig`]). A call is matched to a function of its module, type
//! or trait, not just a name, across all Rust files of the merge:
//!
//! - `k(..)` to the free function `k` of the module around it, or to the one
//!   a `use` of that module names (`use crate::m::k`, `use super::*`), also
//!   through a re-export.
//! - `m::k(..)`, `crate::m::k(..)`, `self::k(..)` and `super::k(..)` to the
//!   `k` of that module, where `m` is found like a function.
//! - `T::k(..)`, `m::T::k(..)` and `Self::k(..)` to the `k` of an `impl` of
//!   the type `T`, or of the trait `T`, where `T` is declared once in its
//!   module. `self` is an argument of such a call.
//! - `k(..)` and `m::k(..)` also to the tuple struct `k`, `Self(..)` to that
//!   of the `impl` around it, and `T::V(..)`, `m::T::V(..)` and `Self::V(..)`
//!   to the tuple variant `V` of the enum `T`: each field is a parameter.
//! - `x.k(..)` to the `k` of the type of `x`, for `self` and for a variable
//!   that the function binds once, by a parameter or a `let` with the type
//!   `T`, `&T` or `&mut T`, or by `let x = T { .. }` or `let x = T::f(..)`
//!   where `f` returns `Self`.
//!
//! A file is the module its path below `src/` tells ([`rust_place`]), if the
//! file of the parent module plainly declares it (`mod m;`) or is not in the
//! merge. Any other file is a module tree of its own, in which `crate::` is
//! known only for a crate root, such as `tests/x.rs`.
//!
//! A function is unknown when it is defined twice (as under two `#[cfg]`s),
//! is variadic, or it, its `impl`, trait or module has an attribute that is
//! not in [`RUST_KEEPS_SIGNATURE`]: a macro may rewrite it. So is a tuple
//! struct or variant, for the attributes of the struct or enum, and when a
//! field is under a `#[cfg]` or `#[cfg_attr]`. A call is skipped when
//! an argument has an attribute, or when the function around it binds,
//! declares or imports the name (see [`rust_bindings`]).
//!
//! Not followed: calls in the arguments of a macro (they have no syntax
//! tree), names a `use` renames (`as`), imports by any glob but `super::*` or
//! by a `use` in a function body, modules with a `#[path]`, names of other
//! crates (`::m::k(..)`, also those of the same workspace), `<T>::k(..)`,
//! any other receiver (`self.x.k(..)`, or an `x` whose type is written as a
//! path, `x: m::T`), a method a type takes from a trait's default, a
//! variant called by an imported name (`use T::*; V(1)`), patterns
//! (`V(a) =>`), functions declared in a function body, and modules that files
//! of `tests/` share. A file with a syntax error in any version is left out.
//!
//! # Python base constructors
//!
//! `super().__init__(..)`, and `Base.__init__(self, ..)` with the one base
//! the class names, written in the `__init__` of a top-level class, run the
//! first `__init__` up the chain of bases ([`PyBases::target`]). They are
//! matched to that class (by file and name), not just to a name, so the base
//! may be in the same file or imported by name from another one of the merge.
//!
//! The whole chain must be plain, up to a class without a base, `object`,
//! `Exception` or `abc.ABC`: one base per class, no metaclass, decorator,
//! type parameter, `__new__` or `__init_subclass__`, and nothing that may
//! rebind a class or its `__init__`, in their files or, in the merge, any
//! other. A signature with `*args` or `**kwargs` is unknown. Not judged: a call with a keyword or splat argument, one in a
//! `try` or `with` (the `TypeError` may be caught), and one in a class that a
//! class of the merge with several bases descends from, as `super()` may
//! then reach another class.
//!
//! Each version of a file with such a call, or with a class of a chain, is
//! read once ([`py_module_facts`]) and each class resolved once, so the cost
//! is linear in the size of the files.
//!
//! # Python required parameters
//!
//! When both sides changed the parameters of a top-level Python function,
//! neither signature is the merged one. [`python_required_mismatches`] then
//! looks for a required parameter only one side added, and for calls the
//! other side added that would fit the merged parameters without it, but
//! don't fit them with it. Keyword arguments and keyword-only parameters
//! count here. The four parameter lists must be known, without `*args` or
//! `**kwargs`, and every call in base, ours and theirs must fit its own
//! version. A call counts in the function's own file, or in one that imports
//! it by `from M import name`, if the name can mean nothing else there
//! ([`py_calls_to`]). Not judged: a call with `*` or `**`, one in a `try` or
//! `with`, methods, constructors, and calls through a module (`m.f(..)`).
//!
//! # Python calls through a module
//!
//! `a.run(1)` after `import a`, or `m.run(1)` after `import a as m`, is
//! matched to the top-level `run` of that module's file, not just to a name
//! ([`python_module_mismatches`]). Exactly one side changed the parameters,
//! and the merge has them as that side wrote them. Reported are the merged
//! calls whose number of arguments fits the old ones and not the new ones,
//! with their lines. It reports nothing when in doubt:
//!
//! - `run` has a decorator, `*args` or `**kwargs`, or may be something else
//!   in its own file ([`py_calls_to`]), or a file of the merge assigns to
//!   `x.run` or mentions both `run` and `setattr`;
//! - the import is not a single statement of the module itself, or `a` may be
//!   another file of the merge or a module of the standard library
//!   ([`PY_STDLIB`]);
//! - the calling file uses `a` as anything but `a.x`, as a parameter, a local
//!   or a second binding does, has a star import, or mentions `TypeError` or
//!   what may replace `a.run` ([`PY_REPLACES`], `patch`);
//! - the call is in a `try` or `with`, or has a `*` or `**` argument;
//! - a call through the module in base, ours or theirs did not fit its own
//!   version, or a file that the merge changed on the side with the new
//!   parameters had such a call of `run` by name, or an unclear one: the call
//!   may only have moved, already broken.
//!
//! Still missed: `import pkg.a`, `from pkg import a`, an import in a function
//! or `try`, decorated functions, keyword-only parameters, classes and
//! methods, `f = a.run`, and functions whose parameters both sides changed.
//! Calls with keyword arguments belong to `kwargs_python`.
//!
//! # Cost
//!
//! Base, ours and theirs are walked once each, on the trees the checks
//! already hold, collecting definitions and calls. The merged tree is only
//! walked when some signature changed on exactly one side, and a tree is
//! walked again for locals and imports only when it calls a function or class
//! whose signature did, or defines such a class, or assigns or uses as an
//! operand the results of a Go method of a name whose results did.
//! Calls through a Python module are looked for only when a function no longer
//! takes some count it took, in the merged files that name it, and in the other
//! versions only if such a call is found.

use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, LazyTree, MergeSide, BASE, MERGED, OURS,
    THEIRS,
};
use crate::Language;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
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
enum Callee<'a> {
    Function,
    Method,
    New,
    /// Go: the results a function returns, against the variables a call is
    /// assigned to, or the one value an operand is. Its [`Sig`] counts
    /// results, not arguments.
    Results,
    /// Go: [`Callee::Results`] for a method of the type of this name, which
    /// the package of the [`Key`] declares.
    MethodResults(&'a str),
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

    /// The count for a message, in `noun`s (`"argument"` or `"result"`).
    fn describe(self, noun: &str) -> String {
        match self {
            Sig::Known { min, max: None } => format!("at least {min} {noun}{}", plural(min)),
            Sig::Known { min, max: Some(m) } if m == min => {
                format!("{min} {noun}{}", plural(min))
            }
            Sig::Known { min, max: Some(m) } => format!("{min} to {m} {noun}s"),
            Sig::Unknown => format!("an unknown number of {noun}s"),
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

/// A Go package: neither its name nor its directory alone tells it from the
/// others. Two directories may hold packages of one name (`main`), and one
/// directory a package and its external tests (`util` and `util_test`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Package<'a> {
    /// The name in the `package` clause.
    name: &'a str,
    /// The directory of its files (see [`go_dir`]).
    dir: &'a str,
}

/// How a definition is called, the package it is called in or through
/// (Go functions and [`Callee::MethodResults`] only: directory and `package`
/// name; the default, empty one otherwise), and its name.
type Key<'a> = (Callee<'a>, Package<'a>, &'a str);

/// What one version of one file defines and calls.
#[derive(Debug, Default)]
struct Collected<'a> {
    defs: HashMap<Key<'a>, Sig>,
    /// Calls with a plain argument count: the callee, that count, and the
    /// start byte of the callee's name.
    calls: Vec<(Key<'a>, usize, usize)>,
    /// The top-level classes whose constructor has a known signature.
    classes: HashSet<&'a str>,
    /// Go: how often the package level declares each type. An alias or a
    /// generic type counts twice, so 1 is one plain type.
    go_types: HashMap<(Package<'a>, &'a str), usize>,
    /// Go: calls `x.f(..)` that are assigned or an operand: the method's
    /// name, the number of values taken, and the start byte of the name.
    /// [`go_method_calls`] turns those that matter into `calls`.
    method_calls: Vec<(&'a str, usize, usize)>,
    /// Go: the start bytes of the names in `calls` and `method_calls` whose
    /// call is an operand, for the message.
    operands: Vec<usize>,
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
    let earlier = out.len();
    java_mismatches(files, out);
    super::csharp::arity_mismatches(files, out);
    rust_mismatches(files, out);
    python_super_mismatches(files, out);
    counted_mismatches(files, go_mods, py_repo, out);
    python_required_mismatches(files, out);
    python_module_mismatches(files, earlier, out);
}

/// [`arity_mismatches`] for the calls and definitions [`collect`] reads:
/// TypeScript, JavaScript, Python and Go, matched by name.
fn counted_mismatches(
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
            let Some(c) = f.tree(v).and_then(|t| {
                let py = PyScope {
                    path: f.path,
                    modules: Some(&modules[v]),
                };
                collect(fam, &t, f.src[v], f.path, true, &packages[v], py)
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
        let function = (fam, (Callee::Function, Package::default(), name));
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
        let Some(c) = f.tree(MERGED).and_then(|t| {
            let py = PyScope {
                path: f.path,
                modules: Some(&modules[MERGED]),
            };
            collect(*fam, &t, f.src[MERGED], f.path, true, &packages[MERGED], py)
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

    // A Go method counts only if its type is one plain type in every version.
    changed.retain(|&(_, (callee, package, _)), _| {
        let Callee::MethodResults(ty) = callee else {
            return true;
        };
        let declared = |c: &Collected| c.go_types.get(&(package, ty)).copied().unwrap_or(0);
        (0..3).all(|v| scanned.iter().map(|s| declared(&s.2[v])).sum::<usize>() == 1)
            && merged.iter().map(declared).sum::<usize>() == 1
    });
    let go_methods: HashSet<Key> = changed
        .keys()
        .filter(|(_, key)| matches!(key.0, Callee::MethodResults(_)))
        .map(|&(_, key)| key)
        .collect();

    // The files whose class a changed constructor may be, per version.
    let mut homes: [Homes; 4] = Default::default();
    let mut ambiguous: HashSet<(Family, &str)> = HashSet::new();
    for ((f, fam, row), m) in scanned.iter().zip(&merged) {
        let [base, ours, theirs] = row;
        for (v, c) in [(BASE, base), (OURS, ours), (THEIRS, theirs), (MERGED, m)] {
            let mut tree = None; // For the first class only.
            for &(cfam, key) in changed.keys() {
                let name = key.2;
                if cfam != *fam || !constructs(*fam, key) || !c.classes.contains(name) {
                    continue;
                }
                let home = tree
                    .get_or_insert_with(|| f.tree(v))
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
        if *fam == Family::Go && !go_methods.is_empty() {
            let [base, ours, theirs] = &mut *row;
            for (v, c) in [
                (BASE, base),
                (OURS, ours),
                (THEIRS, theirs),
                (MERGED, &mut *m),
            ] {
                let called = |&(name, ..): &(&str, usize, usize)| {
                    go_methods.iter().any(|&(_, _, method)| method == name)
                };
                if !c.method_calls.iter().any(called) {
                    continue;
                }
                let Some(tree) = f.tree(v) else {
                    return; // Unknown: a call may not fit its own version.
                };
                let go = go_file(tree.root_node(), f.src[v], f.path, &packages[v]);
                go_method_calls(&tree, f.src[v], &go, &go_methods, c);
            }
        }
        // A method is no name a local could hide.
        let names: HashSet<Key> = changed
            .keys()
            .filter(|(cfam, key)| {
                cfam == fam && !matches!(key.0, Callee::Method | Callee::MethodResults(_))
            })
            .map(|&(_, key)| key)
            .collect();
        if names.is_empty() {
            continue;
        }
        let [base, ours, theirs] = row;
        for (v, c) in [(BASE, base), (OURS, ours), (THEIRS, theirs), (MERGED, m)] {
            let called = |c: &Collected| c.calls.iter().any(|(k, ..)| names.contains(k));
            if !called(c) {
                continue; // No call to drop.
            }
            let Some(tree) = f.tree(v) else {
                return; // Unknown: a call may be to something else.
            };
            drop_shadowed(*fam, &tree, f.src[v], &names, c);
            drop_foreign(*fam, &tree, f.src[v], f.path, &names, &homes[v], c);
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
            let is_stale =
                |&&(k, n, _): &&(Key, usize, usize)| k == key && old.accepts(n) && !new.accepts(n);
            let stale = |c: &Collected| c.calls.iter().filter(is_stale).count();
            let kept = stale(m);
            let own = stale(&row[row_index(side)]);
            if kept <= own {
                continue;
            }
            let extra = kept - own;
            let (callee, _, name) = key;
            let (changer, caller) = (side.name(), side.other().name());
            let s = plural(extra);
            let message = if matches!(callee, Callee::Results | Callee::MethodResults(_)) {
                // The name alone may be that of another type's method.
                let lines = if callee == Callee::Results {
                    String::new()
                } else {
                    let at = m.calls.iter().filter(is_stale).map(|&(.., at)| at);
                    line_list(f.src[MERGED], at)
                };
                let operands = m
                    .calls
                    .iter()
                    .filter(is_stale)
                    .filter(|(.., at)| m.operands.contains(at))
                    .count();
                let uses = if operands == 0 {
                    format!("assignment{s}")
                } else if operands == kept {
                    format!("call{s} used as an operand")
                } else {
                    format!("use{s}")
                };
                format!(
                    "{changer} changed `{name}` to return {}, but {caller} added {extra} \
                     {uses} for {} that the merge kept{lines}",
                    new.describe("result"),
                    old.describe("result"),
                )
            } else {
                format!(
                    "{changer} changed `{name}` to take {}, but {caller} added {extra} call{s} \
                     with {} that the merge kept",
                    new.describe("argument"),
                    old.describe("argument"),
                )
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::ArityMismatch,
                symbol: name.to_string(),
                side: Some(side),
                message,
            });
        }
    }
}

/// The lines of `src` with the bytes `at`, for the end of a message:
/// ` (line 6)` or ` (lines 6, 9)`.
pub(super) fn line_list(src: &str, at: impl Iterator<Item = usize>) -> String {
    let lines: BTreeSet<usize> = at
        .map(|at| 1 + src.bytes().take(at).filter(|&b| b == b'\n').count())
        .collect();
    let list: Vec<String> = lines.iter().map(usize::to_string).collect();
    format!(" (line{} {})", plural(list.len()), list.join(", "))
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

/// Walk `tree` (parsed from `src`, the file at `path`) for definitions
/// and calls. `None` if the tree has a syntax error: its calls can't be
/// trusted. `packages` are the Go packages of the merge (see
/// [`GoPackages`]); `py` is what the file's Python decorators resolve
/// against.
fn collect<'a>(
    fam: Family,
    tree: &Tree,
    src: &'a str,
    path: Option<&'a str>,
    defs: bool,
    packages: &GoPackages<'a, '_>,
    py: PyScope,
) -> Option<Collected<'a>> {
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }
    let go = match fam {
        Family::Go => go_file(root, src, path, packages),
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
    // The identifier of a call that a local could hide: the name itself, or
    // the package of Go's `pkg.F(..)`, whose `F` is a field no local hides.
    let hideable = |key: Key, at: usize| {
        let name = tree
            .root_node()
            .descendant_for_byte_range(at, at + key.2.len())?;
        if name.kind() == "identifier" {
            return Some(name);
        }
        name.parent()
            .filter(|p| p.kind() == "selector_expression")?
            .child_by_field_name("operand")
            .filter(|o| o.kind() == "identifier")
    };
    let called: HashSet<&str> = c
        .calls
        .iter()
        .filter(|(key, ..)| names.contains(key))
        .filter_map(|&(key, _, at)| text(hideable(key, at)?, src))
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
            || !hideable(key, at).is_some_and(|n| {
                text(n, src)
                    .and_then(|name| shadows.get(name))
                    .is_some_and(|s| s.hides(n.start_byte()))
            })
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
        let binds = match node.kind() {
            "identifier" | "shorthand_property_identifier_pattern" => true,
            // A local type: `Load(1)` is then a conversion.
            "type_identifier" => fam == Family::Go,
            _ => false,
        };
        if binds {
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
/// That of a local type starts at its name.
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
        "type_parameter_declaration" if is_field(parent, "name", node) => {
            // A generic type has no body.
            let func = parent.parent()?.parent()?;
            return Some(func.child_by_field_name("body")?.byte_range());
        }
        "type_spec" | "type_alias" if is_field(parent, "name", node) => node.start_byte(),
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
                out.calls
                    .push(((key.0, Package::default(), name), n, key.1.start_byte()));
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
                out.calls.push((
                    (Callee::New, Package::default(), name),
                    n,
                    class.start_byte(),
                ));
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
    callee: Callee<'a>,
    src: &'a str,
    out: &mut Collected<'a>,
) {
    if let Some(name) = name.and_then(|n| text(n, src)) {
        define(
            &mut out.defs,
            (callee, Package::default(), name),
            js_sig(func, src),
        );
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
    define(&mut out.defs, (Callee::New, Package::default(), name), sig);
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
            out.calls
                .push(((key.0, Package::default(), name), n, key.1.start_byte()));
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
    define(
        &mut out.defs,
        (Callee::Function, Package::default(), name),
        sig,
    );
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
            modules.extend(py_class_import(n)?);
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

/// What [`py_class_imports`] makes of the identifier `n`: the `module_name`
/// if `from M import n` binds it, `Some(None)` if nothing at module or class
/// level does, and `None` if anything else does.
fn py_class_import(n: Node) -> Option<Option<Node>> {
    let (child, parent) = py_out_of_pattern(n)?;
    let from = parent.parent().filter(|s| {
        parent.kind() == "dotted_name"
            && s.kind() == "import_from_statement"
            && is_field(*s, "name", parent)
    });
    if let Some(from) = from {
        return from.child_by_field_name("module_name").map(Some);
    }
    if parent.kind() == "global_statement" {
        return None;
    }
    if parent.kind() != "class_definition" && py_statement_binds(parent, child) {
        let import = matches!(parent.kind(), "aliased_import" | "dotted_name");
        if import || py_body_around(parent).is_none() {
            return None;
        }
    }
    Some(None)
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
    define(&mut out.defs, (callee, Package::default(), name), sig);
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
pub(super) fn py_keeps_signature(decorator: Node, src: &str, py: PyScope) -> bool {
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
pub(super) struct PyModules<'f> {
    /// Path -> syntax tree, not held: a wide merge has many. Files that
    /// don't exist in the version (empty) or don't parse cleanly are left
    /// out.
    files: HashMap<&'f str, LazyTree<'f>>,
    /// Module path -> name -> whether [`py_own_wrapper`] holds, so each
    /// imported decorator's module is walked once per version.
    wrappers: RefCell<HashMap<&'f str, HashMap<String, bool>>>,
}

impl<'f> PyModules<'f> {
    /// The modules of `files` in version `v`, and the unchanged modules of
    /// `repo` (path, source, tree) that no file of the merge shadows.
    pub(super) fn new(
        files: &'f [FileAnalysis<'_>],
        v: usize,
        repo: &'f [(&'f str, &'f str, Tree)],
    ) -> Self {
        let mut out = PyModules::default();
        let mut add = |path: &'f str, tree: LazyTree<'f>| {
            if !tree.src.is_empty() {
                out.files.insert(path, tree);
            }
        };
        let merge_paths: Vec<&str> = files.iter().filter_map(|f| f.path).collect();
        for f in files.iter().filter(|f| f.lang == Language::Python) {
            if let Some(path) = f.path.filter(|_| f.tree_ok(v)) {
                add(path, f.lazy_tree(v));
            }
        }
        for (path, src, tree) in repo {
            if !merge_paths.contains(path) {
                add(
                    path,
                    LazyTree {
                        lang: Language::Python,
                        src,
                        kept: Some(tree),
                        reparse: false,
                    },
                );
            }
        }
        out
    }

    /// Whether `name` is a pass-through wrapper of the module at `path`
    /// (see [`py_own_wrapper`]); `false` if no such module is in the merge.
    fn wrapper(&self, path: &str, name: &str) -> bool {
        let Some((&path, module)) = self.files.get_key_value(path) else {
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
        let Some(tree) = module.get() else {
            return false; // Unknown.
        };
        let ok = py_own_wrapper(tree.root_node(), name, module.src);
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
pub(super) struct PyScope<'s, 'f> {
    pub(super) path: Option<&'s str>,
    pub(super) modules: Option<&'s PyModules<'f>>,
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
            let (Some(tree), src) = (f.tree(v), f.src[v]) else {
                continue;
            };
            let module = tree.root_node();
            let mut names: Vec<&str> = Vec::new();
            super::walk(&tree, |n| {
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
pub(super) fn py_module_paths(module_name: Node, importer: &str, src: &str) -> Option<Vec<String>> {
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

// --------------------------------------------- Python base constructors

/// A class of the merge: the index of its file, and its name.
type PyClassId<'a> = (usize, &'a str);

/// A call of an inherited `__init__` in the `__init__` of `class`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PySuperCall<'a> {
    class: PyClassId<'a>,
    /// The class whose `__init__` it runs.
    target: PyClassId<'a>,
    /// Its arguments, without `self`.
    args: usize,
}

/// A constructor whose signature exactly one side changed.
#[derive(Debug, Clone, Copy)]
struct PyInitChange {
    side: MergeSide,
    old: Sig,
    new: Sig,
}

/// [`arity_mismatches`] for the calls a Python class makes to the `__init__`
/// it inherits.
fn python_super_mismatches(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = files
        .iter()
        .filter(|f| f.lang == Language::Python)
        .collect();
    let versions = [BASE, OURS, THEIRS, MERGED];
    if files
        .iter()
        .any(|f| versions.iter().any(|&v| !f.tree_ok(v)))
    {
        return; // A version can't be read: report nothing.
    }
    let mut changed: BTreeMap<PyClassId, PyInitChange> = BTreeMap::new();
    for (i, f) in files.iter().enumerate() {
        if let Some(inits) = py_changed_inits(f) {
            changed.extend(inits.into_iter().map(|(name, c)| ((i, name), c)));
        }
    }
    if changed.is_empty() {
        return;
    }
    let mut bases = versions.map(|v| PyBases::new(&files, v));
    let calls = bases.each_mut().map(|b| py_super_calls(b, &changed));
    let [Some(base), Some(ours), Some(theirs), Some(merged)] = calls else {
        return;
    };

    // Every existing call must fit the signature its author saw.
    for (calls, side) in [
        (&base, None),
        (&ours, Some(MergeSide::Ours)),
        (&theirs, Some(MergeSide::Theirs)),
    ] {
        for call in calls {
            let misfit = changed.get(&call.target).is_some_and(|c| {
                let sig = if side == Some(c.side) { c.new } else { c.old };
                !sig.accepts(call.args)
            });
            if misfit {
                changed.remove(&call.target);
            }
        }
    }

    // (calling file, target) -> its stale calls.
    let mut stale: BTreeMap<(usize, PyClassId), usize> = BTreeMap::new();
    let [ours, theirs] = [&ours, &theirs].map(|calls| calls.iter().collect::<HashSet<_>>());
    let mut forked = None; // Read for the first stale call only.
    for call in &merged {
        let Some(c) = changed.get(&call.target) else {
            continue;
        };
        if !c.old.accepts(call.args) || c.new.accepts(call.args) {
            continue;
        }
        let caller = match c.side {
            MergeSide::Ours => &theirs,
            MergeSide::Theirs => &ours,
        };
        if !caller.contains(call) {
            continue;
        }
        let Some(forked) = forked.get_or_insert_with(|| py_forked(&files, MERGED)) else {
            return;
        };
        let [.., in_merge] = &mut bases;
        if in_merge.straight(call, forked) {
            *stale.entry((call.class.0, call.target)).or_default() += 1;
        }
    }
    for ((file, target), n) in stale {
        let (Some(f), Some(c)) = (files.get(file), changed.get(&target)) else {
            continue;
        };
        let symbol = format!("{}.__init__", target.1);
        out.push(Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::ArityMismatch,
            side: Some(c.side),
            message: format!(
                "{} changed `{symbol}` to take {}, but {} added {n} call{} with {} that the \
                 merge kept",
                c.side.name(),
                c.new.describe("argument"),
                c.side.other().name(),
                plural(n),
                c.old.describe("argument"),
            ),
            symbol,
        });
    }
}

/// The top-level classes of `f` whose `__init__` exactly one side changed to
/// take other argument counts, which the merge kept.
fn py_changed_inits<'a>(f: &FileAnalysis<'a>) -> Option<Vec<(&'a str, PyInitChange)>> {
    let [base, ours, theirs, _] = f.src;
    if (ours == base && theirs == base) || !base.contains("__init__") {
        return None;
    }
    let old = py_inits(f, BASE)?;
    let (ours, theirs) = (py_inits(f, OURS)?, py_inits(f, THEIRS)?);
    let merged = py_inits(f, MERGED)?;
    let changes = old.into_iter().filter_map(|(name, old)| {
        let old = old?;
        let (o, t) = ((*ours.get(name)?)?, (*theirs.get(name)?)?);
        let (side, new) = match (o != old, t != old) {
            (true, false) => (MergeSide::Ours, o),
            (false, true) => (MergeSide::Theirs, t),
            _ => return None,
        };
        (*merged.get(name)? == Some(new)).then_some((name, PyInitChange { side, old, new }))
    });
    Some(changes.collect())
}

/// What the `__init__` of each undecorated top-level class of version `v`
/// takes; `None` for a class without a plain one, or defined twice.
fn py_inits<'a>(f: &FileAnalysis<'a>, v: usize) -> Option<HashMap<&'a str, Option<Sig>>> {
    let tree = f.tree(v)?;
    let src = f.src[v];
    let root = tree.root_node();
    let mut out = HashMap::new();
    let mut c = root.walk();
    for class in root.named_children(&mut c) {
        if class.kind() != "class_definition" {
            continue;
        }
        let name = text(class.child_by_field_name("name")?, src)?;
        let sig = py_plain_class(class, src).flatten().and_then(py_init_sig);
        out.entry(name).and_modify(|s| *s = None).or_insert(sig);
    }
    Some(out)
}

/// The arguments the `__init__` at `init` takes after `self`; `None` with
/// `*args` or `**kwargs`, which may be passed on or checked by hand.
fn py_init_sig(init: Node) -> Option<Sig> {
    let params = init.child_by_field_name("parameters")?;
    let open = py_param_list(params).iter().any(|p| {
        matches!(
            p.role,
            ParamRole::Variadic | ParamRole::KeywordSplat | ParamRole::Unknown
        )
    });
    let sig = py_params(params, true);
    (!open && sig != Sig::Unknown).then_some(sig)
}

/// What one version of a Python file says about its top-level classes and the
/// names their bases go by. Read in a fixed number of walks, whatever the
/// number of classes, and kept without the tree.
#[derive(Debug, Default)]
struct PyModuleFacts<'a> {
    /// It may replace the `__init__` of a class from outside it, or has a
    /// `from .. import *`: none of its classes is certain.
    unclear: bool,
    /// `import abc` is what binds `abc`.
    imports_abc: bool,
    names: HashMap<&'a str, PyName<'a>>,
    /// Its calls of an inherited `__init__`: the calling class, and the
    /// number of arguments after `self`.
    calls: Vec<(&'a str, usize)>,
}

/// What a Python file makes of one name.
#[derive(Debug, Default)]
struct PyName<'a> {
    /// The last top-level class of that name.
    class: Option<PyClassFacts<'a>>,
    /// The top level binds it, other than by one class.
    bound: bool,
    /// A top-level `if`, `try`, .. mentions it.
    unsure: bool,
    /// An import under another name, a statement at module or class level or
    /// a `global` binds it.
    rebound: bool,
    /// Every `from M import name`.
    imports: Vec<PyClassImport>,
    /// How many classes and functions, at any depth, are called so.
    definitions: usize,
}

/// A `from M import name`.
#[derive(Debug)]
struct PyClassImport {
    top_level: bool,
    /// It is `from abc import ABC`.
    abc: bool,
    /// Where `M` may live.
    paths: Vec<String>,
}

/// A top-level class.
#[derive(Debug, Clone, Copy)]
struct PyClassFacts<'a> {
    /// Nothing in it but its bases may change what its `__init__` takes.
    plain: bool,
    /// It defines its own `__init__`.
    own: bool,
    base: PyBase<'a>,
}

/// The base a class names.
#[derive(Debug, Clone, Copy)]
enum PyBase<'a> {
    None,
    Named(&'a str),
    /// `abc.ABC`
    Abc,
    /// Several, or one that isn't a plain name, or a metaclass.
    Unclear,
}

/// The words of `text`: `name` is one exactly when `mentions(text, name)`.
fn py_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .filter(|w| !w.is_empty())
}

fn py_class_facts<'a>(class: Node, src: &'a str) -> Option<PyClassFacts<'a>> {
    let init = py_plain_class(class, src);
    let plain = init.is_some()
        && class.child_by_field_name("type_parameters").is_none()
        && !mentions(text(class, src)?, "__init_subclass__");
    let base = match class.child_by_field_name("superclasses") {
        None => PyBase::None,
        Some(list) => match only_named_children(list)?.as_slice() {
            [] => PyBase::None,
            [base] => match (base.kind(), text(*base, src)?) {
                ("identifier", name) => PyBase::Named(name),
                ("attribute", "abc.ABC") => PyBase::Abc,
                // `metaclass=M`, `*bases`, `Generic[T]`.
                _ => PyBase::Unclear,
            },
            _ => PyBase::Unclear,
        },
    };
    Some(PyClassFacts {
        plain,
        own: init.flatten().is_some(),
        base,
    })
}

/// The facts of version `v` of `f`; `None` if it can't be read.
fn py_module_facts<'a>(f: &FileAnalysis<'a>, v: usize) -> Option<PyModuleFacts<'a>> {
    let src = f.src[v];
    let tree = f.tree(v)?;
    let root = tree.root_node();
    let mut out = PyModuleFacts {
        unclear: mentions(src, "setattr"),
        imports_abc: py_import_binding(root, "abc", src).as_deref() == Some("abc"),
        ..PyModuleFacts::default()
    };
    if out.unclear {
        return Some(out);
    }

    // The names to look out for: `super`, each class and its base.
    let names = &mut out.names;
    names.insert("super", PyName::default());
    let mut c = root.walk();
    for stmt in root.named_children(&mut c) {
        if stmt.kind() != "class_definition" {
            continue;
        }
        let name = text(stmt.child_by_field_name("name")?, src)?;
        let class = py_class_facts(stmt, src)?;
        if let PyBase::Named(base) = class.base {
            names.entry(base).or_default();
        }
        let entry = names.entry(name).or_default();
        entry.bound |= entry.class.is_some();
        entry.class = Some(class);
    }
    // As [`py_top_level`], for all of them at once.
    let mut c = root.walk();
    for stmt in root.named_children(&mut c) {
        let mut bind = |n: Option<Node>| {
            for word in n.and_then(|n| text(n, src)).into_iter().flat_map(py_words) {
                if let Some(name) = names.get_mut(word) {
                    name.bound = true;
                }
            }
        };
        match stmt.kind() {
            "comment" | "class_definition" => {}
            "function_definition" => bind(stmt.child_by_field_name("name")),
            "decorated_definition" => bind(
                stmt.child_by_field_name("definition")
                    .and_then(|d| d.child_by_field_name("name")),
            ),
            "import_statement" | "import_from_statement" => bind(Some(stmt)),
            "expression_statement" => {
                let mut at = stmt.named_child(0);
                while let Some(a) = at.filter(|a| a.kind() == "assignment") {
                    bind(a.child_by_field_name("left"));
                    at = a.child_by_field_name("right");
                }
            }
            _ => {
                for word in py_words(text(stmt, src)?) {
                    if let Some(name) = names.get_mut(word) {
                        name.unsure = true;
                    }
                }
            }
        }
    }

    // (class, `super` or the base, arguments, start byte)
    let mut found: Vec<(&str, &str, usize, usize)> = Vec::new();
    let mut unclear = false;
    walk(&tree, |n| match n.kind() {
        "wildcard_import" => unclear = true,
        "attribute" => unclear |= py_uncalled_init(n, src),
        "call" => {
            if let Some((class, through, args)) = py_super_call(n, src) {
                found.push((class, through, args, n.start_byte()));
            }
        }
        "class_definition" | "function_definition" => {
            let name = n.child_by_field_name("name").and_then(|id| text(id, src));
            if let Some(name) = name.and_then(|name| names.get_mut(name)) {
                name.definitions += 1;
            }
        }
        "identifier" => {
            let Some(id) = text(n, src) else { return };
            let Some(name) = names.get_mut(id) else {
                return;
            };
            match py_class_import(n) {
                Some(Some(module)) => name.imports.push(PyClassImport {
                    top_level: module
                        .parent()
                        .and_then(|s| s.parent())
                        .is_some_and(|p| p.kind() == "module"),
                    abc: id == "ABC" && text(module, src) == Some("abc"),
                    paths: f
                        .path
                        .and_then(|p| py_module_paths(module, p, src))
                        .unwrap_or_default(),
                }),
                Some(None) => {}
                None => name.rebound = true,
            }
        }
        _ => {}
    });
    out.unclear = unclear;
    if unclear || found.is_empty() {
        return Some(out);
    }

    // The calls whose `super` or base is the one the module sees.
    let builtin = out.names.get("super").is_some_and(|s| {
        !s.bound && !s.rebound && s.class.is_none() && s.imports.is_empty() && s.definitions == 0
    });
    let through: HashSet<&str> = found.iter().map(|c| c.1).collect();
    let hidden = shadows(Family::Python, &tree, src, &through);
    out.calls = found
        .into_iter()
        .filter(|(_, through, _, at)| {
            (*through != "super" || builtin) && !hidden.get(through).is_some_and(|s| s.hides(*at))
        })
        .map(|(class, _, args, _)| (class, args))
        .collect();
    Some(out)
}

/// Whether the attribute at `n` is an `x.__init__` that isn't called: it may
/// be replaced there.
fn py_uncalled_init(n: Node, src: &str) -> bool {
    n.child_by_field_name("attribute")
        .and_then(|a| text(a, src))
        == Some("__init__")
        && !n
            .parent()
            .is_some_and(|p| p.kind() == "call" && is_field(p, "function", n))
}

/// The classes of the merge in version `v`, and the `__init__` each inherits.
/// Every file is read at most once, on first use, and every class resolved
/// once.
struct PyBases<'f, 'a> {
    files: &'f [&'f FileAnalysis<'a>],
    v: usize,
    /// The file at each path; `None` for two at one path.
    homes: HashMap<&'a str, Option<usize>>,
    /// The facts of each file: not read yet, or unreadable.
    modules: Vec<Option<Option<PyModuleFacts<'a>>>>,
    /// See [`reach`](Self::reach).
    reached: HashMap<PyClassId<'a>, Option<Option<PyClassId<'a>>>>,
}

impl<'f, 'a> PyBases<'f, 'a> {
    fn new(files: &'f [&'f FileAnalysis<'a>], v: usize) -> Self {
        let mut homes = HashMap::new();
        for (i, f) in files.iter().enumerate() {
            if let Some(path) = f.path.filter(|_| !f.src[v].is_empty()) {
                homes
                    .entry(path)
                    .and_modify(|h| *h = None)
                    .or_insert(Some(i));
            }
        }
        PyBases {
            files,
            v,
            homes,
            modules: files.iter().map(|_| None).collect(),
            reached: HashMap::new(),
        }
    }

    fn module(&mut self, file: usize) -> Option<&PyModuleFacts<'a>> {
        let f = self.files.get(file)?;
        let v = self.v;
        self.modules
            .get_mut(file)?
            .get_or_insert_with(|| py_module_facts(f, v))
            .as_ref()
    }

    /// Whether the class `id` has its own `__init__`, and its one base, a
    /// class of the merge: no base for one that ends the chain and changes
    /// nothing (`object`, `Exception`, `abc.ABC`). `None` when either is
    /// unclear, or another binding of its name may take its place.
    fn class(&mut self, id: PyClassId<'a>) -> Option<(bool, Option<PyClassId<'a>>)> {
        let (file, name) = id;
        self.module(file)?;
        let module = self.modules.get(file)?.as_ref()?.as_ref()?;
        if module.unclear {
            return None;
        }
        let known = module.names.get(name)?;
        let alone = !known.bound && !known.unsure && !known.rebound;
        if !alone || !known.imports.is_empty() || known.definitions != 1 {
            return None;
        }
        let class = known.class.filter(|c| c.plain)?;
        let base = match class.base {
            PyBase::None => return Some((class.own, None)),
            PyBase::Abc => return module.imports_abc.then_some((class.own, None)),
            PyBase::Unclear => return None,
            PyBase::Named(base) => base,
        };
        let known = module.names.get(base)?;
        if known.rebound {
            return None;
        }
        let import = match known.imports.as_slice() {
            [] if known.bound => return None,
            [] if known.class.is_some() => return Some((class.own, Some((file, base)))),
            [] => {
                let builtin = matches!(base, "object" | "Exception") && known.definitions == 0;
                return builtin.then_some((class.own, None));
            }
            [import] if import.top_level && known.definitions == 0 => import,
            _ => return None,
        };
        if import.abc {
            return Some((class.own, None));
        }
        let mut homes = import.paths.iter().filter_map(|p| self.homes.get(&**p));
        match (homes.next(), homes.next()) {
            (Some(Some(home)), None) => Some((class.own, Some((*home, base)))),
            _ => None,
        }
    }

    /// The first class with its own `__init__` from `id` up, if any. The
    /// chain is followed to its root, as a base out of sight there may bring
    /// a metaclass: `None` when anything on it is unclear.
    fn reach(&mut self, id: PyClassId<'a>) -> Option<Option<PyClassId<'a>>> {
        let mut chain = Vec::new();
        let mut next = Some(id);
        let mut above = Some(None);
        while let Some(id) = next {
            if let Some(known) = self.reached.get(&id) {
                above = *known;
                break;
            }
            // Until the chain above is known, so that a cycle is unclear.
            self.reached.insert(id, None);
            let Some((own, base)) = self.class(id) else {
                above = None;
                break;
            };
            chain.push((id, own));
            next = base;
        }
        for (id, own) in chain.into_iter().rev() {
            if own && above.is_some() {
                above = Some(Some(id));
            }
            self.reached.insert(id, above);
        }
        above
    }

    /// The class whose `__init__` the class `id` inherits: the first one
    /// above it that defines its own. `None` when anything is unclear.
    fn target(&mut self, id: PyClassId<'a>) -> Option<PyClassId<'a>> {
        let (_, base) = self.class(id)?;
        self.reach(base?)?
    }

    /// Whether neither the calling class nor one between it and the target
    /// is among `forked`.
    fn straight(&mut self, call: &PySuperCall<'a>, forked: &HashSet<&str>) -> bool {
        let mut at = call.class;
        while at != call.target {
            if forked.contains(at.1) {
                return false;
            }
            match self.class(at) {
                Some((_, Some(base))) => at = base,
                _ => return false,
            }
        }
        true
    }
}

/// The calls in the version of `bases` that run an inherited `__init__` of
/// `changed`. `None` if a file can't be read.
fn py_super_calls<'a>(
    bases: &mut PyBases<'_, 'a>,
    changed: &BTreeMap<PyClassId<'a>, PyInitChange>,
) -> Option<Vec<PySuperCall<'a>>> {
    let mut out = Vec::new();
    for (file, f) in bases.files.iter().enumerate() {
        if !f.src[bases.v].contains(".__init__(") {
            continue;
        }
        let calls = bases.module(file)?.calls.clone();
        for (class, args) in calls {
            let class = (file, class);
            let target = bases.target(class);
            if let Some(target) = target.filter(|t| changed.contains_key(t)) {
                out.push(PySuperCall {
                    class,
                    target,
                    args,
                });
            }
        }
    }
    Some(out)
}

/// The call at `node` if it is `super().__init__(..)` or `Base.__init__(self,
/// ..)` in the `__init__` of a top-level class whose one base is `Base`: that
/// class, `super` or `Base`, and the number of arguments after `self`.
fn py_super_call<'a>(node: Node, src: &'a str) -> Option<(&'a str, &'a str, usize)> {
    if node.kind() != "call" {
        return None;
    }
    let func = node
        .child_by_field_name("function")
        .filter(|f| f.kind() == "attribute")?;
    if text(func.child_by_field_name("attribute")?, src)? != "__init__" {
        return None;
    }
    let args = py_plain_args(node.child_by_field_name("arguments")?)?;

    // The `__init__` around it, and its class.
    let mut child = node;
    let init = loop {
        let parent = child.parent()?;
        match parent.kind() {
            "function_definition" => break parent,
            // Another scope, or the `TypeError` may be caught.
            "lambda"
            | "class_definition"
            | "list_comprehension"
            | "set_comprehension"
            | "dictionary_comprehension"
            | "generator_expression"
            | "try_statement"
            | "with_statement" => return None,
            _ => child = parent,
        }
    };
    if !is_field(init, "body", child) || text(init.child_by_field_name("name")?, src)? != "__init__"
    {
        return None;
    }
    // A decorated one is not directly in the block.
    let class = init.parent().filter(|b| b.kind() == "block")?.parent()?;
    if class.kind() != "class_definition" || class.parent()?.kind() != "module" {
        return None;
    }
    let name = text(class.child_by_field_name("name")?, src)?;

    let object = func.child_by_field_name("object")?;
    match object.kind() {
        "call" => {
            let callee = object.child_by_field_name("function")?;
            let through = text(callee, src).filter(|&t| t == "super")?;
            let bare = py_plain_args(object.child_by_field_name("arguments")?)?.is_empty();
            bare.then_some((name, through, args.len()))
        }
        "identifier" => {
            let through = text(object, src)?;
            let bases = only_named_children(class.child_by_field_name("superclasses")?)?;
            let [base] = bases.as_slice() else {
                return None;
            };
            let params = py_param_list(init.child_by_field_name("parameters")?);
            let this = params.first().map(|p| p.node)?;
            let this = match this.kind() {
                "identifier" => this,
                "typed_parameter" => this.named_child(0)?,
                _ => return None,
            };
            let (first, rest) = args.split_first()?;
            let bound = first.kind() == "identifier" && text(*first, src) == text(this, src);
            (bound && text(*base, src) == Some(through)).then_some((name, through, rest.len()))
        }
        _ => None,
    }
}

/// The arguments of a call, if all are plain positional ones.
fn py_plain_args(args: Node) -> Option<Vec<Node>> {
    match args.kind() {
        "generator_expression" => Some(vec![args]),
        "argument_list" => only_named_children(args).filter(|list| {
            !list.iter().any(|a| {
                matches!(
                    a.kind(),
                    "keyword_argument" | "list_splat" | "dictionary_splat"
                )
            })
        }),
        _ => None,
    }
}

/// The names, in version `v`, of every class that one with several bases
/// descends from: `super()` in it may then reach a class beside its own base.
/// `None` if a file can't be read, or may replace the `__init__` of a class
/// of another file.
fn py_forked<'a>(files: &[&FileAnalysis<'a>], v: usize) -> Option<HashSet<&'a str>> {
    // The words in the bases of each class with one base, and in the name of
    // each import under another one.
    let mut above: HashMap<&str, Vec<&'a str>> = HashMap::new();
    let mut todo: Vec<&'a str> = Vec::new();
    for f in files {
        let src = f.src[v];
        if mentions(src, "setattr") && (src.contains("\"__init__\"") || src.contains("'__init__'"))
        {
            return None;
        }
        let tree = f.tree(v)?;
        let mut patches = false;
        walk(&tree, |n| {
            let (name, bases) = match n.kind() {
                "class_definition" => ("name", "superclasses"),
                "aliased_import" => ("alias", "name"),
                "attribute" => {
                    patches |= py_uncalled_init(n, src)
                        && py_out_of_pattern(n).is_some_and(|(c, p)| py_statement_binds(p, c));
                    return;
                }
                _ => return,
            };
            let (Some(name), Some(bases)) =
                (n.child_by_field_name(name), n.child_by_field_name(bases))
            else {
                return;
            };
            let (Some(name), Some(words)) = (text(name, src), text(bases, src)) else {
                return;
            };
            let mut c = bases.walk();
            let several = n.kind() == "class_definition"
                && bases
                    .named_children(&mut c)
                    .filter(|b| !matches!(b.kind(), "comment" | "keyword_argument"))
                    .map(|b| if b.kind() == "list_splat" { 2 } else { 1 })
                    .sum::<usize>()
                    > 1;
            if several {
                todo.extend(py_words(words));
            } else {
                above.entry(name).or_default().extend(py_words(words));
            }
        });
        if patches {
            return None;
        }
    }
    let mut forked = HashSet::new();
    while let Some(name) = todo.pop() {
        if forked.insert(name) {
            todo.extend(above.remove(name).into_iter().flatten());
        }
    }
    Some(forked)
}

// ----------------------------------------- Python required parameters

/// One parameter of a Python function, as a call can pass it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PyArg<'a> {
    name: &'a str,
    required: bool,
    /// By position: not after `*`.
    positional: bool,
    /// By name: not before `/`.
    keyword: bool,
}

/// The arguments of one call.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct PyArgs<'a> {
    positional: usize,
    /// Sorted.
    keywords: Vec<&'a str>,
}

/// A top-level `def` whose parameters are known.
#[derive(Debug)]
struct PyDef<'t, 'a> {
    /// The `function_definition`, or the `decorated_definition` around it.
    outer: Node<'t>,
    params: Vec<PyArg<'a>>,
}

/// The calls to one function in one file, per version.
type PyFileCalls<'f, 'a> = (&'f FileAnalysis<'a>, [Vec<PyArgs<'a>>; 4]);

/// [`arity_mismatches`] for a Python function whose parameters both sides
/// changed: calls one side added without a required parameter the other did.
fn python_required_mismatches(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    let earlier = out.len();
    // Built only once a call no longer fits.
    let mut modules: Option<[PyModules; 4]> = None;
    let versions = [BASE, OURS, THEIRS, MERGED];
    for home in files.iter().filter(|f| py_readable(f)) {
        let [base, ours, theirs, _] = home.src;
        if ours == base || theirs == base {
            continue;
        }
        // Held for this file only: the definitions point into them.
        let [Some(base), Some(ours), Some(theirs), Some(merged)] = versions.map(|v| home.tree(v))
        else {
            continue;
        };
        let base = py_defs(&base, home.src[BASE]);
        let ours = py_defs(&ours, home.src[OURS]);
        let theirs = py_defs(&theirs, home.src[THEIRS]);
        let merged = py_defs(&merged, home.src[MERGED]);
        for (&name, b) in &base {
            let (Some(o), Some(t), Some(m)) = (ours.get(name), theirs.get(name), merged.get(name))
            else {
                continue;
            };
            if o.params == b.params || t.params == b.params {
                continue; // For the checks of one-sided changes.
            }
            let added = [
                (MergeSide::Ours, py_added(b, o, t, m)),
                (MergeSide::Theirs, py_added(b, t, o, m)),
            ];
            if added.iter().all(|(_, names)| names.is_empty()) {
                continue;
            }
            let defs = [b, o, t, m];
            let Some(calls) = py_calls_that_fit(files, home, name, defs) else {
                continue;
            };
            let modules =
                modules.get_or_insert_with(|| versions.map(|v| PyModules::new(files, v, &[])));
            let plain = defs.iter().zip(versions).zip(&*modules).all(|((d, v), m)| {
                let scope = PyScope {
                    path: home.path,
                    modules: Some(m),
                };
                let mut c = d.outer.walk();
                let mut children = d.outer.named_children(&mut c);
                children
                    .all(|n| n.kind() != "decorator" || py_keeps_signature(n, home.src[v], scope))
            });
            if !plain {
                continue;
            }
            for (side, names) in added.iter().filter(|(_, names)| !names.is_empty()) {
                // The merged parameters as the calling side could know them.
                let known: Vec<PyArg> = m
                    .params
                    .iter()
                    .filter(|p| !names.contains(&p.name))
                    .copied()
                    .collect();
                for (f, [base, ours, theirs, merged]) in &calls {
                    let caller = match side {
                        MergeSide::Ours => theirs,
                        MergeSide::Theirs => ours,
                    };
                    let broken: BTreeSet<&PyArgs> = merged
                        .iter()
                        .filter(|c| py_fits(&known, c) && !py_fits(&m.params, c))
                        .collect();
                    let count: usize = broken
                        .into_iter()
                        .map(|call| {
                            let n = |calls: &[PyArgs]| calls.iter().filter(|c| *c == call).count();
                            n(merged).min(n(caller).saturating_sub(n(base)))
                        })
                        .sum();
                    let repeated = out.iter().take(earlier).any(|x| {
                        x.kind == FindingKind::ArityMismatch
                            && x.path.as_deref() == f.path
                            && x.symbol == name
                    });
                    if count > 0 && !repeated {
                        out.push(Finding {
                            path: f.path.map(str::to_string),
                            kind: FindingKind::ArityMismatch,
                            symbol: name.to_string(),
                            side: Some(*side),
                            message: py_required_message(*side, name, names, count),
                        });
                    }
                }
            }
        }
    }
}

fn py_required_message(side: MergeSide, name: &str, added: &[&str], count: usize) -> String {
    let quoted: Vec<String> = added.iter().map(|p| format!("`{p}`")).collect();
    let list = match quoted.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => quoted.concat(),
    };
    let them = if added.len() == 1 { "it" } else { "them" };
    let calls = if count == 1 {
        "a call".to_string()
    } else {
        format!("{count} calls")
    };
    format!(
        "{} added the required parameter{} {list} to `{name}`, but {} added {calls} without {them}",
        side.name(),
        plural(added.len()),
        side.other().name(),
    )
}

/// Whether `f` is a Python file whose four versions all parse.
fn py_readable(f: &FileAnalysis) -> bool {
    f.lang == Language::Python && (0..4).all(|v| f.tree_ok(v))
}

/// The required parameters of `side` that the merge kept and that neither
/// `base` nor the `other` side has.
fn py_added<'a>(base: &PyDef, side: &PyDef<'_, 'a>, other: &PyDef, merged: &PyDef) -> Vec<&'a str> {
    let has = |def: &PyDef, name: &str| def.params.iter().any(|p| p.name == name);
    side.params
        .iter()
        .filter(|p| p.required && !has(base, p.name) && !has(other, p.name))
        .filter(|p| merged.params.iter().any(|m| m.required && m.name == p.name))
        .map(|p| p.name)
        .collect()
}

/// The top-level functions with known parameters. One defined twice is told
/// by [`py_calls_to`].
fn py_defs<'t, 'a>(tree: &'t Tree, src: &'a str) -> BTreeMap<&'a str, PyDef<'t, 'a>> {
    let root = tree.root_node();
    let mut c = root.walk();
    root.named_children(&mut c)
        .filter_map(|outer| {
            let def = match outer.kind() {
                "decorated_definition" => outer.child_by_field_name("definition")?,
                _ => outer,
            };
            if def.kind() != "function_definition" {
                return None;
            }
            let name = text(def.child_by_field_name("name")?, src)?;
            let params = py_args(def.child_by_field_name("parameters")?, src)?;
            Some((name, PyDef { outer, params }))
        })
        .collect()
}

/// The parameters of a `parameters` node; `None` with `*args`, `**kwargs`, a
/// form that can't be read, or a list Python rejects.
fn py_args<'a>(params: Node, src: &'a str) -> Option<Vec<PyArg<'a>>> {
    let mut out: Vec<PyArg> = Vec::new();
    for p in py_param_list(params) {
        let positional = match p.role {
            ParamRole::Required | ParamRole::Optional => true,
            ParamRole::KeywordOnly => false,
            ParamRole::Separator => {
                if p.node.kind() == "positional_separator" {
                    out.iter_mut().for_each(|p| p.keyword = false);
                }
                continue;
            }
            ParamRole::Variadic
            | ParamRole::KeywordSplat
            | ParamRole::NotArgument
            | ParamRole::Unknown => return None,
        };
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
        let name = text(name, src)?;
        let after_optional = positional && required && out.iter().any(|p| !p.required);
        if after_optional || out.iter().any(|p| p.name == name) {
            return None;
        }
        out.push(PyArg {
            name,
            required,
            positional,
            keyword: true,
        });
    }
    Some(out)
}

/// Whether a function with `params` accepts `call`.
fn py_fits(params: &[PyArg], call: &PyArgs) -> bool {
    // Those passed by position come first.
    let filled = |i: usize, p: &PyArg| p.positional && i < call.positional;
    let by_name = |p: &PyArg, k: &str| p.keyword && p.name == k;
    let places = params.iter().filter(|p| p.positional).count();
    let repeated = call.keywords.windows(2).any(|w| w.first() == w.last());
    let takes = |k: &str| {
        let mut open = params.iter().enumerate().filter(|&(i, p)| !filled(i, p));
        open.any(|(_, p)| by_name(p, k))
    };
    call.positional <= places
        && !repeated
        && call.keywords.iter().all(|k| takes(k))
        && params.iter().enumerate().all(|(i, p)| {
            !p.required || filled(i, p) || call.keywords.iter().any(|k| by_name(p, k))
        })
}

/// The calls to the function `name` of `home`, defined as `defs` in the four
/// versions, for each file where all are known. `None` if there is nothing
/// to report: `home` is unknown, every merged call fits, or a call in base,
/// ours or theirs does not fit its own version.
fn py_calls_that_fit<'f, 'a>(
    files: &'f [FileAnalysis<'a>],
    home: &FileAnalysis<'a>,
    name: &str,
    defs: [&PyDef; 4],
) -> Option<Vec<PyFileCalls<'f, 'a>>> {
    let [base, ours, theirs, new] = defs;
    let mut merged = Vec::new();
    for f in files.iter().filter(|f| py_readable(f)) {
        let calls = py_calls_to(files, f, home, MERGED, name);
        if calls.is_none() && std::ptr::eq(f, home) {
            return None;
        }
        merged.push((f, calls));
    }
    let mut all = merged.iter().flat_map(|(_, calls)| calls.iter().flatten());
    if all.all(|c| py_fits(&new.params, c)) {
        return None; // Before the other versions are read.
    }
    let mut out = Vec::new();
    for (f, merged) in merged {
        let read = [(BASE, base), (OURS, ours), (THEIRS, theirs)]
            .map(|(v, def)| (py_calls_to(files, f, home, v, name), def));
        for (calls, def) in &read {
            match calls {
                Some(calls) if calls.iter().all(|c| py_fits(&def.params, c)) => {}
                None if !std::ptr::eq(f, home) => {} // Silences only `f`.
                _ => return None,
            }
        }
        let [(base, _), (ours, _), (theirs, _)] = read;
        if let (Some(base), Some(ours), Some(theirs), Some(merged)) = (base, ours, theirs, merged) {
            out.push((f, [base, ours, theirs, merged]));
        }
    }
    Some(out)
}

/// The calls in version `v` of `f` to `name`, a top-level function of `home`,
/// by its bare name, without those whose arguments are unknown or whose
/// `TypeError` may be caught. `None` when the name may mean something else
/// there. The rules of `kwargs_python`.
fn py_calls_to<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    name: &str,
) -> Option<Vec<PyArgs<'a>>> {
    let src = f.src[v];
    if !f.mentions(v, name) {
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
            "function_definition" | "class_definition" if py_is_top_level(parent) => defs += 1,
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
                }) => {}
            "dotted_name" if parent.named_child_count() == 1 => match py_imported_from(parent) {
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
        (1, []) if std::ptr::eq(f, home) => true,
        _ if std::ptr::eq(f, home) => return None,
        (_, []) => false, // A function of its own.
        (0, [module]) => py_reaches(files, f, home, v, *module),
        _ => return None,
    };
    if !reached {
        return Some(Vec::new());
    }
    Some(
        found
            .into_iter()
            .filter_map(|call| py_call_args(call, src))
            .collect(),
    )
}

/// Whether a `function_definition` or `class_definition` is a statement of
/// the module itself.
fn py_is_top_level(def: Node) -> bool {
    let parent = match def.parent() {
        Some(p) if p.kind() == "decorated_definition" => p.parent(),
        p => p,
    };
    parent.is_some_and(|p| p.kind() == "module")
}

/// The module of the `from M import name` that `name`, a `dotted_name`, is
/// imported by without an alias.
fn py_imported_from(name: Node) -> Option<Node> {
    let statement = name.parent()?;
    if statement.kind() != "import_from_statement" {
        return None;
    }
    let module = statement.child_by_field_name("module_name")?;
    (module.id() != name.id()).then_some(module)
}

/// Whether `module`, the name of a module that `f` imports from, is `home` in
/// version `v` and no other file of the merge.
fn py_reaches<'a>(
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

/// The arguments of a `call`; `None` if their number or names are unknown,
/// or it is in a `try` or `with`, which may handle the `TypeError`.
fn py_call_args<'a>(call: Node, src: &'a str) -> Option<PyArgs<'a>> {
    if py_is_guarded(call) {
        return None;
    }
    py_known_args(call, src)
}

/// Whether `call` is in a `try` or `with`, which may handle its `TypeError`.
fn py_is_guarded(call: Node) -> bool {
    ancestor(call, &["try_statement", "with_statement"]).is_some()
}

/// The arguments of a `call`; `None` if their number or names are unknown.
fn py_known_args<'a>(call: Node, src: &'a str) -> Option<PyArgs<'a>> {
    // `f(x for x in xs)` has a `generator_expression` instead.
    let args = call
        .child_by_field_name("arguments")
        .filter(|a| a.kind() == "argument_list")?;
    let mut out = PyArgs {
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
    out.keywords.sort_unstable();
    Some(out)
}

// ----------------------------------------- Python calls through a module

/// Words that hint at code replacing what a module holds.
const PY_REPLACES: &[&str] = &[
    "setattr",
    "globals",
    "sys.modules",
    "__dict__",
    "vars",
    "exec",
];

/// Standard library modules: `import json` may well not mean a `json.py` of
/// the merge.
#[rustfmt::skip]
const PY_STDLIB: &[&str] = &[
    "abc", "aifc", "annotationlib", "antigravity", "argparse", "array", "ast",
    "asynchat", "asyncio", "asyncore", "atexit", "audioop", "base64", "bdb",
    "binascii", "binhex", "bisect", "builtins", "bz2", "calendar", "cgi", "cgitb",
    "chunk", "cmath", "cmd", "code", "codecs", "codeop", "collections", "colorsys",
    "compileall", "compression", "concurrent", "configparser", "contextlib",
    "contextvars", "copy", "copyreg", "crypt", "csv", "ctypes", "curses",
    "dataclasses", "datetime", "dbm", "decimal", "difflib", "dis", "distutils",
    "doctest", "dummy_threading", "email", "encodings", "ensurepip", "enum",
    "errno", "faulthandler", "fcntl", "filecmp", "fileinput", "fnmatch",
    "formatter", "fractions", "ftplib", "functools", "gc", "genericpath", "getopt",
    "getpass", "gettext", "glob", "graphlib", "grp", "gzip", "hashlib", "heapq",
    "hmac", "html", "http", "idlelib", "imaplib", "imghdr", "imp", "importlib",
    "inspect", "io", "ipaddress", "itertools", "json", "keyword", "lib2to3",
    "linecache", "locale", "logging", "lzma", "macpath", "mailbox", "mailcap",
    "marshal", "math", "mimetypes", "mmap", "modulefinder", "msilib", "msvcrt",
    "multiprocessing", "netrc", "nis", "nntplib", "nt", "ntpath", "nturl2path",
    "numbers", "opcode", "operator", "optparse", "os", "ossaudiodev", "parser",
    "pathlib", "pdb", "pickle", "pickletools", "pip", "pipes", "pkg_resources",
    "pkgutil", "platform", "plistlib", "poplib", "posix", "posixpath", "pprint",
    "profile", "pstats", "pty", "pwd", "py_compile", "pyclbr", "pydoc",
    "pydoc_data", "pyexpat", "queue", "quopri", "random", "re", "readline",
    "reprlib", "resource", "rlcompleter", "runpy", "sched", "secrets", "select",
    "selectors", "setuptools", "shelve", "shlex", "shutil", "signal", "site",
    "smtpd", "smtplib", "sndhdr", "socket", "socketserver", "spwd", "sqlite3",
    "sre_compile", "sre_constants", "sre_parse", "ssl", "stat", "statistics",
    "string", "stringprep", "struct", "subprocess", "sunau", "symbol", "symtable",
    "sys", "sysconfig", "syslog", "tabnanny", "tarfile", "telnetlib", "tempfile",
    "termios", "test", "textwrap", "this", "threading", "time", "timeit", "tkinter",
    "token", "tokenize", "tomllib", "trace", "traceback", "tracemalloc", "tty",
    "turtle", "turtledemo", "types", "typing", "unicodedata", "unittest", "urllib",
    "uu", "uuid", "venv", "warnings", "wave", "weakref", "webbrowser", "wheel",
    "winreg", "winsound", "wsgiref", "xdrlib", "xml", "xmlrpc", "zipapp", "zipfile",
    "zipimport", "zlib", "zoneinfo",
];

/// A top-level function whose parameters only `side` changed, as the merge
/// has them.
#[derive(Debug)]
struct PyModuleChange<'a> {
    name: &'a str,
    side: MergeSide,
    old: Vec<PyArg<'a>>,
    new: Vec<PyArg<'a>>,
}

impl<'a> PyModuleChange<'a> {
    /// The version index of the side that changed the parameters.
    fn changer(&self) -> usize {
        match self.side {
            MergeSide::Ours => OURS,
            MergeSide::Theirs => THEIRS,
        }
    }

    /// The parameters in version `v`.
    fn params(&self, v: usize) -> &[PyArg<'a>] {
        if v == MERGED || v == self.changer() {
            &self.new
        } else {
            &self.old
        }
    }

    /// Whether `call` fits the old parameters and has too few or too many
    /// arguments for the new ones.
    fn breaks(&self, call: &PyArgs) -> bool {
        call.keywords.is_empty()
            && py_fits(&self.old, call)
            && py_count(&self.old).accepts(call.positional)
            && !py_count(&self.new).accepts(call.positional)
    }
}

/// A call `a.run(..)` through a module.
#[derive(Debug)]
struct PyModuleCall<'a> {
    args: PyArgs<'a>,
    /// The start byte of `run`.
    at: usize,
    /// In a `try` or `with`.
    guarded: bool,
}

/// [`arity_mismatches`] for calls `a.run(1)` of a Python function through its
/// module. `out` holds this check's own findings from `earlier` on.
fn python_module_mismatches(files: &[FileAnalysis], earlier: usize, out: &mut Vec<Finding>) {
    for home in files.iter().filter(|f| py_readable(f)) {
        for change in py_module_changes(home).unwrap_or_default() {
            let (name, side) = (change.name, change.side);
            for (f, at) in py_stale_module_calls(files, home, &change).unwrap_or_default() {
                let repeated = out.iter().skip(earlier).any(|x| {
                    x.kind == FindingKind::ArityMismatch
                        && x.path.as_deref() == f.path
                        && x.symbol == name
                });
                if repeated {
                    continue;
                }
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::ArityMismatch,
                    symbol: name.to_string(),
                    side: Some(side),
                    message: format!(
                        "{} changed `{name}` to take {}, but {} added {} call{} with {} that \
                         the merge kept{}",
                        side.name(),
                        py_count(&change.new).describe("argument"),
                        side.other().name(),
                        at.len(),
                        plural(at.len()),
                        py_count(&change.old).describe("argument"),
                        line_list(f.src[MERGED], at.iter().copied()),
                    ),
                });
            }
        }
    }
}

/// The positional argument counts `params` accept.
fn py_count(params: &[PyArg]) -> Sig {
    let positional = || params.iter().filter(|p| p.positional);
    Sig::Known {
        min: positional().filter(|p| p.required).count(),
        max: Some(positional().count()),
    }
}

/// The undecorated top-level functions of `home` that no longer take some
/// number of arguments, after a change of exactly one side that the merge
/// kept. `None` if a version is unknown.
fn py_module_changes<'a>(home: &FileAnalysis<'a>) -> Option<Vec<PyModuleChange<'a>>> {
    let [base, ours, theirs, _] = home.src;
    if ours == base && theirs == base {
        return Some(Vec::new());
    }
    // Dropped before any other file is read.
    let trees = [
        home.tree(BASE)?,
        home.tree(OURS)?,
        home.tree(THEIRS)?,
        home.tree(MERGED)?,
    ];
    let [base, ours, theirs, merged] = &trees;
    let base = py_defs(base, home.src[BASE]);
    let ours = py_defs(ours, home.src[OURS]);
    let theirs = py_defs(theirs, home.src[THEIRS]);
    let merged = py_defs(merged, home.src[MERGED]);
    let mut out = Vec::new();
    for (&name, b) in &base {
        let (Some(o), Some(t), Some(m)) = (ours.get(name), theirs.get(name), merged.get(name))
        else {
            continue;
        };
        let (side, new) = match (o.params == b.params, t.params == b.params) {
            (false, true) => (MergeSide::Ours, o),
            (true, false) => (MergeSide::Theirs, t),
            _ => continue,
        };
        let decorated = [b, o, t, m]
            .iter()
            .any(|d| d.outer.kind() == "decorated_definition");
        let (old_count, new_count) = (py_count(&b.params), py_count(&new.params));
        let lost = (0..=b.params.len()).any(|n| old_count.accepts(n) && !new_count.accepts(n));
        if m.params == new.params && !decorated && lost {
            out.push(PyModuleChange {
                name,
                side,
                old: b.params.clone(),
                new: new.params.clone(),
            });
        }
    }
    Some(out)
}

/// The merged calls through the module `home` that `change` breaks: each file
/// with the start bytes of the names called. `None` if there are none, or if
/// the function may be something else or was already called wrongly.
fn py_stale_module_calls<'f, 'a>(
    files: &'f [FileAnalysis<'a>],
    home: &FileAnalysis<'a>,
    change: &PyModuleChange<'a>,
) -> Option<Vec<(&'f FileAnalysis<'a>, Vec<usize>)>> {
    let name = change.name;
    let python = || files.iter().filter(|f| f.lang == Language::Python);
    let mut stale = Vec::new();
    for f in python() {
        // Unknown calls silence only `f`.
        let calls = py_module_calls(files, f, home, MERGED, name).unwrap_or_default();
        let at: Vec<usize> = calls
            .iter()
            .filter(|c| !c.guarded && change.breaks(&c.args))
            .map(|c| c.at)
            .collect();
        if !at.is_empty() {
            stale.push((f, at));
        }
    }
    // Before the other versions are read.
    if stale.is_empty() || py_may_be_replaced(files, home, name) {
        return None;
    }
    for v in [BASE, OURS, THEIRS, MERGED] {
        py_calls_to(files, home, home, v, name)?;
    }
    for f in python() {
        for v in [BASE, OURS, THEIRS] {
            let fits = |args: &PyArgs| py_fits(change.params(v), args);
            let calls = py_module_calls(files, f, home, v, name);
            // The changing side may have the call elsewhere or by name.
            let compared = v == change.changer() && f.src[v] != f.src[MERGED];
            if compared && !py_calls_to(files, f, home, v, name)?.iter().all(fits) {
                return None;
            }
            match calls {
                Some(calls) if calls.iter().all(|c| fits(&c.args)) => {}
                None if !compared => stale.retain(|(s, _)| !std::ptr::eq(*s, f)),
                _ => return None,
            }
        }
    }
    Some(stale)
}

/// Whether a merged Python file may put something else in the place of the
/// function `name` of the module `home`: by `x.name = ..` or `setattr`, or as
/// a submodule of that name. Reads one tree at a time.
fn py_may_be_replaced(files: &[FileAnalysis], home: &FileAnalysis, name: &str) -> bool {
    let package = home.path.and_then(|p| p.strip_suffix("__init__.py"));
    files.iter().any(|f| {
        let src = f.src[MERGED];
        if f.lang != Language::Python || src.is_empty() {
            return false;
        }
        let below = package.and_then(|dir| f.path?.strip_prefix(dir));
        if below.is_some_and(|p| py_is_module_file(p, name)) {
            return true;
        }
        if !f.mentions(MERGED, name) {
            return false;
        }
        if !f.tree_ok(MERGED) || f.mentions(MERGED, "setattr") {
            return true;
        }
        let Some(tree) = f.tree(MERGED) else {
            return true;
        };
        let mut replaced = false;
        walk(&tree, |n| {
            replaced = replaced || py_replaces_member(n, name, src);
        });
        replaced
    })
}

/// Whether `path` is `module.py` or `module/__init__.py`.
fn py_is_module_file(path: &str, module: &str) -> bool {
    path.strip_prefix(module)
        .is_some_and(|rest| matches!(rest, ".py" | "/__init__.py"))
}

/// Whether `n` is an `x.name` that is assigned or deleted, for any `x` but
/// `self`.
fn py_replaces_member(n: Node, name: &str, src: &str) -> bool {
    let field = |field: &str| n.child_by_field_name(field).and_then(|c| text(c, src));
    n.kind() == "attribute"
        && field("attribute") == Some(name)
        && field("object") != Some("self")
        && py_is_target(n)
}

/// Whether a Python expression is assigned or deleted: the target of an
/// assignment, `for`, `with .. as` or `del`, also within a tuple or list.
/// The rules of `async_python`.
fn py_is_target(node: Node) -> bool {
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
            | "parenthesized_expression"
            | "type" => at = parent,
            // `type(x).name: T = f` is read as a type alias with a constraint.
            "constrained_type" if parent.named_child(0).is_some_and(|n| n.id() == at.id()) => {
                at = parent;
            }
            "assignment"
            | "augmented_assignment"
            | "for_statement"
            | "for_in_clause"
            | "type_alias_statement" => return is_field(parent, "left", at),
            "delete_statement" | "as_pattern_target" => return true,
            _ => return false,
        }
    }
    false
}

/// The import of a module by `import a` or `import a as m`.
struct PyModuleImport<'t, 'a> {
    /// `a` or `a as m`.
    item: Node<'t>,
    module: &'a str,
    /// The name it binds.
    local: &'a str,
    top_level: bool,
}

/// The imports of `home` as a module of one part in version `v` of `f`, whose
/// tree is `tree`. `None` if an import may or may not reach it.
fn py_module_imports<'t, 'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    tree: &'t Tree,
) -> Option<Vec<PyModuleImport<'t, 'a>>> {
    let src = f.src[v];
    let (path, home_path) = (f.path?, home.path?);
    let mut unsure = false;
    let mut out = Vec::new();
    walk(tree, |statement| {
        if statement.kind() != "import_statement" {
            return;
        }
        let mut c = statement.walk();
        for item in statement.children_by_field_name("name", &mut c) {
            let (module, local) = match item.kind() {
                "aliased_import" => (
                    item.child_by_field_name("name"),
                    item.child_by_field_name("alias"),
                ),
                _ => (Some(item), item.named_child(0)),
            };
            let (Some(module), Some(local)) = (module, local.and_then(|n| text(n, src))) else {
                unsure = true;
                continue;
            };
            let paths = py_module_paths(module, path, src).unwrap_or_default();
            if !paths.iter().any(|p| p == home_path) {
                continue;
            }
            match text(module, src) {
                Some(name)
                    if module.named_child_count() == 1 && py_reaches(files, f, home, v, module) =>
                {
                    out.push(PyModuleImport {
                        item,
                        module: name,
                        local,
                        top_level: statement.parent().is_some_and(|p| p.kind() == "module"),
                    });
                }
                _ => unsure = true,
            }
        }
    });
    (!unsure).then_some(out)
}

/// The calls in version `v` of `f` to the top-level function `name` of `home`
/// through its module, without those whose arguments are unknown. `None` when
/// the module's name or its `name` may mean something else there.
fn py_module_calls<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    name: &str,
) -> Option<Vec<PyModuleCall<'a>>> {
    let src = f.src[v];
    if std::ptr::eq(f, home) || f.lang != Language::Python || !f.mentions(v, name) {
        return Some(Vec::new());
    }
    if !f.tree_ok(v) {
        return None;
    }
    let tree = f.tree(v)?;
    let imports = py_module_imports(files, f, home, v, &tree)?;
    let import = match imports.as_slice() {
        [] => return Some(Vec::new()),
        [only] if only.top_level => only,
        _ => return None,
    };
    // `import a` may also mean an `a.py` next to a script.
    let another = files.iter().any(|m| {
        let is_module = |p: &str| {
            let mut starts = std::iter::once(0).chain(p.match_indices('/').map(|(i, _)| i + 1));
            starts.any(|i| {
                p.get(i..)
                    .is_some_and(|p| py_is_module_file(p, import.module))
            })
        };
        m.lang == Language::Python
            && !std::ptr::eq(m, home)
            && !m.src[v].is_empty()
            && m.path.is_some_and(is_module)
    });
    let replaces = |src: &str| PY_REPLACES.iter().any(|word| mentions(src, word));
    if another
        || PY_STDLIB.contains(&import.module)
        || replaces(src)
        || replaces(home.src[v])
        || mentions(src, "patch")
        || mentions(src, "TypeError")
    {
        return None;
    }
    let mut unsure = false;
    let mut found = Vec::new();
    walk(&tree, |n| match n.kind() {
        "wildcard_import" => unsure = true,
        "identifier" => {
            unsure = unsure
                || text(n, src) == Some(import.local)
                    && !import.item.byte_range().contains(&n.start_byte())
                    && !py_leaves_name(n);
        }
        "attribute" => {
            unsure = unsure || py_replaces_member(n, name, src);
            let (Some(object), Some(member), Some(call)) = (
                n.child_by_field_name("object"),
                n.child_by_field_name("attribute"),
                n.parent(),
            ) else {
                return;
            };
            let through = object.kind() == "identifier"
                && text(object, src) == Some(import.local)
                && text(member, src) == Some(name);
            if through && call.kind() == "call" && is_field(call, "function", n) {
                found.extend(py_known_args(call, src).map(|args| PyModuleCall {
                    args,
                    at: member.start_byte(),
                    guarded: py_is_guarded(call),
                }));
            }
        }
        _ => {}
    });
    (!unsure).then_some(found)
}

/// Whether the identifier `n` neither binds a variable of its name nor passes
/// it on: in `a.x`, `x.a`, `f(a=1)` and `from a import x`.
fn py_leaves_name(n: Node) -> bool {
    let Some(parent) = n.parent() else {
        return false;
    };
    match parent.kind() {
        "attribute" => true,
        "keyword_argument" => is_field(parent, "name", n),
        "dotted_name" => parent.parent().is_some_and(|s| {
            s.kind() == "import_from_statement" && is_field(s, "module_name", parent)
        }),
        _ => false,
    }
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
            let Some((callee, package, name_node)) = go_callee(func, src, go) else {
                return;
            };
            let Some(name) = text(name_node, src) else {
                return;
            };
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
                .push(((callee, package, name), n, name_node.start_byte()));
        }
        "short_var_declaration" => {
            if let Some(left) = node.child_by_field_name("left") {
                go_assigned_call(node, "right", go_operands(left).len(), src, go, out);
            }
        }
        "assignment_statement" => {
            let plain = node
                .child_by_field_name("operator")
                .is_some_and(|o| text(o, src) == Some("="));
            if let Some(left) = node.child_by_field_name("left").filter(|_| plain) {
                go_assigned_call(node, "right", go_operands(left).len(), src, go, out);
            }
        }
        "var_spec" => {
            let mut c = node.walk();
            let n = node.children_by_field_name("name", &mut c).count();
            go_assigned_call(node, "value", n, src, go, out);
        }
        "binary_expression" => {
            go_operand_call(node, "left", src, go, out);
            go_operand_call(node, "right", src, go, out);
        }
        "unary_expression" => {
            // `&f()` never compiles.
            let takes_a_value = node
                .child_by_field_name("operator")
                .is_some_and(|o| o.kind() != "&");
            if takes_a_value {
                go_operand_call(node, "operand", src, go, out);
            }
        }
        "function_declaration" if defs => {
            go_define(node, (Callee::Function, go.package), src, out);
            if let Some(name) = node.child_by_field_name("name").and_then(|n| text(n, src)) {
                let key = (Callee::Results, go.package, name);
                define(&mut out.defs, key, go_results(node));
            }
        }
        "method_declaration" | "method_elem" if defs => {
            go_define(node, (Callee::Method, Package::default()), src, out);
            let ty = go_method_type(node, src);
            let name = node.child_by_field_name("name").and_then(|n| text(n, src));
            if let (Some(ty), Some(name)) = (ty, name) {
                let key = (Callee::MethodResults(ty), go.package, name);
                define(&mut out.defs, key, go_results(node));
            }
        }
        "type_spec" | "type_alias" if defs => {
            let top_level = node
                .parent()
                .filter(|p| p.kind() == "type_declaration")
                .and_then(|p| p.parent())
                .is_some_and(|p| p.kind() == "source_file");
            let name = node.child_by_field_name("name").and_then(|n| text(n, src));
            if let Some(name) = name.filter(|_| top_level) {
                let plain = node.kind() == "type_spec"
                    && node.child_by_field_name("type_parameters").is_none();
                *out.go_types.entry((go.package, name)).or_default() += if plain { 1 } else { 2 };
            }
        }
        _ => {}
    }
}

/// What the `function` of a Go call names: how it is called, its package
/// (directory and name; the empty one for a method, matched by name only),
/// and the node of its name. `None` for a form not matched to definitions,
/// and for a function of a package outside the merge.
fn go_callee<'a, 't>(
    func: Node<'t>,
    src: &str,
    go: &GoFile<'a>,
) -> Option<(Callee<'a>, Package<'a>, Node<'t>)> {
    match func.kind() {
        "identifier" => Some((Callee::Function, go.package, func)),
        "selector_expression" => {
            let field = func.child_by_field_name("field")?;
            let operand = func
                .child_by_field_name("operand")
                .filter(|o| o.kind() == "identifier")
                .and_then(|o| text(o, src));
            match operand.and_then(|o| go.imports.get(o)) {
                // `pkg.F(..)`: a function of that package.
                Some(&Some(package)) => Some((Callee::Function, package, field)),
                // A package outside the merge: nothing to match.
                Some(None) => None,
                None => Some((Callee::Method, Package::default(), field)),
            }
        }
        _ => None,
    }
}

/// The expressions of a Go `expression_list`, comments dropped.
fn go_operands<'t>(list: Node<'t>) -> Vec<Node<'t>> {
    let mut c = list.walk();
    list.named_children(&mut c)
        .filter(|n| n.kind() != "comment")
        .collect()
}

/// Record the call that is all of the `right` field of `statement`, which
/// assigns to `n` variables.
fn go_assigned_call<'a>(
    statement: Node,
    right: &str,
    n: usize,
    src: &'a str,
    go: &GoFile<'a>,
    out: &mut Collected<'a>,
) {
    let Some(right) = statement.child_by_field_name(right) else {
        return;
    };
    if let &[call] = go_operands(right).as_slice() {
        go_used_call(call, n, src, go, out);
    }
}

/// Record the call that is all of the operand `field` of `expression`, maybe
/// in parentheses: it must have one result.
fn go_operand_call<'a>(
    expression: Node,
    field: &str,
    src: &'a str,
    go: &GoFile<'a>,
    out: &mut Collected<'a>,
) {
    let Some(mut operand) = expression.child_by_field_name(field) else {
        return;
    };
    while operand.kind() == "parenthesized_expression" {
        let &[inner] = go_operands(operand).as_slice() else {
            return;
        };
        operand = inner;
    }
    if let Some(at) = go_used_call(operand, 1, src, go, out) {
        out.operands.push(at);
    }
}

/// Record `call`, if it is a call, as one whose use takes `n` results: of a
/// function in `calls`, and of a method of a variable, whose type is not
/// looked up here, in `method_calls`. Returns the start byte of the name it
/// recorded.
fn go_used_call<'a>(
    call: Node,
    n: usize,
    src: &'a str,
    go: &GoFile<'a>,
    out: &mut Collected<'a>,
) -> Option<usize> {
    if call.kind() != "call_expression" {
        return None;
    }
    let func = call.child_by_field_name("function")?;
    let (callee, package, name_node) = go_callee(func, src, go)?;
    let name = text(name_node, src)?;
    let at = name_node.start_byte();
    if callee == Callee::Function {
        out.calls.push(((Callee::Results, package, name), n, at));
    } else if func
        .child_by_field_name("operand")
        .is_some_and(|o| o.kind() == "identifier")
    {
        out.method_calls.push((name, n, at));
    } else {
        return None;
    }
    Some(at)
}

/// The type `T` of a Go `method_declaration` with the receiver `T` or `*T`;
/// `None` for a generic one and for the method of an interface.
fn go_method_type<'a>(method: Node, src: &'a str) -> Option<&'a str> {
    let &[param] = go_operands(method.child_by_field_name("receiver")?).as_slice() else {
        return None;
    };
    let ty = go_pointee(param.child_by_field_name("type")?)?;
    (ty.kind() == "type_identifier").then(|| text(ty, src))?
}

/// The `T` of a Go type `*T`, any other type as it is.
fn go_pointee(ty: Node) -> Option<Node> {
    if ty.kind() != "pointer_type" {
        return Some(ty);
    }
    match go_operands(ty).as_slice() {
        &[pointee] => Some(pointee),
        _ => None,
    }
}

/// Add to the `calls` of `c` its `method_calls` that surely reach one of
/// `methods`, the methods whose results changed.
fn go_method_calls<'a>(
    tree: &Tree,
    src: &'a str,
    go: &GoFile<'a>,
    methods: &HashSet<Key<'a>>,
    c: &mut Collected<'a>,
) {
    let names: HashSet<&str> = methods.iter().map(|key| key.2).collect();
    // Each variable of a function is looked up once.
    let mut receivers: HashMap<(usize, &str), Option<GoReceiver>> = HashMap::new();
    for &(name, n, at) in c.method_calls.iter().filter(|call| names.contains(call.0)) {
        let operand = tree
            .root_node()
            .descendant_for_byte_range(at, at + name.len())
            .and_then(|field| field.parent())
            .and_then(|selector| selector.child_by_field_name("operand"));
        let Some(operand) = operand else { continue };
        let Some(region) = ancestor(operand, &["function_declaration", "method_declaration"])
        else {
            continue; // At package level.
        };
        let Some(variable) = text(operand, src) else {
            continue;
        };
        let receiver = receivers
            .entry((region.start_byte(), variable))
            .or_insert_with(|| go_receiver_type(region, variable, src, go));
        let Some((scope, package, ty)) = receiver else {
            continue;
        };
        let key = (Callee::MethodResults(ty), *package, name);
        if scope.contains(&at) && methods.contains(&key) {
            c.calls.push((key, n, at));
        }
    }
}

/// Where a Go variable is in scope, and the package and name of its type `T`
/// or `*T`.
type GoReceiver<'a> = (Range<usize>, Package<'a>, &'a str);

/// The type of `variable` in the function `region`, if that binds the name
/// once and plainly tells the type, one of a package of the merge.
fn go_receiver_type<'a>(
    region: Node,
    variable: &str,
    src: &'a str,
    go: &GoFile<'a>,
) -> Option<GoReceiver<'a>> {
    let mut binding = None;
    let mut local_types: Vec<&str> = Vec::new();
    let mut cursor = region.walk();
    'walk: loop {
        let node = cursor.node();
        match node.kind() {
            "identifier" if text(node, src) == Some(variable) => {
                if let Some(scope) = go_shadow(node) {
                    if binding.is_some() {
                        return None; // Bound twice.
                    }
                    binding = Some((node.parent()?, scope));
                }
            }
            "type_spec" | "type_alias" => {
                local_types.push(text(node.child_by_field_name("name")?, src)?);
            }
            _ => {}
        }
        if cursor.goto_first_child() || cursor.goto_next_sibling() {
            continue;
        }
        loop {
            if !cursor.goto_parent() {
                break 'walk;
            }
            if cursor.goto_next_sibling() {
                break;
            }
        }
    }
    let (binder, scope) = binding?;
    let ty = go_pointee(go_bound_type(binder)?)?;
    match ty.kind() {
        "qualified_type" => {
            let package = text(ty.child_by_field_name("package")?, src)?;
            let package = (*go.imports.get(package)?)?;
            Some((scope, package, text(ty.child_by_field_name("name")?, src)?))
        }
        "type_identifier" => {
            let name = text(ty, src)?;
            // A type parameter or a local type may hide the package's type.
            let hidden = local_types.contains(&name)
                || region.child_by_field_name("type_parameters").is_some()
                || (region.kind() == "method_declaration" && go_method_type(region, src).is_none());
            (!hidden).then_some((scope, go.package, name))
        }
        _ => None,
    }
}

/// The type that the Go declaration around a bound name gives it: the one
/// written, or that of its one value `T{..}` or `&T{..}` (then `T`).
fn go_bound_type(binder: Node) -> Option<Node> {
    let values = match binder.kind() {
        "parameter_declaration" => return binder.child_by_field_name("type"),
        "var_spec" => {
            if let Some(ty) = binder.child_by_field_name("type") {
                return Some(ty);
            }
            let mut c = binder.walk();
            if binder.children_by_field_name("name", &mut c).count() != 1 {
                return None;
            }
            binder.child_by_field_name("value")?
        }
        "expression_list" => {
            let statement = binder
                .parent()
                .filter(|s| s.kind() == "short_var_declaration")?;
            if go_operands(binder).len() != 1 {
                return None;
            }
            statement.child_by_field_name("right")?
        }
        _ => return None,
    };
    let &[mut value] = go_operands(values).as_slice() else {
        return None;
    };
    if value.kind() == "unary_expression" {
        value
            .child_by_field_name("operator")
            .filter(|o| o.kind() == "&")?;
        value = value.child_by_field_name("operand")?;
    }
    if value.kind() != "composite_literal" {
        return None;
    }
    // `K{..}` and `a.K{..}`; a literal has no pointer type.
    value.child_by_field_name("type")
}

/// How many results the Go function `func` returns, as a signature.
fn go_results(func: Node) -> Sig {
    let n = match func.child_by_field_name("result") {
        None => 0,
        Some(list) if list.kind() == "parameter_list" => {
            let results = go_param_list(list);
            if results.iter().any(|r| r.role != ParamRole::Required) {
                return Sig::Unknown;
            }
            results.len()
        }
        Some(_) => 1,
    };
    Sig::Known {
        min: n,
        max: Some(n),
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

/// The directory of the Go file at `path`: `""` at the root and for a file
/// without a path (a one-file check).
fn go_dir(path: Option<&str>) -> &str {
    path.and_then(|p| p.rsplit_once('/'))
        .map_or("", |(dir, _)| dir)
}

/// The Go packages of the merge in version `v`, by directory. Files
/// without a path (a one-file check) are left out; files at the root have
/// the directory `""`, which only a `go.mod` can name (see
/// [`go_import_target`]).
fn go_packages<'a>(files: &[FileAnalysis<'a>], v: usize) -> Packages<'a> {
    let mut out: Packages = HashMap::new();
    for f in files.iter().filter(|f| family(f.lang) == Some(Family::Go)) {
        if f.path.is_none() {
            continue;
        }
        let dir = go_dir(f.path);
        let Some(tree) = f.tree(v) else {
            out.insert(dir, None); // It may be any package.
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

/// What a Go file's calls resolve against: its own package (its directory
/// and `package` name), and the names its imports bind, each with the package of the merge it imports
/// (`None`: a package outside the merge).
#[derive(Debug, Default)]
struct GoFile<'a> {
    package: Package<'a>,
    imports: HashMap<&'a str, Option<Package<'a>>>,
}

fn go_file<'a>(
    root: Node,
    src: &'a str,
    path: Option<&'a str>,
    packages: &GoPackages<'a, '_>,
) -> GoFile<'a> {
    let mut out = GoFile {
        package: Package {
            name: go_package_name(root, src).unwrap_or(""),
            dir: go_dir(path),
        },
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
                None => package.map(|p| p.name).or_else(|| go_import_name(path)),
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
fn go_import_target<'a>(path: &str, packages: &GoPackages<'a, '_>) -> Option<Package<'a>> {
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
        let (&dir, &name) = packages.dirs.get_key_value(target.as_str())?;
        return Some(Package { name: name?, dir });
    }
    let mut found = None;
    for (&dir, &name) in &packages.dirs {
        let tail = !dir.is_empty()
            && path.len() >= dir.len()
            && path.ends_with(dir)
            && (path.len() == dir.len() || path.as_bytes()[path.len() - dir.len() - 1] == b'/');
        if tail {
            if found.is_some() {
                return None; // Two directories match: ambiguous.
            }
            found = Some(Package { name: name?, dir });
        }
    }
    found
}

fn go_define<'a>(
    node: Node,
    (callee, package): (Callee<'a>, Package<'a>),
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

// ---------------------------------------------------------------- Java

/// The name constructors are kept under among a type's members.
const JAVA_INIT: &str = "<init>";

/// Lombok annotations that generate constructors.
const LOMBOK_CONSTRUCTORS: &[&str] = &[
    "Data",
    "Value",
    "Builder",
    "SuperBuilder",
    "AllArgsConstructor",
    "RequiredArgsConstructor",
    "NoArgsConstructor",
    "StandardException",
];

/// Methods every type inherits from `Object`.
const JAVA_OBJECT_METHODS: &[&str] = &[
    "equals",
    "hashCode",
    "toString",
    "getClass",
    "notify",
    "notifyAll",
    "wait",
    "clone",
    "finalize",
];

/// Methods every enum has besides those.
const JAVA_ENUM_METHODS: &[&str] = &[
    "name",
    "ordinal",
    "compareTo",
    "valueOf",
    "values",
    "getDeclaringClass",
    "describeConstable",
];

/// The argument counts the overloads of one name accept together.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct JavaCounts {
    /// Exact counts, all below `from`, so that equal sets compare equal.
    fixed: BTreeSet<usize>,
    /// Every count from here on, by a varargs overload.
    from: Option<usize>,
}

impl JavaCounts {
    /// Add an overload with `n` parameters before its varargs one, if any.
    fn add(&mut self, n: usize, varargs: bool) {
        if varargs {
            let from = self.from.map_or(n, |f| f.min(n));
            self.from = Some(from);
            self.fixed.retain(|&x| x < from);
        } else if !matches!(self.from, Some(f) if n >= f) {
            self.fixed.insert(n);
        }
    }

    fn accepts(&self, n: usize) -> bool {
        self.fixed.contains(&n) || matches!(self.from, Some(f) if n >= f)
    }

    /// `1 argument`, `1 or 3 arguments`, `0 or at least 2 arguments`.
    fn describe(&self) -> String {
        let mut parts: Vec<String> = self.fixed.iter().map(usize::to_string).collect();
        parts.extend(self.from.map(|f| format!("at least {f}")));
        let last = parts.pop().unwrap_or_default();
        if parts.is_empty() {
            let n = self.from.or(self.fixed.first().copied()).unwrap_or(0);
            return format!("{last} argument{}", plural(n));
        }
        format!("{} or {last} arguments", parts.join(", "))
    }
}

/// Which subtypes inherit a method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum JavaReach {
    /// None: `private`, or `static` in an interface.
    Own,
    /// Those of the same package.
    Package,
    All,
}

/// The overloads of one name that a type declares.
#[derive(Debug)]
struct JavaMember {
    /// `None` if one of them can't be read.
    counts: Option<JavaCounts>,
    /// The narrowest reach of any of them.
    reach: JavaReach,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JavaKind {
    Class,
    Enum,
    Record,
    Interface,
}

#[derive(Debug)]
struct JavaType<'a> {
    /// Empty for an anonymous class.
    name: &'a str,
    /// `Outer.Inner`.
    path: String,
    kind: JavaKind,
    /// The path names this type alone, in every version: false for an
    /// anonymous class, a type inside one, and a path declared twice.
    known: bool,
    top_level: bool,
    /// The type whose body it is in.
    outer: Option<usize>,
    /// Where its declaration starts.
    at: usize,
    /// Where its simple name reaches it.
    scope: Range<usize>,
    /// Superclass and interfaces; `None` for a form not read.
    supers: Vec<Option<&'a str>>,
    members: HashMap<&'a str, JavaMember>,
}

impl<'a> JavaType<'a> {
    /// Add an overload; `params` as [`java_params`] reads them.
    fn add(&mut self, name: &'a str, params: Option<(usize, bool)>, reach: JavaReach) {
        let member = self.members.entry(name).or_insert_with(|| JavaMember {
            counts: Some(JavaCounts::default()),
            reach,
        });
        member.reach = member.reach.min(reach);
        match (params, &mut member.counts) {
            (Some((n, varargs)), Some(counts)) => counts.add(n, varargs),
            _ => member.counts = None,
        }
    }

    /// The first supertype named, `None` for a form not read. The grammar
    /// puts `extends` first; an interface has no constructor to match.
    fn superclass(&self) -> Option<&'a str> {
        *self.supers.first()?
    }
}

/// What a Java call names.
#[derive(Debug, Clone, Copy)]
enum JavaCallee<'a> {
    /// `k(..)`
    Bare(&'a str),
    /// `this.k(..)`
    This(&'a str),
    /// `X.k(..)`: the type or variable, the method.
    Static(&'a str, &'a str),
    /// `this.x.k(..)`: the field, the method.
    Field(&'a str, &'a str),
    /// `new K(..)`
    New(&'a str),
    /// `this(..)`, or an enum constant: a constructor of the type around it.
    Own,
    /// `super(..)`: a constructor of the superclass of the type around it.
    Super,
}

#[derive(Debug)]
struct JavaCall<'a> {
    callee: JavaCallee<'a>,
    args: usize,
    at: usize,
    /// The type whose body it is in.
    within: usize,
}

/// A declaration of a variable.
#[derive(Debug)]
struct JavaBinding<'a> {
    /// The simple name of its type; `None` if not written or another form.
    ty: Option<&'a str>,
    /// Where its declaration starts.
    at: usize,
    /// Where its name reaches it, unless a smaller scope hides it.
    /// [`JAVA_ANYWHERE`] if that is not worked out.
    scope: Range<usize>,
    /// The type whose body it is in.
    within: Option<usize>,
    is_field: bool,
}

/// The scope of a pattern variable, which follows the flow of the code.
const JAVA_ANYWHERE: Range<usize> = 0..usize::MAX;

/// A part of a file that variables are declared in.
struct JavaScope {
    range: Range<usize>,
    /// The parameters directly in it are the components of a record.
    is_record: bool,
}

/// What one version of one Java file declares and calls.
#[derive(Debug, Default)]
struct JavaFile<'a> {
    package: Option<&'a str>,
    /// Single-type imports: simple name to package, `None` if ambiguous.
    imports: HashMap<&'a str, Option<&'a str>>,
    type_params: HashSet<&'a str>,
    /// Fields, locals, parameters and pattern variables, and what a static
    /// import may bind.
    variables: HashSet<&'a str>,
    /// The declarations of each variable, but not the static imports.
    bindings: HashMap<&'a str, Vec<JavaBinding<'a>>>,
    types: Vec<JavaType<'a>>,
    by_name: HashMap<&'a str, Vec<usize>>,
    calls: Vec<JavaCall<'a>>,
}

impl<'a> JavaFile<'a> {
    /// The type name of the variable that `name` (`this.name` if `this`)
    /// means at `call`, and where it is declared, if both are certain.
    fn variable(&self, name: &str, call: &JavaCall, this: bool) -> Option<(&'a str, usize)> {
        let bindings = self.bindings.get(name)?;
        let found = if this {
            let mut fields = bindings
                .iter()
                .filter(|b| b.is_field && b.within == Some(call.within));
            let field = fields.next()?;
            if fields.next().is_some() {
                return None;
            }
            field
        } else {
            if bindings.iter().any(|b| b.scope == JAVA_ANYWHERE) {
                return None;
            }
            let reaching = || bindings.iter().filter(|b| b.scope.contains(&call.at));
            let nearest = reaching().min_by_key(|b| b.scope.len())?;
            let tied = reaching().filter(|b| b.scope.len() == nearest.scope.len());
            // A type in between may inherit another variable of that name.
            if tied.count() > 1 || nearest.within != Some(call.within) {
                return None;
            }
            nearest
        };
        Some((found.ty?, found.at))
    }
}

/// A type: its file (an index among the Java files), its index there.
type JavaTypeId = (usize, usize);

/// One version of all Java files of the merge.
struct JavaVersion<'a> {
    files: Vec<JavaFile<'a>>,
    /// Top-level types by package and name.
    top: HashMap<(&'a str, &'a str), Vec<JavaTypeId>>,
}

/// A call to a changed overload set.
struct JavaHit<'c, C> {
    change: &'c C,
    args: usize,
    at: usize,
    /// It is `x.k(..)` or `this.x.k(..)` with a variable `x`.
    on_variable: bool,
}

/// Which type's `k` a call of `k` on some type reaches.
enum JavaOwner {
    Found(JavaTypeId),
    NotFound,
    /// It may be inherited from a type not seen, or overloaded across types.
    Unknown,
}

impl<'a> JavaVersion<'a> {
    /// `None` if a file has no tree or a syntax error.
    fn new(files: &[&FileAnalysis<'a>], v: usize) -> Option<Self> {
        let files = files
            .iter()
            .map(|f| java_file(&*f.tree(v)?, f.src[v]))
            .collect::<Option<Vec<_>>>()?;
        let mut top: HashMap<_, Vec<_>> = HashMap::new();
        for (i, f) in files.iter().enumerate() {
            let Some(package) = f.package else { continue };
            for (t, ty) in f.types.iter().enumerate().filter(|(_, ty)| ty.top_level) {
                top.entry((package, ty.name)).or_default().push((i, t));
            }
        }
        Some(JavaVersion { files, top })
    }

    fn ty(&self, (file, t): JavaTypeId) -> Option<&JavaType<'a>> {
        self.files.get(file)?.types.get(t)
    }

    /// The readable overload sets: (file, type path, member) to (the name a
    /// call uses, the counts).
    fn members(&self) -> HashMap<(usize, &str, &'a str), (&'a str, &JavaCounts)> {
        let mut out = HashMap::new();
        for (i, f) in self.files.iter().enumerate() {
            for ty in f.types.iter().filter(|ty| ty.known) {
                for (&name, member) in &ty.members {
                    let symbol = if name == JAVA_INIT { ty.name } else { name };
                    if let Some(counts) = &member.counts {
                        out.insert((i, ty.path.as_str(), name), (symbol, counts));
                    }
                }
            }
        }
        out
    }

    /// The type of the merge that the simple name `name` means at `at` in
    /// `file`, if that is certain.
    fn resolve(&self, file: usize, name: &str, at: usize) -> Option<JavaTypeId> {
        let f = self.files.get(file)?;
        if f.type_params.contains(name) {
            return None;
        }
        if let Some(declared) = f.by_name.get(name) {
            let &[t] = declared.as_slice() else {
                return None;
            };
            let ty = f.types.get(t)?;
            return ty.scope.contains(&at).then_some((file, t));
        }
        let package = match f.imports.get(name) {
            Some(&package) => package?,
            None => f.package?,
        };
        match self.top.get(&(package, name))?.as_slice() {
            &[id] => Some(id),
            _ => None,
        }
    }

    /// The type that declares the `member` of `start`: itself or a supertype.
    fn owner(&self, start: JavaTypeId, member: &str) -> JavaOwner {
        let Some(ty) = self.ty(start).filter(|ty| ty.known) else {
            return JavaOwner::Unknown;
        };
        if member == JAVA_INIT {
            return if ty.members.contains_key(member) {
                JavaOwner::Found(start)
            } else {
                JavaOwner::NotFound
            };
        }
        if JAVA_OBJECT_METHODS.contains(&member)
            || (ty.kind == JavaKind::Enum && JAVA_ENUM_METHODS.contains(&member))
        {
            return JavaOwner::Unknown;
        }
        let package = |id: JavaTypeId| self.files.get(id.0).and_then(|f| f.package);
        let mut owner = JavaOwner::NotFound;
        let mut seen = HashSet::from([start]);
        let mut todo = vec![start];
        while let Some(id) = todo.pop() {
            let Some(ty) = self.ty(id).filter(|ty| ty.known) else {
                return JavaOwner::Unknown;
            };
            if let Some(m) = ty.members.get(member) {
                let inherited = match m.reach {
                    JavaReach::Own => false,
                    JavaReach::Package => package(id) == package(start),
                    JavaReach::All => true,
                };
                if (id != start && !inherited) || matches!(owner, JavaOwner::Found(_)) {
                    return JavaOwner::Unknown;
                }
                owner = JavaOwner::Found(id);
            }
            for name in &ty.supers {
                let Some(up) = name.and_then(|name| self.resolve(id.0, name, ty.at)) else {
                    return JavaOwner::Unknown;
                };
                if seen.insert(up) {
                    todo.push(up);
                }
            }
        }
        owner
    }

    /// Whether the type `t` of `file` and the types around it certainly
    /// inherit no nested type `name`, which would hide other types `name`.
    fn inherits_no_type(&self, file: usize, t: usize, name: &str) -> bool {
        let mut seen = HashSet::new();
        // Each type, and whether it is a supertype.
        let mut todo = Vec::new();
        let mut around = Some(t);
        while let Some(t) = around {
            todo.push(((file, t), false));
            around = self.ty((file, t)).and_then(|ty| ty.outer);
        }
        while let Some((id, inherited)) = todo.pop() {
            if !seen.insert((id, inherited)) {
                continue;
            }
            let Some(ty) = self.ty(id).filter(|ty| ty.known) else {
                return false;
            };
            let declares = || {
                let f = self.files.get(id.0)?;
                let mut named = f.by_name.get(name)?.iter();
                named.find(|&&n| f.types.get(n).is_some_and(|n| n.outer == Some(id.1)))
            };
            if inherited && declares().is_some() {
                return false;
            }
            for up in &ty.supers {
                let Some(up) = up.and_then(|up| self.resolve(id.0, up, ty.at)) else {
                    return false;
                };
                todo.push((up, true));
            }
        }
        true
    }

    /// The type and member that `x.member(..)` or `this.x.member(..)` runs,
    /// for a variable `x`.
    fn variable_target(
        &self,
        file: usize,
        call: &JavaCall<'a>,
        (x, this): (&str, bool),
        member: &'a str,
    ) -> Option<(JavaTypeId, &'a str)> {
        let f = self.files.get(file)?;
        let (ty, at) = f.variable(x, call, this)?;
        let start = self.resolve(file, ty, at)?;
        let JavaOwner::Found(id) = self.owner(start, member) else {
            return None;
        };
        // A call of a method out of reach never compiled.
        let visible = match self.ty(id)?.members.get(member)?.reach {
            JavaReach::Own => id.0 == file,
            JavaReach::Package => id.0 == file || self.files.get(id.0)?.package == f.package,
            JavaReach::All => true,
        };
        (visible && self.inherits_no_type(file, call.within, ty)).then_some((id, member))
    }

    /// The type and member that `call` in `file` runs, if that is certain.
    fn target(&self, file: usize, call: &JavaCall<'a>) -> Option<(JavaTypeId, &'a str)> {
        let (start, member) = match call.callee {
            JavaCallee::Bare(name) => {
                let mut t = call.within;
                loop {
                    match self.owner((file, t), name) {
                        JavaOwner::Found(id) => return Some((id, name)),
                        JavaOwner::NotFound => t = self.ty((file, t))?.outer?,
                        JavaOwner::Unknown => return None,
                    }
                }
            }
            JavaCallee::This(name) => ((file, call.within), name),
            JavaCallee::Static(ty, name) => {
                if self.files.get(file)?.variables.contains(ty) {
                    return self.variable_target(file, call, (ty, false), name);
                }
                (self.resolve(file, ty, call.at)?, name)
            }
            JavaCallee::Field(x, name) => {
                return self.variable_target(file, call, (x, true), name);
            }
            JavaCallee::New(ty) => (self.resolve(file, ty, call.at)?, JAVA_INIT),
            JavaCallee::Own => ((file, call.within), JAVA_INIT),
            JavaCallee::Super => {
                // As the `extends` clause sees it: a type nested in the
                // subclass is not in scope there.
                let ty = self.ty((file, call.within))?;
                (self.resolve(file, ty.superclass()?, ty.at)?, JAVA_INIT)
            }
        };
        match self.owner(start, member) {
            JavaOwner::Found(id) => Some((id, member)),
            _ => None,
        }
    }

    /// The calls of `file` to one of the overload sets in `changed`.
    fn calls_to<'c, C>(
        &'c self,
        file: usize,
        symbols: &HashSet<&str>,
        changed: &'c BTreeMap<(usize, &'c str, &'c str), C>,
    ) -> Vec<JavaHit<'c, C>> {
        let Some(f) = self.files.get(file) else {
            return Vec::new();
        };
        f.calls
            .iter()
            .filter(|call| {
                let symbol = match call.callee {
                    JavaCallee::Bare(name)
                    | JavaCallee::This(name)
                    | JavaCallee::Static(_, name)
                    | JavaCallee::Field(_, name)
                    | JavaCallee::New(name) => Some(name),
                    JavaCallee::Own => f.types.get(call.within).map(|ty| ty.name),
                    JavaCallee::Super => f.types.get(call.within).and_then(JavaType::superclass),
                };
                symbol.is_some_and(|s| symbols.contains(s))
            })
            .filter_map(|call| {
                let (id, member) = self.target(file, call)?;
                let change = changed.get(&(id.0, self.ty(id)?.path.as_str(), member))?;
                Some(JavaHit {
                    change,
                    args: call.args,
                    at: call.at,
                    on_variable: match call.callee {
                        JavaCallee::Static(x, _) => f.variables.contains(x),
                        JavaCallee::Field(..) => true,
                        _ => false,
                    },
                })
            })
            .collect()
    }
}

/// An overload set that exactly one side changed.
struct JavaChange<'v> {
    /// Its place among the changes.
    index: usize,
    symbol: &'v str,
    side: MergeSide,
    old: &'v JavaCounts,
    new: &'v JavaCounts,
}

/// [`arity_mismatches`] for the Java files of the merge.
fn java_mismatches(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = files.iter().filter(|f| f.lang.name() == "java").collect();
    if files.is_empty() {
        return;
    }
    let (Some(base), Some(ours), Some(theirs)) = (
        JavaVersion::new(&files, BASE),
        JavaVersion::new(&files, OURS),
        JavaVersion::new(&files, THEIRS),
    ) else {
        return; // A version can't be read: report nothing.
    };

    let (in_ours, in_theirs) = (ours.members(), theirs.members());
    let mut changed: BTreeMap<(usize, &str, &str), JavaChange> = BTreeMap::new();
    for (key, (symbol, old)) in base.members() {
        let (Some(&(_, o)), Some(&(_, t))) = (in_ours.get(&key), in_theirs.get(&key)) else {
            continue;
        };
        let (side, new) = match (o != old, t != old) {
            (true, false) => (MergeSide::Ours, o),
            (false, true) => (MergeSide::Theirs, t),
            _ => continue,
        };
        let change = JavaChange {
            index: 0,
            symbol,
            side,
            old,
            new,
        };
        changed.insert(key, change);
    }
    if changed.is_empty() {
        return;
    }
    let Some(merged) = JavaVersion::new(&files, MERGED) else {
        return;
    };
    let in_merged = merged.members();
    changed.retain(|key, c| in_merged.get(key).is_some_and(|&(_, m)| m == c.new));
    for (i, c) in changed.values_mut().enumerate() {
        c.index = i;
    }
    let symbols: HashSet<&str> = changed.values().map(|c| c.symbol).collect();

    // Every existing call must fit the signature its author saw.
    let mut fits = vec![true; changed.len()];
    for (version, side) in [
        (&base, None),
        (&ours, Some(MergeSide::Ours)),
        (&theirs, Some(MergeSide::Theirs)),
    ] {
        for file in 0..files.len() {
            for hit in version.calls_to(file, &symbols, &changed) {
                let c = hit.change;
                let sig = if side == Some(c.side) { c.new } else { c.old };
                fits[c.index] &= sig.accepts(hit.args);
            }
        }
    }

    for (file, f) in files.iter().enumerate() {
        let mut stale: Vec<Vec<JavaHit<_>>> = changed.values().map(|_| Vec::new()).collect();
        for hit in merged.calls_to(file, &symbols, &changed) {
            let c = hit.change;
            if fits[c.index] && c.old.accepts(hit.args) && !c.new.accepts(hit.args) {
                stale[c.index].push(hit);
            }
        }
        for (c, hits) in changed.values().zip(&stale) {
            let extra = hits.len();
            if extra == 0 {
                continue;
            }
            // The name alone may be that of another type's method.
            let lines = if hits.iter().any(|hit| hit.on_variable) {
                line_list(f.src[MERGED], hits.iter().map(|hit| hit.at))
            } else {
                String::new()
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::ArityMismatch,
                symbol: c.symbol.to_string(),
                side: Some(c.side),
                message: format!(
                    "{} changed `{}` to take {}, but {} added {extra} call{} with {} that \
                     the merge kept{lines}",
                    c.side.name(),
                    c.symbol,
                    c.new.describe(),
                    c.side.other().name(),
                    plural(extra),
                    c.old.describe(),
                ),
            });
        }
    }
}

/// Read one version of a Java file; `None` if it has a syntax error.
fn java_file<'a>(tree: &Tree, src: &'a str) -> Option<JavaFile<'a>> {
    if tree.root_node().has_error() {
        return None;
    }
    let mut out = JavaFile::default();
    // The types around the current node, innermost last: end byte, index.
    let mut around: Vec<(usize, usize)> = Vec::new();
    // The scopes around it, or that it is, innermost last.
    let mut scopes: Vec<JavaScope> = Vec::new();
    walk(tree, |node| {
        while around.last().is_some_and(|a| node.start_byte() >= a.0) {
            around.pop();
        }
        while scopes
            .last()
            .is_some_and(|s| node.start_byte() >= s.range.end)
        {
            scopes.pop();
        }
        scopes.extend(java_scope(node));
        let within = around.last().map(|a| a.1);
        if let Some(t) = java_type(node, src, within, &mut out) {
            around.push((node.end_byte(), t));
            return;
        }
        java_node(node, src, within, &mut out);
        java_bind(node, src, within, scopes.last(), &mut out);
    });
    // A path declared twice names neither.
    let mut paths: HashMap<&str, usize> = HashMap::new();
    for ty in &out.types {
        *paths.entry(ty.path.as_str()).or_default() += 1;
    }
    let twice: Vec<bool> = out
        .types
        .iter()
        .map(|ty| paths.get(ty.path.as_str()) != Some(&1))
        .collect();
    for (ty, twice) in out.types.iter_mut().zip(twice) {
        ty.known &= !twice;
        let implicit = matches!(ty.kind, JavaKind::Class | JavaKind::Enum);
        if implicit && !ty.members.contains_key(JAVA_INIT) {
            ty.add(JAVA_INIT, Some((0, false)), JavaReach::Own);
        }
    }
    Some(out)
}

/// Record `node` if it declares a type or is the body of an anonymous class;
/// its index.
fn java_type<'a>(
    node: Node,
    src: &'a str,
    outer: Option<usize>,
    out: &mut JavaFile<'a>,
) -> Option<usize> {
    let kind = match node.kind() {
        "class_declaration" => JavaKind::Class,
        "enum_declaration" => JavaKind::Enum,
        "record_declaration" => JavaKind::Record,
        "interface_declaration" | "annotation_type_declaration" => JavaKind::Interface,
        "class_body"
            if node.parent().is_some_and(|p| {
                matches!(p.kind(), "object_creation_expression" | "enum_constant")
            }) =>
        {
            out.types.push(JavaType {
                name: "",
                path: "?".to_string(),
                kind: JavaKind::Class,
                known: false,
                top_level: false,
                outer,
                at: node.start_byte(),
                scope: 0..0,
                supers: Vec::new(),
                members: HashMap::new(),
            });
            return Some(out.types.len() - 1);
        }
        _ => return None,
    };
    let name = text(node.child_by_field_name("name")?, src)?;
    let parent = node.parent()?;
    let scope = match parent.kind() {
        "program" | "class_body" | "interface_body" | "annotation_type_body" | "enum_body" => {
            parent.byte_range()
        }
        "enum_body_declarations" => parent.parent()?.byte_range(),
        // A local class, from its declaration on.
        _ => node.start_byte()..parent.end_byte(),
    };
    let around = outer.and_then(|t| out.types.get(t));
    let mut ty = JavaType {
        name,
        path: around.map_or_else(|| name.to_string(), |o| format!("{}.{name}", o.path)),
        kind,
        known: around.map_or(true, |o| o.known),
        top_level: parent.kind() == "program",
        outer,
        at: node.start_byte(),
        scope,
        supers: Vec::new(),
        members: HashMap::new(),
    };
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "superclass" | "super_interfaces" | "extends_interfaces" => {
                java_supers(child, src, &mut ty.supers);
            }
            "modifiers" if java_generates_constructors(child, src) => {
                ty.add(JAVA_INIT, None, JavaReach::Own);
            }
            "formal_parameters" => {
                ty.add(JAVA_INIT, java_params(child), JavaReach::Own);
                let mut cursor = child.walk();
                for component in child.named_children(&mut cursor) {
                    if let Some(name) = java_param_name(component, src) {
                        ty.add(name, Some((0, false)), JavaReach::All);
                    }
                }
            }
            _ => {}
        }
    }
    out.types.push(ty);
    let t = out.types.len() - 1;
    out.by_name.entry(name).or_default().push(t);
    Some(t)
}

/// The scope that `node` is for the variables declared directly in it.
fn java_scope(node: Node) -> Option<JavaScope> {
    let end = match node.kind() {
        "class_body"
        | "interface_body"
        | "annotation_type_body"
        | "enum_body"
        | "record_declaration"
        | "method_declaration"
        | "constructor_declaration"
        | "constructor_body"
        | "lambda_expression"
        | "block"
        | "switch_block"
        | "for_statement"
        | "catch_clause" => node.end_byte(),
        // A resource does not reach `catch` and `finally`.
        "try_with_resources_statement" => node.child_by_field_name("body")?.end_byte(),
        _ => return None,
    };
    Some(JavaScope {
        range: node.start_byte()..end,
        is_record: node.kind() == "record_declaration",
    })
}

/// Record the variables that `node` declares. `scope` is the innermost one
/// around it, or itself.
fn java_bind<'a>(
    node: Node,
    src: &'a str,
    within: Option<usize>,
    scope: Option<&JavaScope>,
    out: &mut JavaFile<'a>,
) {
    let field = |of: Node<'_>, name: &str| of.child_by_field_name(name).and_then(|n| text(n, src));
    let whole = || scope.map_or(0..src.len(), |s| s.range.clone());
    let from_here = || node.start_byte()..whole().end;
    let mut bind = |name: Option<&'a str>, ty, scope, is_field| {
        if let Some(name) = name {
            out.bindings.entry(name).or_default().push(JavaBinding {
                ty,
                at: node.start_byte(),
                scope,
                within,
                is_field,
            });
        }
    };
    // The type of what `declarator` in `node` declares: not `K k[]`.
    let ty = |declarator: Node| {
        if declarator.child_by_field_name("dimensions").is_some() {
            return None;
        }
        java_simple_type(node.child_by_field_name("type")?, src).filter(|&ty| ty != "var")
    };
    let mut cursor = node.walk();
    match node.kind() {
        "field_declaration" | "constant_declaration" => {
            for d in node.children_by_field_name("declarator", &mut cursor) {
                bind(field(d, "name"), ty(d), whole(), true);
            }
        }
        "local_variable_declaration" => {
            for d in node.children_by_field_name("declarator", &mut cursor) {
                bind(field(d, "name"), ty(d), from_here(), false);
            }
        }
        "formal_parameter" => {
            let is_field = scope.is_some_and(|s| s.is_record);
            bind(field(node, "name"), ty(node), whole(), is_field);
        }
        "spread_parameter" => {
            let is_field = scope.is_some_and(|s| s.is_record);
            bind(java_param_name(node, src), None, whole(), is_field);
        }
        "resource" => bind(field(node, "name"), ty(node), from_here(), false),
        "enhanced_for_statement" => {
            let body = node.child_by_field_name("body");
            let scope = body.map_or_else(whole, |b| b.byte_range());
            bind(field(node, "name"), ty(node), scope, false);
        }
        "catch_formal_parameter" => bind(field(node, "name"), None, whole(), false),
        "enum_constant" => bind(field(node, "name"), None, whole(), true),
        "lambda_expression" => {
            let single = node
                .child_by_field_name("parameters")
                .filter(|p| p.kind() == "identifier");
            bind(single.and_then(|p| text(p, src)), None, whole(), false);
        }
        "inferred_parameters" => {
            for p in node.named_children(&mut cursor) {
                if p.kind() == "identifier" {
                    bind(text(p, src), None, whole(), false);
                }
            }
        }
        "instanceof_expression" => bind(field(node, "name"), None, JAVA_ANYWHERE, false),
        "type_pattern" | "record_pattern_component" => {
            for p in node.named_children(&mut cursor) {
                if p.kind() == "identifier" {
                    bind(text(p, src), None, JAVA_ANYWHERE, false);
                }
            }
        }
        _ => {}
    }
}

/// Record what `node`, in the body of the type `within`, declares or calls.
fn java_node<'a>(node: Node, src: &'a str, within: Option<usize>, out: &mut JavaFile<'a>) {
    let field = |name: &str| node.child_by_field_name(name);
    match node.kind() {
        "package_declaration" => {
            let mut cursor = node.walk();
            out.package = node
                .named_children(&mut cursor)
                .find(|c| matches!(c.kind(), "identifier" | "scoped_identifier"))
                .and_then(|c| text(c, src));
        }
        "import_declaration" => java_import(node, src, out),
        "type_parameter" => {
            let mut cursor = node.walk();
            let name = node
                .named_children(&mut cursor)
                .find(|c| matches!(c.kind(), "type_identifier" | "identifier"));
            out.type_params.extend(name.and_then(|n| text(n, src)));
        }
        "method_declaration" | "constructor_declaration" => {
            let Some(ty) = within.and_then(|t| out.types.get_mut(t)) else {
                return;
            };
            let name = if node.kind() == "constructor_declaration" {
                Some(JAVA_INIT)
            } else {
                field("name").and_then(|n| text(n, src))
            };
            if let Some(name) = name {
                let params = field("parameters").and_then(java_params);
                ty.add(name, params, java_reach(node, ty.kind));
            }
        }
        "variable_declarator"
        | "formal_parameter"
        | "catch_formal_parameter"
        | "resource"
        | "enhanced_for_statement"
        | "instanceof_expression" => {
            out.variables
                .extend(field("name").and_then(|n| text(n, src)));
        }
        "inferred_parameters" | "type_pattern" | "record_pattern_component" => {
            let mut cursor = node.walk();
            out.variables.extend(
                node.named_children(&mut cursor)
                    .filter(|c| c.kind() == "identifier")
                    .filter_map(|c| text(c, src)),
            );
        }
        "lambda_expression" => {
            let single = field("parameters").filter(|p| p.kind() == "identifier");
            out.variables.extend(single.and_then(|n| text(n, src)));
        }
        "enum_constant" => {
            out.variables
                .extend(field("name").and_then(|n| text(n, src)));
            let args = field("arguments").map_or(0, java_arg_count);
            java_call(node, within, Some(JavaCallee::Own), args, out);
        }
        "method_invocation" | "object_creation_expression" | "explicit_constructor_invocation" => {
            if let Some(args) = field("arguments").map(java_arg_count) {
                java_call(node, within, java_callee(node, src), args, out);
            }
        }
        _ => {}
    }
}

fn java_call<'a>(
    node: Node,
    within: Option<usize>,
    callee: Option<JavaCallee<'a>>,
    args: usize,
    out: &mut JavaFile<'a>,
) {
    if let (Some(within), Some(callee)) = (within, callee) {
        out.calls.push(JavaCall {
            callee,
            args,
            at: node.start_byte(),
            within,
        });
    }
}

/// What a call expression names; `None` for a form that is not followed.
fn java_callee<'a>(node: Node, src: &'a str) -> Option<JavaCallee<'a>> {
    match node.kind() {
        "method_invocation" => {
            let name = text(node.child_by_field_name("name")?, src)?;
            let mut cursor = node.walk();
            if node.children(&mut cursor).any(|c| c.kind() == "super") {
                return None;
            }
            match node.child_by_field_name("object") {
                None => Some(JavaCallee::Bare(name)),
                Some(o) if o.kind() == "this" => Some(JavaCallee::This(name)),
                Some(o) if o.kind() == "identifier" => {
                    Some(JavaCallee::Static(text(o, src)?, name))
                }
                Some(o) if o.kind() == "field_access" => {
                    let field = o.child_by_field_name("field")?;
                    let mut cursor = o.walk();
                    let plain = o.child_by_field_name("object")?.kind() == "this"
                        && field.kind() == "identifier"
                        && !o.children(&mut cursor).any(|c| c.kind() == "super");
                    plain.then(|| Some(JavaCallee::Field(text(field, src)?, name)))?
                }
                Some(_) => None,
            }
        }
        // `o.new K(1)` starts with `o`.
        "object_creation_expression" if node.child(0)?.kind() == "new" => {
            java_simple_type(node.child_by_field_name("type")?, src).map(JavaCallee::New)
        }
        "explicit_constructor_invocation" => {
            match node.child_by_field_name("constructor")?.kind() {
                "this" => Some(JavaCallee::Own),
                // `o.super(..)` too: it runs the same constructor.
                "super" => Some(JavaCallee::Super),
                _ => None,
            }
        }
        _ => None,
    }
}

fn java_arg_count(args: Node) -> usize {
    let mut cursor = args.walk();
    args.named_children(&mut cursor)
        .filter(|c| !c_comment(*c))
        .count()
}

/// A comment of Java or Rust.
fn c_comment(node: Node) -> bool {
    matches!(node.kind(), "line_comment" | "block_comment")
}

/// The parameters before a varargs one, and whether there is one; `None` for
/// a form not known.
fn java_params(params: Node) -> Option<(usize, bool)> {
    let (mut n, mut varargs) = (0, false);
    let mut cursor = params.walk();
    for p in params.named_children(&mut cursor) {
        match p.kind() {
            "formal_parameter" => n += 1,
            "spread_parameter" => varargs = true,
            "receiver_parameter" => {}
            _ if c_comment(p) => {}
            _ => return None,
        }
    }
    Some((n, varargs))
}

/// The name of a record component.
fn java_param_name<'a>(param: Node, src: &'a str) -> Option<&'a str> {
    let named = if param.kind() == "spread_parameter" {
        let mut cursor = param.walk();
        let found = param
            .named_children(&mut cursor)
            .find(|c| c.kind() == "variable_declarator")?;
        found
    } else {
        param
    };
    text(named.child_by_field_name("name")?, src)
}

/// `K` for the types `K` and `K<..>`.
fn java_simple_type<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let node = match node.kind() {
        "generic_type" => node.named_child(0)?,
        _ => node,
    };
    (node.kind() == "type_identifier").then(|| text(node, src))?
}

/// Add the types an `extends` or `implements` clause names.
fn java_supers<'a>(clause: Node, src: &'a str, out: &mut Vec<Option<&'a str>>) {
    let mut cursor = clause.walk();
    for child in clause.named_children(&mut cursor) {
        if child.kind() == "type_list" {
            let mut cursor = child.walk();
            let types = child.named_children(&mut cursor);
            out.extend(
                types
                    .filter(|t| !c_comment(*t))
                    .map(|t| java_simple_type(t, src)),
            );
        } else if !c_comment(child) {
            out.push(java_simple_type(child, src));
        }
    }
}

/// Whether `modifiers` have a Lombok annotation that adds a constructor.
fn java_generates_constructors(modifiers: Node, src: &str) -> bool {
    let mut cursor = modifiers.walk();
    let found = modifiers.named_children(&mut cursor).any(|a| {
        a.child_by_field_name("name")
            .and_then(|n| text(n, src))
            .and_then(|n| n.rsplit('.').next())
            .is_some_and(|n| LOMBOK_CONSTRUCTORS.contains(&n.trim()))
    });
    found
}

/// Which subtypes inherit the method `node` of a type of `kind`.
fn java_reach(node: Node, kind: JavaKind) -> JavaReach {
    let mut reach = match kind {
        JavaKind::Interface => JavaReach::All,
        _ => JavaReach::Package,
    };
    let mut cursor = node.walk();
    let modifiers = node
        .named_children(&mut cursor)
        .find(|c| c.kind() == "modifiers");
    if let Some(modifiers) = modifiers {
        let mut cursor = modifiers.walk();
        for m in modifiers.children(&mut cursor) {
            match m.kind() {
                "private" => return JavaReach::Own,
                "static" if kind == JavaKind::Interface => return JavaReach::Own,
                "public" | "protected" => reach = JavaReach::All,
                _ => {}
            }
        }
    }
    reach
}

/// Record the name a single-type or single-static import binds.
fn java_import<'a>(node: Node, src: &'a str, out: &mut JavaFile<'a>) {
    let (mut path, mut is_static) = (None, false);
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "asterisk" => return,
            "static" => is_static = true,
            "scoped_identifier" => path = Some(child),
            _ => {}
        }
    }
    let part = |field: &str| path?.child_by_field_name(field).and_then(|n| text(n, src));
    let (Some(package), Some(name)) = (part("scope"), part("name")) else {
        return;
    };
    if is_static {
        out.variables.insert(name);
    }
    out.imports
        .entry(name)
        .and_modify(|p| {
            if *p != Some(package) {
                *p = None;
            }
        })
        .or_insert(Some(package));
}

// ----------------------------------------------------------------- Rust

/// Attributes that leave the parameters of a function and the fields of a
/// type alone. Any other may be a macro that rewrites them.
const RUST_KEEPS_SIGNATURE: &[&str] = &[
    "inline",
    "must_use",
    "allow",
    "warn",
    "deny",
    "expect",
    "forbid",
    "doc",
    "cfg",
    "cold",
    "track_caller",
    "deprecated",
    "no_mangle",
    "test",
    "ignore",
    "should_panic",
    "target_feature",
    "async_trait",
    "derive",
    "repr",
    "non_exhaustive",
    "serde",
];

/// The parameters of a Rust function, or the fields of a tuple struct or
/// variant.
#[derive(Debug, Clone, Copy)]
struct RustSig {
    /// Without `self`.
    params: usize,
    has_self: bool,
    /// Its return type is `Self`, or its container by name.
    returns_own: bool,
    /// Declared in an `impl` without a trait.
    inherent: bool,
}

impl RustSig {
    fn same(self, other: RustSig) -> bool {
        (self.params, self.has_self) == (other.params, other.has_self)
    }

    /// What a path call (`k(..)`, `T::k(..)`) passes: `self` is an argument.
    fn path_args(self) -> usize {
        self.params + usize::from(self.has_self)
    }

    fn accepts(self, call: RustArgs) -> bool {
        match call {
            RustArgs::Path(n) => n == self.path_args(),
            RustArgs::Dot(n) => self.has_self && n == self.params,
        }
    }

    /// The count for a message, next to the signature `other`: with `self`
    /// only if one of the two lacks it.
    fn describe(self, other: RustSig) -> String {
        let both = self.has_self && other.has_self;
        let n = if both { self.params } else { self.path_args() };
        let count = Sig::Known {
            min: n,
            max: Some(n),
        }
        .describe("argument");
        if self.has_self && !both {
            format!("{count} (`self` included)")
        } else {
            count
        }
    }
}

/// The arguments of a call, by its form.
#[derive(Debug, Clone, Copy)]
enum RustArgs {
    /// `k(..)`, `T::k(..)`.
    Path(usize),
    /// `x.k(..)`.
    Dot(usize),
}

/// A function: its module (an index), the type or trait it belongs to (empty
/// for a free function or a tuple struct), and its name.
type RustKey<'a> = (usize, &'a str, &'a str);

/// [`RustKey`] with the file of the module and its path in that file, which
/// all versions share however their files are linked.
type RustPath<'a> = (usize, String, &'a str, &'a str);

/// What one module declares and imports.
#[derive(Debug, Default)]
struct RustModule<'a> {
    /// The file it is in; `None` for a placeholder: a module whose file is
    /// not in the merge, so nothing but its linked children is known.
    file: Option<usize>,
    /// `::a::b` for a module inside a file; empty for the file itself.
    path: String,
    parent: Option<usize>,
    /// Whether `crate::` means this module.
    is_root: bool,
    /// The modules inside the file, and the linked ones of other files.
    children: HashMap<&'a str, usize>,
    /// Names of `mod m;` and `mod m {}` without an attribute that may change
    /// what they mean.
    mods: HashSet<&'a str>,
    /// Declarations per type name; an alias or a module counts twice, as it
    /// is no type to look methods up on.
    types: HashMap<&'a str, usize>,
    /// Names of functions, constants, statics and structs.
    values: HashSet<&'a str>,
    /// Imported names: the whole path, or `None` if it can't be followed.
    uses: HashMap<&'a str, Option<Vec<&'a str>>>,
    /// `use super::*`.
    globs_super: bool,
}

impl RustModule<'_> {
    /// Whether it declares the module `name` exactly once, and nothing else
    /// of that name.
    fn declares_mod(&self, name: &str) -> bool {
        self.mods.contains(name)
            && self.types.get(name) == Some(&2)
            && !self.uses.contains_key(name)
    }
}

/// Where a file is in its crate.
#[derive(Debug, PartialEq)]
enum RustPlace<'a> {
    /// The `lib.rs` or `main.rs` of the crate in this directory.
    Root(&'a str),
    /// The root of a crate whose other files are not followed.
    OwnRoot,
    /// The module of this path, in the crate in this directory.
    Module(&'a str, Vec<&'a str>),
}

/// The steps one lookup may take: imports can form a cycle.
const RUST_LOOKUP_STEPS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RustSpace {
    Type,
    Value,
}

/// A function or variant in a type, trait or `impl`: the module around it,
/// its container, its name, and its signature.
type RustMember<'a> = (usize, &'a str, &'a str, Option<RustSig>);

/// One version of all Rust files of the merge.
#[derive(Default)]
struct RustVersion<'a> {
    modules: Vec<RustModule<'a>>,
    /// `None` for a function whose parameters can't be read, or that is
    /// defined more than once.
    defs: HashMap<RustKey<'a>, Option<RustSig>>,
    /// The functions of all traits of the merge.
    trait_fns: HashSet<&'a str>,
    /// The module of each file; `None` if the version lacks the file.
    roots: Vec<Option<usize>>,
}

/// What surrounds a node, for resolving a call in it.
#[derive(Debug, Clone, Copy)]
struct RustScope<'t> {
    /// The function, `impl` or `trait` that opened the scope, if one did.
    node: Option<Node<'t>>,
    parent: Option<usize>,
    /// `None` in a module that a function body declares.
    module: Option<usize>,
    /// The outermost function, constant or static of the module around it.
    region: Option<Node<'t>>,
    /// The innermost function.
    function: Option<Node<'t>>,
    /// The innermost `impl` or `trait`.
    container: Option<Node<'t>>,
}

/// The patterns that bind a name in a region: the identifier, and where the
/// binding is in reach. `None` if the region may declare or import an item of
/// that name.
type RustBindings<'t> = Option<Vec<(Node<'t>, Range<usize>)>>;

/// Resolves the calls of one version of a file.
struct RustCalls<'f, 't, 'a> {
    version: &'f RustVersion<'a>,
    src: &'a str,
    scopes: Vec<RustScope<'t>>,
    /// [`rust_bindings`] by region and name.
    bindings: HashMap<(usize, &'a str), RustBindings<'t>>,
}

/// [`arity_mismatches`] for the Rust files of the merge.
fn rust_mismatches(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = files
        .iter()
        .filter(|f| f.lang.name() == "rust")
        .filter(|f| [BASE, OURS, THEIRS, MERGED].iter().all(|&v| f.tree_ok(v)))
        .collect();
    if files.is_empty() {
        return;
    }
    let (Some(base), Some(ours), Some(theirs)) = (
        RustVersion::new(&files, BASE),
        RustVersion::new(&files, OURS),
        RustVersion::new(&files, THEIRS),
    ) else {
        return; // A version can't be read: report nothing.
    };

    // Functions that exactly one side changed: that side, old, new.
    let (in_ours, in_theirs) = (ours.signatures(), theirs.signatures());
    let mut changed: BTreeMap<RustPath, (MergeSide, RustSig, RustSig)> = BTreeMap::new();
    for (key, old) in base.signatures() {
        let (Some(&o), Some(&t)) = (in_ours.get(&key), in_theirs.get(&key)) else {
            continue;
        };
        let (side, new) = match (o.same(old), t.same(old)) {
            (false, true) => (MergeSide::Ours, o),
            (true, false) => (MergeSide::Theirs, t),
            _ => continue,
        };
        changed.insert(key, (side, old, new));
    }
    if changed.is_empty() {
        return;
    }
    let Some(merged) = RustVersion::new(&files, MERGED) else {
        return;
    };
    let in_merged = merged.signatures();
    changed.retain(|key, (_, _, new)| in_merged.get(key).is_some_and(|m| m.same(*new)));
    let names: HashSet<&str> = changed.keys().map(|k| k.3).collect();
    if names.is_empty() {
        return;
    }

    // Every existing call, in any file, must fit the signature its author saw.
    for (version, v, side) in [
        (&base, BASE, None),
        (&ours, OURS, Some(MergeSide::Ours)),
        (&theirs, THEIRS, Some(MergeSide::Theirs)),
    ] {
        for (i, f) in files.iter().enumerate() {
            let Some(calls) = version.calls_to(i, f, v, &names) else {
                return;
            };
            for (key, args) in calls {
                let misfit = changed.get(&key).is_some_and(|&(changer, old, new)| {
                    let sig = if side == Some(changer) { new } else { old };
                    !sig.accepts(args)
                });
                if misfit {
                    changed.remove(&key);
                }
            }
        }
    }
    if changed.is_empty() {
        return;
    }

    // By the file of the calls and the function.
    let mut stale: BTreeMap<(usize, RustPath), usize> = BTreeMap::new();
    for (i, f) in files.iter().enumerate() {
        let Some(calls) = merged.calls_to(i, f, MERGED, &names) else {
            return;
        };
        for (key, args) in calls {
            if let Some((_, old, new)) = changed.get(&key) {
                if old.accepts(args) && !new.accepts(args) {
                    *stale.entry((i, key)).or_default() += 1;
                }
            }
        }
    }
    for ((caller, key), extra) in stale {
        let (Some(&(side, old, new)), Some(f)) = (changed.get(&key), files.get(caller)) else {
            continue;
        };
        let name = key.3;
        out.push(Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::ArityMismatch,
            symbol: name.to_string(),
            side: Some(side),
            message: format!(
                "{} changed `{name}` to take {}, but {} added {extra} call{} with {} that \
                 the merge kept",
                side.name(),
                new.describe(old),
                side.other().name(),
                plural(extra),
                old.describe(new),
            ),
        });
    }
}

/// Where the file `path` is in its crate; `None` if that is not certain.
fn rust_place(path: &str) -> Option<RustPlace<'_>> {
    let mut dirs: Vec<&str> = path.strip_suffix(".rs")?.split('/').collect();
    let name = dirs.pop()?;
    let Some(src) = dirs.iter().rposition(|d| *d == "src") else {
        let own =
            name == "build" || matches!(dirs.last(), Some(&("tests" | "benches" | "examples")));
        return own.then_some(RustPlace::OwnRoot);
    };
    let mut module = dirs.split_off(src + 1);
    dirs.pop();
    // The directory of `src`, with its slash.
    let krate = path.get(..dirs.iter().map(|d| d.len() + 1).sum())?;
    match (module.as_slice(), name) {
        ([], "lib" | "main") => return Some(RustPlace::Root(krate)),
        (["bin"], _) | (["bin", _], "main") => return Some(RustPlace::OwnRoot),
        (["bin", ..], _) | (_, "lib" | "main") | ([], "mod") => return None,
        (_, "mod") => {}
        _ => module.push(name),
    }
    Some(RustPlace::Module(krate, module))
}

impl<'a> RustVersion<'a> {
    /// Read version `v` of all `files`; `None` if one has no tree.
    fn new(files: &[&FileAnalysis<'a>], v: usize) -> Option<Self> {
        let mut version = RustVersion::default();
        // Their containers can only be resolved once every file is linked.
        let mut members: Vec<RustMember> = Vec::new();
        for (i, f) in files.iter().enumerate() {
            let src = f.src[v];
            let root = if src.trim().is_empty() {
                None // The version may lack the file.
            } else {
                // One tree at a time: it may have been parsed just for this.
                Some(version.read(i, &*f.tree(v)?, src, &mut members)?)
            };
            version.roots.push(root);
        }
        version.link(files);
        for (module, owner, name, sig) in members {
            if let Some(home) = version.type_home(module, owner, &mut { RUST_LOOKUP_STEPS }) {
                version.define((home, owner, name), sig);
            }
        }
        Some(version)
    }

    /// Read what a file declares outside function bodies; its module.
    fn read(
        &mut self,
        file: usize,
        tree: &Tree,
        src: &'a str,
        members: &mut Vec<RustMember<'a>>,
    ) -> Option<usize> {
        let root = self.modules.len();
        self.modules.push(RustModule {
            file: Some(file),
            ..RustModule::default()
        });
        // Bodies to read: the node, its module, the `impl` or trait it is of, and
        // whether the attributes around it keep signatures.
        let mut bodies: Vec<(Node, usize, Option<Node>, bool)> =
            vec![(tree.root_node(), root, None, true)];
        while let Some((body, module, container, kept)) = bodies.pop() {
            let owner = container.map(|c| rust_container(c, src));
            let inherent = container.is_some_and(|c| {
                c.kind() == "impl_item" && c.child_by_field_name("trait").is_none()
            });
            let in_trait = container.is_some_and(|c| c.kind() == "trait_item");
            // The attributes before an item are its siblings.
            let mut attributes_keep = true;
            let mut cursor = body.walk();
            for item in body.named_children(&mut cursor) {
                if item.kind() == "attribute_item" {
                    attributes_keep &= rust_attribute_keeps(item, src);
                    continue;
                }
                if c_comment(item) {
                    continue;
                }
                let kept = kept && std::mem::replace(&mut attributes_keep, true);
                let inner = item.child_by_field_name("body");
                let name = item.child_by_field_name("name").and_then(|n| text(n, src));
                match (item.kind(), name) {
                    ("function_item" | "function_signature_item", Some(name)) => {
                        let sig = rust_sig(item, src, owner.flatten(), inherent).filter(|_| kept);
                        if in_trait {
                            self.trait_fns.insert(name);
                        }
                        match owner {
                            Some(Some(owner)) => members.push((module, owner, name, sig)),
                            Some(None) => {}
                            None => self.define((module, "", name), sig),
                        }
                    }
                    ("const_item" | "static_item", Some(name)) => match owner {
                        Some(Some(owner)) => members.push((module, owner, name, None)),
                        Some(None) => {}
                        None => self.define((module, "", name), None),
                    },
                    ("mod_item", Some(name)) => {
                        self.declare_type(module, name, 2);
                        if let Some(m) = self.modules.get_mut(module).filter(|_| kept) {
                            m.mods.insert(name);
                        }
                        if let Some(inner) = inner {
                            let child = self.child_module(module, name)?;
                            bodies.push((inner, child, None, kept));
                        }
                    }
                    ("foreign_mod_item", _) => {
                        bodies.extend(inner.map(|b| (b, module, None, kept)));
                    }
                    ("impl_item", _) => {
                        bodies.extend(inner.map(|b| (b, module, Some(item), kept)));
                    }
                    ("trait_item", Some(name)) => {
                        self.declare_type(module, name, 1);
                        bodies.extend(inner.map(|b| (b, module, Some(item), kept)));
                    }
                    ("struct_item", Some(name)) => {
                        self.declare_type(module, name, 1);
                        // A tuple struct is a function too.
                        let sig = rust_constructor_sig(item, src).filter(|_| kept);
                        self.define((module, "", name), sig);
                    }
                    ("union_item", Some(name)) => self.declare_type(module, name, 1),
                    ("enum_item", Some(name)) => {
                        self.declare_type(module, name, 1);
                        let Some(inner) = inner else { continue };
                        let mut cursor = inner.walk();
                        members.extend(
                            inner
                                .named_children(&mut cursor)
                                .filter(|v| v.kind() == "enum_variant")
                                .filter_map(|v| {
                                    let variant = text(v.child_by_field_name("name")?, src)?;
                                    let sig = rust_constructor_sig(v, src).filter(|_| kept);
                                    Some((module, name, variant, sig))
                                }),
                        );
                    }
                    ("type_item", Some(name)) => self.declare_type(module, name, 2),
                    ("use_declaration", _) => self.import(module, item, src),
                    ("extern_crate_declaration", _) => {
                        let alias = item.child_by_field_name("alias");
                        let bound = alias.and_then(|n| text(n, src)).or(name);
                        if let (Some(m), Some(bound)) = (self.modules.get_mut(module), bound) {
                            m.uses.insert(bound, None);
                        }
                    }
                    _ => {}
                }
            }
        }
        Some(root)
    }

    /// Record a definition; a second one of the same function, as under two
    /// `#[cfg]`s, makes it unknown even if it is equal.
    fn define(&mut self, key: RustKey<'a>, sig: Option<RustSig>) {
        if let (true, Some(m)) = (key.1.is_empty(), self.modules.get_mut(key.0)) {
            m.values.insert(key.2);
        }
        self.defs
            .entry(key)
            .and_modify(|s| *s = None)
            .or_insert(sig);
    }

    fn declare_type(&mut self, module: usize, name: &'a str, times: usize) {
        if let Some(m) = self.modules.get_mut(module) {
            *m.types.entry(name).or_default() += times;
        }
    }

    /// The module `name` in the module `parent`, added if it is new.
    fn child_module(&mut self, parent: usize, name: &'a str) -> Option<usize> {
        let next = self.modules.len();
        let m = self.modules.get_mut(parent)?;
        if let Some(&child) = m.children.get(name) {
            return Some(child);
        }
        m.children.insert(name, next);
        let (file, path) = (m.file, format!("{}::{name}", m.path));
        self.modules.push(RustModule {
            file,
            path,
            parent: Some(parent),
            ..RustModule::default()
        });
        Some(next)
    }

    fn import(&mut self, module: usize, declaration: Node, src: &'a str) {
        let Some(m) = self.modules.get_mut(module) else {
            return;
        };
        rust_imports(declaration, src, |name, path| match name {
            Some(name) => {
                let path = path.filter(|p| p.len() > 1);
                m.uses
                    .entry(name)
                    .and_modify(|p| {
                        if *p != path {
                            *p = None;
                        }
                    })
                    .or_insert(path);
            }
            None => m.globs_super |= path.is_some_and(|p| p == ["super"]),
        });
    }

    /// Make the files modules of each other, as their paths and `mod` items
    /// tell. A file whose place is not certain stays on its own.
    fn link(&mut self, files: &[&FileAnalysis<'a>]) {
        let mut crates: HashMap<&str, Vec<usize>> = HashMap::new();
        // The files that claim a place, parents first.
        let mut claims: BTreeMap<(usize, &str, Vec<&'a str>), Vec<usize>> = BTreeMap::new();
        for (f, root) in files.iter().zip(&self.roots) {
            let (Some(place), &Some(root)) = (f.path.and_then(rust_place), root) else {
                continue;
            };
            if let RustPlace::Module(krate, path) = place {
                let claim = claims.entry((path.len(), krate, path)).or_default();
                claim.push(root);
                continue;
            }
            if let Some(m) = self.modules.get_mut(root) {
                m.is_root = true;
            }
            if let RustPlace::Root(krate) = place {
                crates.entry(krate).or_default().push(root);
            }
        }
        for ((_, krate, path), claim) in claims {
            let &[file] = claim.as_slice() else { continue };
            let roots = crates.entry(krate).or_insert_with(|| {
                self.modules.push(RustModule {
                    is_root: true,
                    ..RustModule::default()
                });
                vec![self.modules.len() - 1]
            });
            let mut parents = roots.iter().filter(|r| self.has_room(**r, &path));
            if let (Some(&root), None) = (parents.next(), parents.next()) {
                self.attach(root, &path, file);
            }
        }
    }

    /// Whether a file can be the module `path` below `root`: every module on
    /// the way that is known declares the next one, and the place is free.
    fn has_room(&self, root: usize, path: &[&str]) -> bool {
        let mut at = Some(root);
        for name in path {
            let Some(m) = at.and_then(|i| self.modules.get(i)) else {
                return true;
            };
            if m.file.is_some() && !m.declares_mod(name) {
                return false;
            }
            at = m.children.get(name).copied();
        }
        at.is_none()
    }

    /// Make `file` the module `path` below `root`, with placeholders for
    /// the missing ones on the way.
    fn attach(&mut self, root: usize, path: &[&'a str], file: usize) {
        let Some((&last, way)) = path.split_last() else {
            return;
        };
        let mut at = root;
        for &name in way {
            let next = self.modules.len();
            let Some(m) = self.modules.get_mut(at) else {
                return;
            };
            let child = *m.children.entry(name).or_insert(next);
            if child == next {
                self.modules.push(RustModule {
                    parent: Some(at),
                    ..RustModule::default()
                });
            }
            at = child;
        }
        if let Some(m) = self.modules.get_mut(at) {
            m.children.insert(last, file);
        }
        if let Some(m) = self.modules.get_mut(file) {
            m.parent = Some(at);
        }
    }

    /// The module that `path` means in the module `from`; `None` if it is
    /// not known. Every lookup takes its steps from `steps`.
    fn module_at(&self, from: usize, path: &[&str], steps: &mut usize) -> Option<usize> {
        let mut at = from;
        for &name in path {
            *steps = steps.checked_sub(1)?;
            at = match name {
                "" => return None,
                "self" => at,
                "super" => self.modules.get(at)?.parent?,
                "crate" => {
                    while let Some(parent) = self.modules.get(at)?.parent {
                        at = parent;
                    }
                    self.modules.get(at)?.is_root.then_some(at)?
                }
                _ => self.module_named(at, name, steps)?,
            };
        }
        Some(at)
    }

    /// The module that the name `name` means in `module`.
    fn module_named(&self, mut module: usize, name: &str, steps: &mut usize) -> Option<usize> {
        loop {
            *steps = steps.checked_sub(1)?;
            let m = self.modules.get(module)?;
            if m.file.is_none() || m.declares_mod(name) {
                return m.children.get(name).copied();
            }
            if m.types.contains_key(name) {
                return None;
            }
            match m.uses.get(name) {
                Some(path) => return self.module_at(module, path.as_ref()?, steps),
                None if m.globs_super => module = m.parent?,
                None => return None,
            }
        }
    }

    /// The module whose own item `name` is in `module`: that one, or one it
    /// imports the name from. `None` if it is not known.
    fn home(
        &self,
        mut module: usize,
        name: &str,
        space: RustSpace,
        steps: &mut usize,
    ) -> Option<usize> {
        loop {
            *steps = steps.checked_sub(1)?;
            let m = self.modules.get(module)?;
            let declared = match space {
                RustSpace::Type => m.types.contains_key(name),
                RustSpace::Value => m.values.contains(name),
            };
            module = match (declared, m.uses.get(name)) {
                (true, None) => return Some(module),
                // An import that renames is not followed, so the path ends
                // in `name`.
                (false, Some(Some(path))) => {
                    let (_, prefix) = path.split_last()?;
                    self.module_at(module, prefix, steps)?
                }
                (false, None) if m.globs_super => m.parent?,
                _ => return None,
            };
        }
    }

    /// [`home`](Self::home) of a struct, enum, union or trait that is
    /// declared once.
    fn type_home(&self, module: usize, name: &str, steps: &mut usize) -> Option<usize> {
        let home = self.home(module, name, RustSpace::Type, steps)?;
        (self.modules.get(home)?.types.get(name) == Some(&1)).then_some(home)
    }

    /// What `path::name` is, seen from `module`: the function of a type or
    /// trait, else of a module.
    fn function_at(&self, module: usize, path: &[&'a str], name: &'a str) -> Option<RustKey<'a>> {
        let steps = &mut { RUST_LOOKUP_STEPS };
        let (&last, prefix) = path.split_last()?;
        if !rust_path_keyword(last) {
            let around = self.module_at(module, prefix, steps)?;
            if let Some(home) = self.type_home(around, last, steps) {
                return Some((home, last, name));
            }
        }
        let around = self.module_at(module, path, steps)?;
        let home = self.home(around, name, RustSpace::Value, steps)?;
        Some((home, "", name))
    }

    /// The known signature of a function.
    fn sig(&self, key: RustKey<'a>) -> Option<RustSig> {
        self.defs.get(&key).copied().flatten()
    }

    fn path(&self, (module, container, name): RustKey<'a>) -> Option<RustPath<'a>> {
        let m = self.modules.get(module)?;
        Some((m.file?, m.path.clone(), container, name))
    }

    /// Every function with a known signature.
    fn signatures(&self) -> HashMap<RustPath<'a>, RustSig> {
        self.defs
            .iter()
            .filter_map(|(&key, &sig)| Some((self.path(key)?, sig?)))
            .collect()
    }

    /// The calls in version `v` of the file `f`, the `file`th, that reach a
    /// function with one of `names`, and their arguments. `None` if the file
    /// has no tree.
    fn calls_to(
        &self,
        file: usize,
        f: &FileAnalysis<'a>,
        v: usize,
        names: &HashSet<&str>,
    ) -> Option<Vec<(RustPath<'a>, RustArgs)>> {
        let src = f.src[v];
        let root = self.roots.get(file).copied().flatten();
        if root.is_none() || !names.iter().any(|name| mentions(src, name)) {
            return Some(Vec::new());
        }
        let tree = f.tree(v)?;
        let mut calls = RustCalls {
            version: self,
            src,
            scopes: vec![RustScope {
                node: None,
                parent: None,
                module: root,
                region: None,
                function: None,
                container: None,
            }],
            bindings: HashMap::new(),
        };
        let mut out = Vec::new();
        let mut stack = vec![(tree.root_node(), 0)];
        while let Some((node, scope)) = stack.pop() {
            if node.kind() == "call_expression" {
                let call = calls.resolve(node, scope, names);
                out.extend(call.and_then(|(key, args)| Some((self.path(key)?, args))));
            }
            let scope = calls.enter(node, scope);
            let mut cursor = node.walk();
            stack.extend(node.named_children(&mut cursor).map(|c| (c, scope)));
        }
        Some(out)
    }
}

impl<'t, 'a> RustCalls<'_, 't, 'a> {
    /// The scope of the children of `node`, which is itself in `outer`.
    fn enter(&mut self, node: Node<'t>, outer: usize) -> usize {
        let Some(&around) = self.scopes.get(outer) else {
            return outer;
        };
        let mut scope = RustScope {
            node: Some(node),
            parent: Some(outer),
            ..around
        };
        match node.kind() {
            "mod_item" => {
                let name = node.child_by_field_name("name");
                let module = around.module.filter(|_| around.region.is_none());
                scope = RustScope {
                    node: None,
                    parent: None,
                    module: module.and_then(|m| {
                        let name = text(name?, self.src)?;
                        self.version.modules.get(m)?.children.get(name).copied()
                    }),
                    region: None,
                    function: None,
                    container: None,
                };
            }
            "function_item" => {
                scope.region = around.region.or(Some(node));
                scope.function = Some(node);
            }
            "const_item" | "static_item" => scope.region = around.region.or(Some(node)),
            "impl_item" | "trait_item" => scope.container = Some(node),
            _ => return outer,
        }
        self.scopes.push(scope);
        self.scopes.len() - 1
    }

    /// The function of the merge that `call` reaches, if its name is one of
    /// `names`; `None` if that is not certain.
    fn resolve(
        &mut self,
        call: Node<'t>,
        scope: usize,
        names: &HashSet<&str>,
    ) -> Option<(RustKey<'a>, RustArgs)> {
        let src = self.src;
        let callee = rust_callee(call)?;
        let named = |field: &str| {
            let name = text(callee.child_by_field_name(field)?, src)?;
            names.contains(name).then_some(name)
        };
        match callee.kind() {
            "identifier" if text(callee, src) == Some("Self") => {
                let container = self.scopes.get(scope)?.container?;
                rust_container(container, src)
                    .filter(|n| container.kind() == "impl_item" && names.contains(n))?;
                let args = RustArgs::Path(rust_arg_count(call)?);
                let (home, ty) = self.type_at("Self", scope)?;
                Some(((home, "", ty), args))
            }
            "identifier" => {
                let name = text(callee, src).filter(|n| names.contains(n))?;
                let args = RustArgs::Path(rust_arg_count(call)?);
                let RustScope { module, region, .. } = *self.scopes.get(scope)?;
                if let Some(region) = region {
                    let at = callee.start_byte();
                    let bound = self.bindings(region, name).as_ref()?;
                    if bound.iter().any(|(_, r)| r.contains(&at)) {
                        return None;
                    }
                }
                let steps = &mut { RUST_LOOKUP_STEPS };
                let home = self.version.home(module?, name, RustSpace::Value, steps)?;
                Some(((home, "", name), args))
            }
            "scoped_identifier" => {
                let name = named("name")?;
                let args = RustArgs::Path(rust_arg_count(call)?);
                let path = rust_segments(callee.child_by_field_name("path")?, src)?;
                let first = *path.first()?;
                if first == "Self" {
                    // `Self::T::k(..)` is an associated type's.
                    let (home, ty) = self.type_at(first, scope).filter(|_| path.len() == 1)?;
                    return Some(((home, ty, name), args));
                }
                let module = if rust_path_keyword(first) {
                    self.scopes.get(scope)?.module?
                } else {
                    self.module_seeing(first, scope)?
                };
                Some((self.version.function_at(module, &path, name)?, args))
            }
            "field_expression" => {
                let name = named("field")?;
                let args = RustArgs::Dot(rust_arg_count(call)?);
                let ty = self.receiver(callee.child_by_field_name("value")?, scope)?;
                let (home, ty) = self.type_at(ty, scope)?;
                let key = (home, ty, name);
                // A trait method may be found before an inherent one.
                let sig = self.version.sig(key)?;
                let ambiguous = sig.inherent && self.version.trait_fns.contains(name);
                (!ambiguous).then_some((key, args))
            }
            _ => None,
        }
    }

    /// The type of the merge that `name` (or `Self`) means in a scope: its
    /// module and its name.
    fn type_at(&mut self, name: &'a str, scope: usize) -> Option<(usize, &'a str)> {
        let name = if name == "Self" {
            rust_container(self.scopes.get(scope)?.container?, self.src)?
        } else {
            name
        };
        let module = self.module_seeing(name, scope)?;
        let steps = &mut { RUST_LOOKUP_STEPS };
        Some((self.version.type_home(module, name, steps)?, name))
    }

    /// The module around a scope, if the type or module `name` means the same
    /// in the scope as in that module: no type parameter and no item or
    /// import of a function body hides it.
    fn module_seeing(&mut self, name: &'a str, scope: usize) -> Option<usize> {
        let RustScope { module, region, .. } = *self.scopes.get(scope)?;
        let mut around = Some(scope);
        while let Some(s) = around.and_then(|i| self.scopes.get(i)) {
            if s.node
                .is_some_and(|n| rust_has_type_param(n, name, self.src))
            {
                return None;
            }
            around = s.parent;
        }
        if let Some(region) = region {
            self.bindings(region, name).as_ref()?;
        }
        module
    }

    /// The name of the type of `x` in `x.k(..)`, for `self` and for a
    /// variable whose only binding in the function tells it.
    fn receiver(&mut self, value: Node<'t>, scope: usize) -> Option<&'a str> {
        let src = self.src;
        let function = self.scopes.get(scope)?.function?;
        if value.kind() == "self" {
            let params = function.child_by_field_name("parameters")?;
            let mut cursor = params.walk();
            let own = params
                .named_children(&mut cursor)
                .find(|p| rust_is_self(*p))?;
            return match own.child_by_field_name("type") {
                Some(ty) => rust_pointee_name(ty, src),
                None => Some("Self"),
            };
        }
        if value.kind() != "identifier" {
            return None;
        }
        let name = text(value, src)?;
        let [(binding, reach)] = self.bindings(function, name).as_ref()?.as_slice() else {
            return None;
        };
        let holder = binding.parent()?;
        if !reach.contains(&value.start_byte())
            || holder.child_by_field_name("pattern") != Some(*binding)
        {
            return None;
        }
        match (holder.kind(), holder.child_by_field_name("type")) {
            ("parameter" | "let_declaration", Some(ty)) => rust_pointee_name(ty, src),
            ("let_declaration", None) => {
                let value = holder.child_by_field_name("value")?;
                match value.kind() {
                    "struct_expression" => rust_type_name(value.child_by_field_name("name")?, src),
                    "call_expression" => {
                        let callee = rust_callee(value).filter(|c| c.kind() == "scoped_identifier");
                        let field = |f: &str| callee?.child_by_field_name(f);
                        let ty = rust_type_name(field("path")?, src)?;
                        let maker = text(field("name")?, src)?;
                        let (home, own) = self.type_at(ty, scope)?;
                        let sig = self.version.sig((home, own, maker))?;
                        sig.returns_own.then_some(ty)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn bindings(&mut self, region: Node<'t>, name: &'a str) -> &RustBindings<'t> {
        let src = self.src;
        self.bindings
            .entry((region.id(), name))
            .or_insert_with(|| rust_bindings(region, name, src))
    }
}

/// See [`RustBindings`]. A binding whose reach is not certain reaches the
/// whole region.
fn rust_bindings<'t>(region: Node<'t>, name: &str, src: &str) -> RustBindings<'t> {
    let is_name = |n: Node| text(n, src) == Some(name);
    let mut out = Vec::new();
    // A node, the reach of what it binds if it is in a pattern, and the end
    // of the block around it.
    let mut stack = vec![(region, None::<Range<usize>>, region.end_byte())];
    while let Some((node, bound, end)) = stack.pop() {
        let kind = node.kind();
        match kind {
            "identifier" | "shorthand_field_identifier" => {
                if let Some(reach) = bound.filter(|_| is_name(node)) {
                    out.push((node, reach));
                }
                continue;
            }
            "function_item" | "const_item" | "static_item" | "struct_item" | "enum_item"
            | "union_item" | "trait_item" | "type_item" | "mod_item" | "const_parameter"
            | "type_parameter"
                if node != region && node.child_by_field_name("name").is_some_and(is_name) =>
            {
                return None;
            }
            "use_declaration" => {
                let mut hides = false;
                rust_imports(node, src, |n, _| hides |= n.is_none() || n == Some(name));
                if hides {
                    return None;
                }
                continue;
            }
            _ => {}
        }
        let end = if kind == "block" {
            node.end_byte()
        } else {
            end
        };
        let mut cursor = node.walk();
        let mut more = cursor.goto_first_child();
        while more {
            let child = cursor.node();
            let reach = match (kind, cursor.field_name()) {
                // Code, or the path of a pattern: it binds nothing.
                ("match_pattern", Some("condition"))
                | ("tuple_struct_pattern" | "struct_pattern", Some("type")) => None,
                _ if child.kind() == "block" => None,
                ("let_declaration", Some("pattern")) => Some(node.end_byte()..end),
                ("closure_expression", Some("parameters")) => Some(node.byte_range()),
                (_, Some("pattern")) => bound.clone().or_else(|| Some(region.byte_range())),
                _ => bound.clone(),
            };
            if child.is_named() {
                stack.push((child, reach, end));
            }
            more = cursor.goto_next_sibling();
        }
    }
    Some(out)
}

/// Call `bind` for every name a `use` binds, with its whole path (`None` if it
/// is renamed or can't be read); for a glob import, with no name and the path
/// before the `*`.
fn rust_imports<'a>(
    declaration: Node,
    src: &'a str,
    mut bind: impl FnMut(Option<&'a str>, Option<Vec<&'a str>>),
) {
    let Some(argument) = declaration.child_by_field_name("argument") else {
        return;
    };
    // `path` behind the path in front of a list.
    let join = |prefix: &[&'a str], path: Node| {
        let path = rust_segments(path, src)?;
        Some([prefix, path.as_slice()].concat())
    };
    let mut stack: Vec<(Node, Vec<&'a str>)> = vec![(argument, Vec::new())];
    while let Some((node, prefix)) = stack.pop() {
        match node.kind() {
            // `use a::k::{self}` binds `k`.
            "self" => {
                if let Some(&name) = prefix.last() {
                    bind(Some(name), Some(prefix));
                }
            }
            "identifier" | "scoped_identifier" => {
                let path = join(&prefix, node);
                bind(path.as_ref().and_then(|p| p.last().copied()), path);
            }
            "use_as_clause" => {
                let alias = node.child_by_field_name("alias");
                bind(alias.and_then(|n| text(n, src)), None);
            }
            "use_wildcard" => {
                let path = match node.named_child(0) {
                    Some(path) => join(&prefix, path),
                    None => Some(prefix),
                };
                bind(None, path);
            }
            "use_list" => {
                let mut cursor = node.walk();
                stack.extend(
                    node.named_children(&mut cursor)
                        .map(|c| (c, prefix.clone())),
                );
            }
            "scoped_use_list" => {
                // Without a path it is `::{..}`; what can't be read is as
                // unknown as another crate.
                let path = node.child_by_field_name("path");
                let inner = path.and_then(|p| join(&prefix, p));
                let inner = inner.unwrap_or_else(|| vec![""]);
                stack.extend(node.child_by_field_name("list").map(|l| (l, inner)));
            }
            _ => {}
        }
    }
}

/// The names of a path such as `crate::m::T`, without the type arguments of
/// the last. A leading `::` gives an empty first name, which no module has.
/// `None` for a path with anything else in it.
fn rust_segments<'a>(path: Node, src: &'a str) -> Option<Vec<&'a str>> {
    let mut node = match path.kind() {
        "generic_type" | "generic_type_with_turbofish" => path.child_by_field_name("type")?,
        _ => path,
    };
    let mut names = Vec::new();
    // A loop, as a path may be long.
    while matches!(node.kind(), "scoped_identifier" | "scoped_type_identifier") {
        names.push(text(node.child_by_field_name("name")?, src)?);
        let Some(path) = node.child_by_field_name("path") else {
            names.push("");
            names.reverse();
            return Some(names);
        };
        node = path;
    }
    let plain = matches!(
        node.kind(),
        "identifier" | "type_identifier" | "crate" | "self" | "super"
    );
    names.push(text(node, src).filter(|_| plain)?);
    names.reverse();
    Some(names)
}

/// Whether a name in a path means a module by its position.
fn rust_path_keyword(name: &str) -> bool {
    matches!(name, "crate" | "self" | "super")
}

/// The signature of a function of the type or trait `owner`; `None` if a
/// parameter is of a form not known.
fn rust_sig(function: Node, src: &str, owner: Option<&str>, inherent: bool) -> Option<RustSig> {
    let list = function.child_by_field_name("parameters")?;
    let (mut params, mut has_self) = (0, false);
    let mut cursor = list.walk();
    for p in list.named_children(&mut cursor) {
        match p.kind() {
            _ if rust_is_self(p) => has_self = true,
            "parameter" => params += 1,
            _ if c_comment(p) => {}
            _ => return None,
        }
    }
    let returned = function
        .child_by_field_name("return_type")
        .and_then(|t| rust_type_name(t, src));
    let mut cursor = function.walk();
    // The call of an `async fn` returns a future.
    let is_async = function
        .named_children(&mut cursor)
        .filter(|c| c.kind() == "function_modifiers")
        .filter_map(|c| text(c, src))
        .any(|m| m.contains("async"));
    let own = returned.is_some_and(|t| t == "Self" || Some(t) == owner);
    Some(RustSig {
        params,
        has_self,
        returns_own: own && !is_async,
        inherent,
    })
}

/// The fields of a `struct_item` or `enum_variant`, as the parameters of its
/// constructor; `None` unless it has a tuple body whose fields are certain.
fn rust_constructor_sig(item: Node, src: &str) -> Option<RustSig> {
    let body = item
        .child_by_field_name("body")
        .filter(|b| b.kind() == "ordered_field_declaration_list")?;
    let mut params = 0;
    let mut cursor = body.walk();
    for field in body.named_children(&mut cursor) {
        match field.kind() {
            "attribute_item" => {
                // Any other is for a derive, and can't change the count.
                if matches!(rust_attribute_name(field, src)?, "cfg" | "cfg_attr") {
                    return None;
                }
            }
            "visibility_modifier" => {}
            _ if c_comment(field) => {}
            _ => params += 1,
        }
    }
    Some(RustSig {
        params,
        has_self: false,
        returns_own: false,
        inherent: false,
    })
}

/// Whether a parameter is `self`, `&mut self` or `self: ..`.
fn rust_is_self(param: Node) -> bool {
    param.kind() == "self_parameter"
        || param
            .child_by_field_name("pattern")
            .is_some_and(|p| p.kind() == "self")
}

/// The path of an `attribute_item`: `a::b` for `#[a::b(..)]`.
fn rust_attribute_name<'a>(item: Node, src: &'a str) -> Option<&'a str> {
    text(item.named_child(0)?.named_child(0)?, src)
}

fn rust_attribute_keeps(item: Node, src: &str) -> bool {
    rust_attribute_name(item, src).is_some_and(|name| RUST_KEEPS_SIGNATURE.contains(&name))
}

/// The name of the type of an `impl`, or of a trait; `None` for a type that
/// is not a plain name, or is a type parameter of the `impl`.
fn rust_container<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let field = if node.kind() == "impl_item" {
        "type"
    } else {
        "name"
    };
    let name = rust_type_name(node.child_by_field_name(field)?, src)?;
    (!rust_has_type_param(node, name, src)).then_some(name)
}

/// `T` for `T` and `T<..>`, as a type or in a path.
fn rust_type_name<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let node = match node.kind() {
        "generic_type" | "generic_type_with_turbofish" => node.child_by_field_name("type")?,
        _ => node,
    };
    matches!(node.kind(), "type_identifier" | "identifier").then(|| text(node, src))?
}

/// `T` for `T`, `&T` and `&mut T`.
fn rust_pointee_name<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let node = match node.kind() {
        "reference_type" => node.child_by_field_name("type")?,
        _ => node,
    };
    rust_type_name(node, src)
}

fn rust_has_type_param(item: Node, name: &str, src: &str) -> bool {
    let Some(params) = item.child_by_field_name("type_parameters") else {
        return false;
    };
    let mut cursor = params.walk();
    let found = params
        .named_children(&mut cursor)
        .filter_map(|p| p.child_by_field_name("name"))
        .any(|n| text(n, src) == Some(name));
    found
}

/// What a call calls, without type arguments (`k::<u8>`).
fn rust_callee(call: Node) -> Option<Node> {
    let callee = call.child_by_field_name("function")?;
    match callee.kind() {
        "generic_function" => callee.child_by_field_name("function"),
        _ => Some(callee),
    }
}

/// `None` if an argument has an attribute, which may remove it.
fn rust_arg_count(call: Node) -> Option<usize> {
    let args = call.child_by_field_name("arguments")?;
    let mut n = 0;
    let mut cursor = args.walk();
    for arg in args.named_children(&mut cursor) {
        match arg.kind() {
            "attribute_item" => return None,
            _ if c_comment(arg) => {}
            _ => n += 1,
        }
    }
    Some(n)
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
    fn a_rust_file_has_a_place_in_its_crate() {
        let module = |krate, path: &[&'static str]| Some(RustPlace::Module(krate, path.to_vec()));
        for (path, place) in [
            ("src/lib.rs", Some(RustPlace::Root(""))),
            ("crates/x/src/main.rs", Some(RustPlace::Root("crates/x/"))),
            ("src/a.rs", module("", &["a"])),
            ("/w/src/a/b.rs", module("/w/", &["a", "b"])),
            ("src/x/src/a/b/mod.rs", module("src/x/", &["a", "b"])),
            ("src/bin/x.rs", Some(RustPlace::OwnRoot)),
            ("src/bin/x/main.rs", Some(RustPlace::OwnRoot)),
            ("x/tests/a.rs", Some(RustPlace::OwnRoot)),
            ("benches/a.rs", Some(RustPlace::OwnRoot)),
            ("examples/a.rs", Some(RustPlace::OwnRoot)),
            ("build.rs", Some(RustPlace::OwnRoot)),
            ("src/bin/x/a.rs", None),
            ("src/a/lib.rs", None),
            ("src/mod.rs", None),
            ("tests/common/mod.rs", None),
            ("a.rs", None),
            ("src/a", None),
        ] {
            assert_eq!(rust_place(path), place, "{path}");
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
                None,
                true,
                &GoPackages {
                    dirs: HashMap::new(),
                    modules: &[],
                },
                PyScope::default(),
            )
            .expect(src);
            // Go functions are keyed by their package (`package p`, no path).
            let package = if lang == Language::Go && callee == Callee::Function {
                Package { name: "p", dir: "" }
            } else {
                Package::default()
            };
            assert_eq!(got.defs.get(&(callee, package, name)), Some(&want), "{src}");
        }
    }

    #[test]
    fn other_languages_yield_no_findings() {
        let base = "fn g(a: i32) -> i32 {\n    a\n}\n\nfn main() {}\n";
        let ours = "fn g(a: i32, b: i32) -> i32 {\n    a + b\n}\n\nfn main() {}\n";
        let theirs = "fn g(a: i32) -> i32 {\n    a\n}\n\nfn main() {\n    g(1);\n}\n";
        let merged = "fn g(a: i32, b: i32) -> i32 {\n    a + b\n}\n\nfn main() {\n    g(1);\n}\n";
        let findings = check_merge(&[FileVersions {
            path: "notes.txt",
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
            (
                "example.com/m/internal/util",
                Some(("util", "internal/util")),
            ),
            ("example.com/m/notinternal/util", None),
            ("example.com/m/pkg/a", None),
            ("x", Some(("x", "x"))),
            ("example.com/m/xx", None),
        ] {
            let packages = GoPackages {
                dirs: packages.clone(),
                modules: &[],
            };
            let want = want.map(|(name, dir)| Package { name, dir });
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
            ("example.com/m", Some(("m", ""))),
            (
                "example.com/m/internal/util",
                Some(("util", "internal/util")),
            ),
            ("example.com/m/tools", Some(("tools", "tools"))),
            ("example.com/m/tools/gen", Some(("gen", "tools/gen"))),
            // A directory that is no package of the merge, or whose files
            // disagree on the package name.
            ("example.com/m/util", None),
            ("example.com/m/pkg/a", None),
            // Outside every module: never a package of the merge.
            ("example.com/other/internal/util", None),
            ("internal/util", None),
            ("example.com/mx", None),
        ] {
            let want = want.map(|(name, dir)| Package { name, dir });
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
