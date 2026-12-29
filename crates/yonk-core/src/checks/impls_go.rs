//! Part of check 5, [`FindingKind::MissingField`]: one side adds a method to
//! a Go interface or changes the signature of one, the other adds a type,
//! written for the old interface, and uses it as that interface: an assertion
//! (`var _ I = T{}`, `&T{}` or `(*T)(nil)`), a `return T{}`, an argument
//! (`Use(T{})`), or a value in a literal (`map[string]I{"t": T{}}`). Git merges
//! this cleanly, but the result does not compile.
//!
//! # What counts
//!
//! Go interfaces are implicit, so only explicit uses of `T{}`, `&T{}` or
//! `(*T)(nil)` are judged:
//!
//! - a package-level assertion;
//! - a `return` from a function or method whose only result is `I`;
//! - an argument of a function of the same package, where the parameter is `I`;
//! - a value in a map, slice or array literal whose element type is `I`;
//! - a field of a struct literal, by name or by position, where a struct of the
//!   same package declares the field as `I`;
//! - an assignment `x = C{}` to a variable that the function around it declares
//!   as `var x I`, also as one of several names or with a value. It must come
//!   after the declaration and inside its block, which includes nested blocks
//!   and closures;
//! - an argument of `append(x, C{})` after the first, and a send `ch <- C{}`, to
//!   a variable declared in the same way as `[]I`, `chan I` or `chan<- I`, or to
//!   a parameter of that type of the function around it;
//! - a conversion `I(C{})`.
//!
//! The type and the interface must both be declared, in full, by the merge's
//! files of one package (a directory and a package name).
//!
//! The type lacks a method that the interface gained, or it has a method with
//! the signature from before the change. Parameter names don't matter. The two
//! signatures must be certain to differ: in the number of parameters or
//! results, in `...`, or in a pair of types such as `int` and `string` or `T`
//! and `*T`. Two names of types may stand for the same type (`type A = B`, in a
//! file that the check can't see), so they are never a difference.
//!
//! The check can't see the files of the package that the merge left alone, and
//! one of them may define the method. So the type must be new: base declares
//! no `T` in the merge's files, and an unchanged file can't have a method of a
//! type that base lacks.
//!
//! A use that one side adds of a type from base is judged only if the check is
//! given the repository: [`super::check_merge_in`], which the CLI uses, gives
//! it, and [`super::check_merge`] has none, so it stays silent. Every use above
//! but the package-level assertion counts. All versions must then declare `C`
//! once, in full, in the merge's files, and neither base nor the side that
//! changed the interface may have a use of `C` as `I` that the check sees. The
//! unchanged Go files of the directory are read last. Nothing is reported if
//! they can't be listed or read, or if one has `//go:generate`, an alias of `C`,
//! or both `C` and the name of a gained method.
//!
//! A package may declare its own `append`. So an `append` counts only for a type
//! of base, where the unchanged files are read, and only if no file of the
//! package seems to declare the name.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: embedded fields and interfaces, type parameters, aliases of the type,
//! names declared twice, build constraints (another file may declare the
//! interface again), `//go:generate` (it may write the method), and a file
//! without a path (its package is unknown). Any use but an assertion is also
//! left out in a file that uses cgo and in a directory that the `go` command
//! ignores. An argument or a value in a literal is left out when the function
//! or method around it declares one of the names, or has type parameters, and
//! when the called function or the struct is generic. An assignment, an
//! `append` and a send are left out for the same names and type parameters, and
//! when anything else in the function, also in an inner scope, declares `x`
//! too. A type and an interface give one finding: for the assertion if there is
//! one, else for the first use.
//!
//! # An interface of another package
//!
//! These uses are judged for an imported interface too:
//!
//! - a package-level variable, `var _ a.I = C{}` or `var X a.I = C{}`;
//! - a `return` where the result is `a.I`, also as one of several, if it lists a
//!   value for each (`return C{}, nil`);
//! - an argument of a method, `s.Use(C{})`, where `s` is a parameter `a.S` or
//!   `*a.S` of the function around the call, and package `a` declares the
//!   method with a parameter `I`.
//!
//! The type and the use are in one package, the interface in another one of the
//! same module, and both keep the rules above. A changed signature counts only
//! if the old one names no type of the interface's package, which the two
//! packages write differently.
//!
//! The argument is left out unless it is certain which method is called: the
//! function declares `s` once and `C` never, and the merge's files declare `S`,
//! without type parameters or embedded fields, and exactly one such method, in
//! files that are in every build and are not tests.
//!
//! The nearest `go.mod` decides which directory an import path names, so
//! without a known one nothing is reported here. The import may have an alias
//! (`q.I`); without one, the package's name must be the one used. Nothing is
//! reported either when a module or the import path differs between versions,
//! or when a directory is one that the `go` command ignores or `vendor`.
//! [`super::check_merge`] sees only the `go.mod` files of the merge;
//! [`super::check_merge_in`], which the CLI uses, reads the others from the
//! repository.
//!
//! # Type assertions and type switches
//!
//! Go rejects `i.(C)` and `case C:` in a `switch i.(type)` when `i` is an
//! interface with a method that `C` lacks. So one side may add a method to `I`
//! while the other adds such a use of a type `C` of base. The use, the type and
//! the interface may each be in another package of the module, and `*C` counts
//! like `C`.
//!
//! `i` must be a parameter `I` or `a.I` of the function around the use, or a
//! variable that it declares as `var i I`, used in its scope. The function
//! declares `i` once and none of the names of the type and the interface, and it
//! has no type parameters. The side with the use must have added the first one of
//! `C` on an `I`, and `C` must have had all the methods there. As for the other
//! uses of a type of base, all versions declare `C` once, in full, and the
//! unchanged files of its directory are read last. A target that is an interface
//! is always allowed, so it never counts. Each package with such a use gets one
//! finding for a type and an interface, and none if the type has another finding
//! of this check.
//!
//! # Still missed
//!
//! In either package: a return inside a closure, generic functions and methods
//! of generic types, the value of a variable in a function (`var x I = C{}`),
//! several names in one `var` with values, and `return x`. Also dot imports.
//!
//! Of the uses of a type that base has: all of them without a repository. With
//! one, the assertion `var _ I = C{}`, every use as an interface of another
//! package, a type with a method for the old interface in an unchanged file, a
//! function or struct that an unchanged file declares, and a use that is new
//! only because the lines around the value changed (`return C{}` on its own line,
//! in a function whose result was `any`).
//!
//! Of `append` and the sends: an `x` that is a field, a package-level variable, a
//! parameter of a closure, a variadic parameter, a named result or set by `:=`,
//! and a slice written in place (`append([]I{}, C{})`). Also an `append` of a
//! type that base lacks.
//!
//! Of the assignments: to a variable `a.I`, a package-level variable, a
//! parameter or a field, several at once (`x, y = C{}, D{}`), and to an `x` whose
//! name the function declares twice.
//!
//! For an interface of the same package: a result in parentheses or one of
//! several, a variable with a name (`var x I = C{}`), and calls of methods.
//!
//! When a `type (...)` group that shares lines between its types declares the
//! interface or the type: every use as an interface of the same package but an
//! assertion, and as one of another package a variable with a name, a result in
//! parentheses or one of several, and an argument.
//!
//! Of the arguments and literals: a method of anything but a parameter `a.S` or
//! `*a.S` (a local variable, a field, the result of a call), a method whose
//! parameter is an interface of a third package, functions and structs of other
//! packages, literals with interfaces of other packages, the arguments for
//! `...I`, conversions to an interface of another package (`a.I(C{})`), map
//! keys, literals of a named map or slice type, and nested literals that leave
//! out their type (`map[string][]I{"c": {C{}}}`).
//!
//! Of the type assertions and type switches: any operand but a parameter or a
//! local `var` (a field, the result of a call, a variable set by `:=`),
//! `switch i := i.(type)`, the parameters of a closure, generic functions, an
//! interface that only changed a signature, and all of them without a repository.
//!
//! Of the signatures: a change between two named types or in a function,
//! channel, array, struct or generic type, and a gained method that the type
//! has with another signature.
//!
//! # Cost
//!
//! The top-level declarations of the merged files, when their text has the
//! word `interface` and either `var` or, if a `go.mod` is known, `return`, and
//! the bodies of the functions with a result like `a.I`; those of the other
//! versions only when the merged files have a use to judge.
//!
//! For the other uses as an interface of the same package, the entities and
//! texts are enough to see that one side changed the methods of an interface
//! and the other added a type in its directory and something that may use it
//! ([`grown_interfaces`]). With a repository, a new line with a value of a type
//! of base also counts, unless it only sets a variable in a file without `var`
//! (`x := C{}` never counts). Only then are the declarations of the directory
//! read for it, with the bodies of its functions. The repository is asked only
//! about a use that would otherwise be reported.
//!
//! In the same way, a variable with a name, one of several results and an
//! argument of a method are read only if one side changed the methods of an
//! exported interface, and the other added a type and a value of it in a file
//! with an import ([`grown_abroad`]). The bodies read for the arguments are
//! those of the functions with a parameter `a.S` or `*a.S`.
//!
//! Type assertions and type switches are read only with a repository, if one side
//! changed the methods of an interface and the other a file with `.(`
//! ([`adds_narrowing`]), and only in the functions whose text has it.

use super::arity::{go_param_list, GoModules, ParamRole};
use super::fields::go_struct_members;
use super::{
    go_dir, mentions, strip_dup_suffix, FileAnalysis, Finding, FindingKind, MergeSide, RepoFiles,
    BASE, MERGED, OURS, THEIRS,
};
use crate::entity::EntityKind;
use crate::Language;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::Node;

/// `GOOS` and `GOARCH` values that constrain a file by its name
/// (`x_linux.go`), from Go's `internal/syslist`.
const PLATFORMS: &[&str] = &[
    "aix",
    "android",
    "darwin",
    "dragonfly",
    "freebsd",
    "hurd",
    "illumos",
    "ios",
    "js",
    "linux",
    "nacl",
    "netbsd",
    "openbsd",
    "plan9",
    "solaris",
    "wasip1",
    "windows",
    "zos",
    "386",
    "amd64",
    "amd64p32",
    "arm",
    "armbe",
    "arm64",
    "arm64be",
    "loong64",
    "mips",
    "mipsle",
    "mips64",
    "mips64le",
    "mips64p32",
    "mips64p32le",
    "ppc",
    "ppc64",
    "ppc64le",
    "riscv",
    "riscv64",
    "s390",
    "s390x",
    "sparc",
    "sparc64",
    "wasm",
];

/// The predeclared types. `byte`, `rune` and `any` are other names of types.
const BASIC: &[&str] = &[
    "any",
    "bool",
    "byte",
    "complex128",
    "complex64",
    "error",
    "float32",
    "float64",
    "int",
    "int16",
    "int32",
    "int64",
    "int8",
    "rune",
    "string",
    "uint",
    "uint16",
    "uint32",
    "uint64",
    "uint8",
    "uintptr",
];

/// Run this check over the analyzed files (see [`super::run`]). `repo`, if there
/// is one, is asked for the methods that files the merge left alone give a type
/// of base.
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    modules: &GoModules,
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let files: Vec<&FileAnalysis> = files
        .iter()
        .filter(|f| f.lang == Language::Go && f.path.is_some())
        .collect();
    let any_has = |word: &str| files.iter().any(|f| f.src[MERGED].contains(word));
    let resolves = !modules[MERGED].is_empty();
    if !any_has("interface") {
        return;
    }
    let grown = grown_interfaces(&files, repo.is_some());
    let abroad = match resolves {
        true => grown_abroad(&files),
        false => BTreeSet::new(),
    };
    let may_use = any_has("var") || resolves && any_has("return");
    // Without a repository, none of them can be reported.
    let narrowing = repo.is_some() && adds_narrowing(&files);
    if grown.is_empty() && abroad.is_empty() && !may_use && !narrowing {
        return;
    }
    // A file that can't be read may define anything.
    let readable = |f: &&FileAnalysis| (0..4).all(|v| f.tree_ok(v));
    if !files.iter().all(readable) {
        return;
    }
    let Some(merged) = collect(&files, MERGED, &grown, &abroad, narrowing) else {
        return;
    };
    let used = |p: &Pkg| {
        let abroad = !p.foreign.is_empty() || !p.calls.is_empty();
        !p.asserts.is_empty() || !p.uses.is_empty() || !p.narrowed.is_empty() || resolves && abroad
    };
    if !merged.values().any(used) {
        return;
    }
    let (Some(base), Some(ours), Some(theirs)) = (
        collect(&files, BASE, &grown, &abroad, narrowing),
        collect(&files, OURS, &grown, &abroad, narrowing),
        collect(&files, THEIRS, &grown, &abroad, narrowing),
    ) else {
        return;
    };
    let mut versions = [base, ours, theirs, merged];
    let called = Merge {
        files: &files,
        versions: &versions,
        modules,
        repo,
    }
    .called();
    for (v, key, used) in called {
        if let Some(pkg) = versions[v].get_mut(&key) {
            pkg.foreign.push(used);
        }
    }
    let merge = Merge {
        files: &files,
        versions: &versions,
        modules,
        repo,
    };
    let may_change = |key: PkgKey, pkg: &Pkg| {
        let generates = |&i: &usize| files[i].src[MERGED].contains("//go:generate");
        pkg.files.iter().any(generates) || opaque.iter().any(|t| in_package(t, key.1))
    };
    let hidden = |ty: &str| opaque.iter().any(|t| mentions(t, ty));
    let earlier = out.len();
    for (&key, pkg) in &versions[MERGED] {
        if may_change(key, pkg) {
            continue;
        }
        if let Some(pkgs) = merge.everywhere(key) {
            let mut reported = BTreeSet::new();
            for (&(ty, iface), at) in &pkg.asserts {
                if hidden(ty) {
                    continue;
                }
                if let Some(finding) = merge.judge(pkgs, ty, iface, at) {
                    reported.insert((ty, iface));
                    out.push(finding);
                }
            }
            let mut pairs: BTreeMap<(&str, &str), Vec<&Foreign>> = BTreeMap::new();
            for u in pkg.uses.iter().filter(|u| !hidden(u.ty)) {
                pairs.entry((u.ty, u.iface)).or_default().push(u);
            }
            pairs.retain(|pair, _| !reported.contains(pair));
            for uses in pairs.values() {
                out.extend(merge.judge_used(key, pkgs, uses));
            }
        }
        if !resolves {
            continue;
        }
        // The uses of each pair of a type and an interface.
        let mut pairs: BTreeMap<(&str, PkgKey, &str), Vec<&Foreign>> = BTreeMap::new();
        for u in pkg.foreign.iter().filter(|u| !hidden(u.ty)) {
            if let Some(from) = merge.imported(key, u.file, u.qualifier, MERGED) {
                pairs.entry((u.ty, from, u.iface)).or_default().push(u);
            }
        }
        for ((_, from, _), uses) in pairs {
            let source = versions[MERGED].get(&from);
            if source.is_some_and(|p| !may_change(from, p)) {
                out.extend(merge.judge_foreign(key, from, &uses));
            }
        }
    }
    if !narrowing {
        return;
    }
    let found = out.iter().skip(earlier);
    let reported: BTreeSet<String> = found.map(|f| f.symbol.clone()).collect();
    let settled = |key: PkgKey| {
        let pkg = versions[MERGED].get(&key);
        !ignored_dir(key.0) && pkg.is_some_and(|p| !may_change(key, p))
    };
    for (&key, pkg) in &versions[MERGED] {
        let mut targets: BTreeMap<Target, Vec<&Narrowed>> = BTreeMap::new();
        for n in &pkg.narrowed {
            if let Some(target) = merge.target(key, n, MERGED) {
                targets.entry(target).or_default().push(n);
            }
        }
        for (target, uses) in targets {
            let clear = [key, target.type_pkg, target.iface_pkg]
                .into_iter()
                .all(settled);
            if clear && !hidden(target.ty) && !reported.contains(target.ty) {
                out.extend(merge.judge_narrowed(key, target, &uses));
            }
        }
    }
}

/// Names of interfaces, each after the directory of its package.
type Names<'f> = BTreeSet<(&'f str, &'f str)>;

/// The interfaces of base whose methods one side may have added to or changed
/// while the other side added a type to the directory and changed a file there
/// that has a `return` or a value of the type; if `with_base`, also while the
/// other side added a use of a type of base there. Reads no tree, so
/// what it finds is only worth a closer look.
fn grown_interfaces<'f>(files: &[&'f FileAnalysis], with_base: bool) -> Names<'f> {
    let dirs = |v: usize| {
        let dirs = changed(files, v).map(|(dir, _)| dir);
        dirs.collect::<HashSet<_>>()
    };
    let (ours, theirs) = (dirs(OURS), dirs(THEIRS));
    let mut grown = Names::new();
    if ours.is_disjoint(&theirs) {
        return grown;
    }
    let base = base_types(files);
    for (v, user) in [(OURS, THEIRS), (THEIRS, OURS)] {
        let returning: HashSet<&str> = changed(files, user)
            .filter(|(_, f)| f.src[user].contains("return"))
            .map(|(dir, _)| dir)
            .collect();
        let typed: HashSet<&str> = changed(files, user)
            .filter(|&(dir, f)| {
                let is_new = |name| is_plain(name) && !base.contains_key(&(dir, name));
                let adds_type = types(f, user).any(|(name, _)| {
                    let has_value = || has_value(files, user, (dir, name), "");
                    is_new(name) && (returning.contains(dir) || has_value())
                });
                adds_type || with_base && adds_use(f, user, |ty| base.get(&(dir, ty)).copied())
            })
            .map(|(dir, _)| dir)
            .collect();
        grown.extend(edited_interfaces(files, &base, v, |dir| {
            typed.contains(dir)
        }));
    }
    grown
}

/// The names of the exported interfaces of base, in any directory, whose
/// methods one side may have added to or changed while the other side added a
/// type and a value of it in a file with an import. Reads no tree either.
fn grown_abroad<'f>(files: &[&'f FileAnalysis]) -> BTreeSet<&'f str> {
    let mut grown = BTreeSet::new();
    if [OURS, THEIRS]
        .iter()
        .any(|&v| changed(files, v).next().is_none())
    {
        return grown;
    }
    let base = base_types(files);
    for (v, user) in [(OURS, THEIRS), (THEIRS, OURS)] {
        let mut names = edited_interfaces(files, &base, v, |_| true);
        names.retain(|(_, name)| is_exported(name));
        let adds_type = || {
            changed(files, user).any(|(dir, f)| {
                types(f, user).any(|(name, _)| {
                    is_plain(name)
                        && !base.contains_key(&(dir, name))
                        && has_value(files, user, (dir, name), "import")
                })
            })
        };
        if !names.is_empty() && adds_type() {
            grown.extend(names.into_iter().map(|(_, name)| name));
        }
    }
    grown
}

/// Whether one side may have changed the methods of an interface of base while
/// the other side changed a file that has a type assertion or a type switch.
/// Reads no tree either.
fn adds_narrowing(files: &[&FileAnalysis]) -> bool {
    [(OURS, THEIRS), (THEIRS, OURS)]
        .into_iter()
        .any(|(v, user)| {
            changed(files, user).any(|(_, f)| f.src[user].contains(".("))
                && !edited_interfaces(files, &base_types(files), v, |_| true).is_empty()
        })
}

/// The files that version `v` changed, each after its directory.
fn changed<'s, 'f, 'a>(
    files: &'s [&'f FileAnalysis<'a>],
    v: usize,
) -> impl Iterator<Item = (&'f str, &'f FileAnalysis<'a>)> + 's {
    let files = files.iter().copied();
    files
        .filter(move |f| f.src[v] != f.src[BASE])
        .filter_map(|f| Some((go_dir(f.path?), f)))
}

/// The texts of the types of base, by directory and name.
fn base_types<'f>(files: &[&'f FileAnalysis]) -> HashMap<(&'f str, &'f str), &'f str> {
    files
        .iter()
        .filter_map(|f| Some((go_dir(f.path?), *f)))
        .flat_map(|(dir, f)| types(f, BASE).map(move |(name, text)| ((dir, name), text)))
        .collect()
}

/// Not a member (`I.Run`), a closing brace (`I }`) or a group (`type (`).
fn is_plain(name: &str) -> bool {
    !name.contains(['.', ' ', '('])
}

/// Whether a file that version `v` changed in `dir` has `word` and may have a
/// value of type `name`.
fn has_value(files: &[&FileAnalysis], v: usize, (dir, name): (&str, &str), word: &str) -> bool {
    let forms = [format!("{name}{{"), format!("*{name})(")];
    changed(files, v)
        .filter(|(d, f)| *d == dir && f.src[v].contains(word))
        .any(|(_, f)| forms.iter().any(|form| f.src[v].contains(form)))
}

/// Whether version `v` of `f` has a line more often than base that may use a
/// value of a type of base as an interface. `type_text` gives the text of such a
/// type.
fn adds_use<'t>(f: &FileAnalysis, v: usize, type_text: impl Fn(&str) -> Option<&'t str>) -> bool {
    let has_var = f.src[v].contains("var");
    let may_use =
        |line: &&str| has_var && assigns(line, &type_text) || passes_value(line, &type_text);
    let mut added: HashMap<&str, usize> = HashMap::new();
    for line in f.src[v].lines().filter(may_use) {
        *added.entry(line).or_default() += 1;
    }
    if added.is_empty() {
        return false;
    }
    for line in f.src[BASE].lines() {
        if let Some(n) = added.get_mut(line) {
            *n = n.saturating_sub(1);
        }
    }
    added.values().any(|&n| n > 0)
}

/// Whether `line` has an assignment like `x = T{}`, `x = &T{}` or
/// `x = (*T)(nil)` of a type `T` that `type_text` knows.
fn assigns<'t>(line: &str, type_text: impl Fn(&str) -> Option<&'t str>) -> bool {
    line.match_indices('=').any(|(i, _)| {
        let value = line[i + 1..].trim_start();
        let value = value.trim_start_matches(['&', '(', '*', ' ']);
        let (name, rest) = first_name(value);
        !line[..i].ends_with(':') && rest.starts_with(['{', ')', ' ']) && type_text(name).is_some()
    })
}

/// Whether `line` has a value like `T{}`, `&T{}` or `(*T)(nil)` of a type `T`
/// that `type_text` knows, other than right after a `=`, or a literal like
/// `[]I{` of an interface.
fn passes_value<'t>(line: &str, type_text: impl Fn(&str) -> Option<&'t str>) -> bool {
    let is_set = |before: &str| before.trim_end_matches(['&', ' ', '\t']).ends_with('=');
    let literal = |i: usize| {
        let (before, name) = last_name(&line[..i]);
        type_text(name).is_some_and(|text| match before.ends_with(']') {
            true => text.contains("interface"),
            false => !before.ends_with('.') && !is_set(before),
        })
    };
    let nil = |i: usize| {
        let (before, name) = last_name(&line[..i]);
        let before = before.strip_suffix("(*");
        before.is_some_and(|before| !is_set(before)) && type_text(name).is_some()
    };
    line.match_indices('{').any(|(i, _)| literal(i))
        || line.match_indices(")(nil)").any(|(i, _)| nil(i))
}

/// The name that `text` ends with, which may be empty, after the rest.
fn last_name(text: &str) -> (&str, &str) {
    let rest = text.trim_end_matches(|c: char| c.is_alphanumeric() || c == '_');
    (rest, &text[rest.len()..])
}

/// The name that `text` starts with, which may be empty, and the rest.
fn first_name(text: &str) -> (&str, &str) {
    let end = text.find(|c: char| !c.is_alphanumeric() && c != '_');
    text.split_at(end.unwrap_or(text.len()))
}

/// Whether the text of a Go file may declare an alias of type `ty` or `*ty`
/// (`type D = C`), whose methods are those of `ty`.
fn may_alias(text: &str, ty: &str) -> bool {
    text.match_indices('=').any(|(i, _)| {
        let of = text[i + 1..].trim_start_matches(|c: char| c.is_whitespace() || "(*".contains(c));
        let (name, rest) = first_name(of);
        let rest = rest.trim_start_matches([' ', '\t', '\r', ')']);
        name == ty && (rest.is_empty() || rest.starts_with(['\n', ';', '/']))
    })
}

/// Whether the text of a Go file may declare `append` for its package or, as the
/// name of an import, for itself.
fn declares_append(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim_start();
        let (word, rest) = first_name(line);
        let (is_func, mut names) = match word {
            "func" => (true, rest.trim_start()),
            "var" | "const" | "type" | "import" => {
                (false, rest.trim_start_matches(['(', ' ', '\t']))
            }
            // Perhaps in a group.
            _ => (false, line),
        };
        loop {
            let (name, rest) = first_name(names);
            if name == "append" {
                return is_func || !rest.starts_with(['(', '.', ')']);
            }
            // `var x, append = f()`
            let Some(more) = rest.trim_start().strip_prefix(',') else {
                return false;
            };
            names = more.trim_start();
        }
    })
}

/// The interfaces in the directories `within` that base has and version `v`
/// may have given other methods.
fn edited_interfaces<'f>(
    files: &[&'f FileAnalysis],
    base: &HashMap<(&str, &str), &str>,
    v: usize,
    within: impl Fn(&str) -> bool,
) -> Names<'f> {
    let mut found = Names::new();
    for (dir, f) in changed(files, v).filter(|(dir, _)| within(dir)) {
        let edited = |name, text| {
            let before = base.get(&(dir, name));
            !before.is_some_and(|old| same_code(old, text))
        };
        // An interface on several lines has an entity for each method.
        let members: HashSet<&str> = types(f, v)
            .filter(|&(name, text)| edited(name, text))
            .filter_map(|(name, _)| Some(name.split_once('.')?.0))
            .collect();
        for (name, text) in types(f, v) {
            if is_plain(name)
                && text.contains("interface")
                && base.contains_key(&(dir, name))
                && (edited(name, text) || members.contains(name))
            {
                found.insert((dir, name));
            }
        }
    }
    found
}

/// Whether other packages can use `name`.
fn is_exported(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
}

/// Whether two texts are equal apart from indentation, empty lines and lines
/// that are only a comment.
fn same_code(a: &str, b: &str) -> bool {
    fn code(text: &str) -> impl Iterator<Item = &str> {
        let lines = text.lines().map(str::trim);
        lines.filter(|l| !l.is_empty() && !l.starts_with("//"))
    }
    code(a).eq(code(b))
}

/// The names and texts of the type entities in version `v` of `f`.
fn types<'f>(f: &'f FileAnalysis, v: usize) -> impl Iterator<Item = (&'f str, &'f str)> {
    let src: &'f str = f.src[v];
    f.entities[v]
        .iter()
        .filter(|e| e.kind == EntityKind::Type)
        .filter_map(move |e| Some((strip_dup_suffix(&e.name), src.get(e.span.clone())?)))
}

/// Whether a line of `text` starts with the clause `package <name>`.
fn in_package(text: &str, name: &str) -> bool {
    text.lines().any(|l| {
        l.trim_start()
            .strip_prefix("package")
            .is_some_and(|rest| rest.starts_with([' ', '\t']) && mentions(rest, name))
    })
}

/// The merge's files and what their versions declare.
struct Merge<'m, 'a> {
    files: &'m [&'m FileAnalysis<'a>],
    versions: &'m [Pkgs<'a>; 4],
    modules: &'m GoModules<'m>,
    repo: Option<&'m dyn RepoFiles>,
}

/// One package in the four versions.
type Versions<'m, 'a> = [&'m Pkg<'a>; 4];

/// A type that no longer implements its interface in the merge.
struct Broken<'m> {
    /// The side that changed the interface.
    grower: MergeSide,
    /// The methods the interface gained and the type lacks.
    missing: Vec<&'m str>,
    /// The methods the type has with the signature from before the change.
    changed: Vec<&'m str>,
    /// The files that declare the interface and the type.
    declared: Vec<usize>,
    /// Base has the type: the other side only added a use of it.
    of_base: bool,
}

impl<'m, 'a> Merge<'m, 'a> {
    /// The package `key`, if every version has it.
    fn everywhere(&self, key: PkgKey<'a>) -> Option<Versions<'m, 'a>> {
        let [base, ours, theirs, merged] = self.versions;
        Some([
            base.get(&key)?,
            ours.get(&key)?,
            theirs.get(&key)?,
            merged.get(&key)?,
        ])
    }

    /// The finding for the assertion that `ty` implements `iface`, which the
    /// merged files in `at` make, if the merge broke it.
    fn judge(
        &self,
        pkgs: Versions<'m, 'a>,
        ty: &str,
        iface: &str,
        at: &[Assert],
    ) -> Option<Finding> {
        let broken = broken(pkgs, pkgs, ty, iface)?;
        let author = pkgs[broken.grower.other().version()];
        let before = author.asserts.get(&(ty, iface))?;
        if broken.declared.iter().any(|&i| self.constrained(i)) {
            return None;
        }
        if broken.missing.is_empty() {
            // `C{}` lacks the methods of `*C`.
            let (_, kept) = author.interface(iface)?;
            let has_all = kept.keys().all(|m| author.value_has(ty, m));
            if !has_all && !before.iter().any(|a| a.pointer) {
                return None;
            }
        }
        let mut files = at.iter().map(|a| a.file);
        let file = files.find(|&i| !self.constrained(i))?;
        Some(Finding {
            path: self.files[file].path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: ty.to_string(),
            side: Some(broken.grower),
            message: message(ty, iface, &broken),
        })
    }

    /// The finding for `uses`, all of one type of package `key` as one
    /// interface of package `from`, if the merge broke them.
    fn judge_foreign(
        &self,
        key: PkgKey<'a>,
        from: PkgKey<'a>,
        uses: &[&Foreign<'a>],
    ) -> Option<Finding> {
        let &Foreign { ty, iface, .. } = *uses.first()?;
        // The package of the type may be new.
        let none = Pkg::default();
        let types = [BASE, OURS, THEIRS, MERGED].map(|v| self.versions[v].get(&key));
        let types = types.map(|p| p.unwrap_or(&none));
        let ifaces = self.everywhere(from)?;
        let broken = broken(types, ifaces, ty, iface)?;
        let v = broken.grower.other().version();
        let author = types[v];
        // Another package can't implement a method that is not exported.
        let (_, kept) = ifaces[v].interface(iface)?;
        if !is_exported(iface) || !kept.keys().all(|m| is_exported(m)) {
            return None;
        }
        let in_test = |p: &Pkg| p.interface(iface).map_or(true, |(i, _)| self.is_test(i));
        if ifaces.into_iter().any(in_test)
            || broken.declared.iter().any(|&i| self.in_some_builds(i))
        {
            return None;
        }
        let from_there = |u: &Foreign<'a>| self.imported(key, u.file, u.qualifier, v) == Some(from);
        let before = author.foreign.iter().filter(|w| from_there(w)).collect();
        self.used(uses, before, author, kept, &broken)
    }

    /// The finding for `uses`, all of one type of package `key` as one
    /// interface of the same package, if the merge broke them.
    fn judge_used(
        &self,
        key: PkgKey<'a>,
        pkgs: Versions<'m, 'a>,
        uses: &[&Foreign<'a>],
    ) -> Option<Finding> {
        let &Foreign { ty, iface, .. } = *uses.first()?;
        let of_base = pkgs[BASE].types.contains_key(ty);
        let broken = match of_base {
            true => {
                let side = using_side(pkgs, ty, iface)?;
                let mut broken = broken_by(side, pkgs, pkgs, ty, iface)?;
                for pkg in pkgs {
                    broken.declared.push(pkg.concrete(ty)?);
                }
                broken
            }
            false => broken(pkgs, pkgs, ty, iface)?,
        };
        if ignored_dir(key.0) || broken.declared.iter().any(|&i| self.in_some_builds(i)) {
            return None;
        }
        let author = pkgs[broken.grower.other().version()];
        let (_, kept) = author.interface(iface)?;
        // Other files can't see what a test file declares.
        let only_tests = broken.declared.iter().any(|&i| self.is_test(i));
        let mut uses = uses.to_vec();
        uses.retain(|u| {
            let via_test = u.via.is_some_and(|i| self.is_test(i));
            !(only_tests || via_test) || self.is_test(u.file)
        });
        // Only for a type of base are the unchanged files read, which may
        // declare an `append` too.
        let appends = |u: &&Foreign<'a>| u.how == How::Appended;
        let mut texts = pkgs[MERGED].files.iter().flat_map(|&i| self.files[i].src);
        if uses.iter().any(appends) && (!of_base || texts.any(declares_append)) {
            uses.retain(|u| !appends(u));
        }
        let before = author.uses.iter().collect();
        let finding = self.used(&uses, before, author, kept, &broken)?;
        let appended = uses.iter().any(appends);
        (!of_base || self.all_known(key.0, ty, &broken.missing, appended)).then_some(finding)
    }

    /// Whether the files of `dir` that the merge left alone can all be read, and
    /// none of them may give type `ty` one of `methods` or, if `appended`,
    /// declare `append`.
    fn all_known(&self, dir: &str, ty: &str, methods: &[&str], appended: bool) -> bool {
        let Some((repo, mut paths)) = self.repo.and_then(|r| Some((r, r.files_in(dir)?))) else {
            return false;
        };
        // `yonk check` of a merge commit lists our whole tree, also the files
        // that the merge changed, whose versions are all known here.
        let in_merge = |p: &str| self.files.iter().any(|f| f.path == Some(p));
        paths.retain(|p| p.ends_with(".go") && !in_merge(p));
        if paths.is_empty() {
            return true;
        }
        let texts = repo.read(&paths);
        texts.len() == paths.len()
            && texts.iter().all(|text| {
                text.as_deref().is_some_and(|text| {
                    let defines = mentions(text, ty) && methods.iter().any(|m| mentions(text, m));
                    !defines
                        && !text.contains("//go:generate")
                        && !may_alias(text, ty)
                        && !(appended && declares_append(text))
                })
            })
    }

    /// The finding for the first of `uses`, all of one type as one interface,
    /// that is in every build and compiled in `author`, the version that added
    /// the type or its use. That one has the uses `before`, and `kept` are
    /// the methods the interface has there.
    fn used(
        &self,
        uses: &[&Foreign<'a>],
        before: Vec<&Foreign<'a>>,
        author: &Pkg<'a>,
        kept: &Methods,
        broken: &Broken,
    ) -> Option<Finding> {
        let was_fine = |u: &Foreign<'a>| {
            // `C{}` lacks the methods of `*C`.
            let has_all = u.pointer || kept.keys().all(|m| author.value_has(u.ty, m));
            let same = |w: &&Foreign<'a>| {
                (w.file, w.ty, w.qualifier, w.iface) == (u.file, u.ty, u.qualifier, u.iface)
                    && (w.pointer || !u.pointer)
            };
            has_all && before.iter().any(same)
        };
        let first = uses
            .iter()
            .filter(|u| {
                let mut files = [Some(u.file), u.via].into_iter().flatten();
                !files.any(|i| self.in_some_builds(i)) && was_fine(u)
            })
            .min_by_key(|u| (u.file, u.line))?;
        let (grew, but) = gained(broken);
        let iface = match first.qualifier {
            "" => first.iface.to_string(),
            qualifier => format!("{qualifier}.{}", first.iface),
        };
        let (ty, line) = (first.ty, first.line);
        let side = broken.grower.other().name();
        let message = match (broken.of_base, first.how) {
            (true, How::Assigned) => format!(
                "`{iface}` {grew}, but {side} assigns `{ty}` to a variable of it (line {line}) \
                 and `{ty}` {but}"
            ),
            (true, _) => {
                format!(
                    "`{iface}` {grew}, but {side} uses `{ty}` as it (line {line}) and `{ty}` {but}"
                )
            }
            (false, _) => format!(
                "`{iface}` {grew}, but `{ty}` from {side} is used as it (line {line}) and {but}"
            ),
        };
        Some(Finding {
            path: self.files[first.file].path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: ty.to_string(),
            side: Some(broken.grower),
            message,
        })
    }

    /// The finding for `uses`, the type assertions and type switches of package
    /// `key` that are about `target`, if the merge broke them.
    fn judge_narrowed(
        &self,
        key: PkgKey<'a>,
        target: Target<'a>,
        uses: &[&Narrowed<'a>],
    ) -> Option<Finding> {
        let Target {
            type_pkg,
            ty,
            iface_pkg,
            iface,
        } = target;
        let side = self.narrowing_side(target)?;
        let types = self.everywhere(type_pkg)?;
        let ifaces = self.everywhere(iface_pkg)?;
        let broken = broken_by(side, types, ifaces, ty, iface)?;
        let mut declared = broken.declared.clone();
        for pkg in types {
            declared.push(pkg.concrete(ty)?);
        }
        let unsure = |&i: &usize| self.in_some_builds(i) || self.is_test(i);
        if broken.missing.is_empty() || declared.iter().any(unsure) {
            return None;
        }
        // With a use of `C` as `I`, that version did not compile before the
        // merge.
        let used_in = |v: usize| {
            let pkg = types[v];
            let mut others = pkg.uses.iter().chain(&pkg.foreign);
            type_pkg == iface_pkg && pkg.asserts.contains_key(&(ty, iface))
                || others.any(|w| {
                    (w.ty, w.iface) == (ty, iface)
                        && self.resolve(type_pkg, w.file, w.qualifier, v) == Some(iface_pkg)
                })
        };
        if used_in(BASE) || used_in(broken.grower.version()) {
            return None;
        }
        let visible = |from: PkgKey, name: &str| from == key || is_exported(name);
        let v = side.version();
        let (_, kept) = ifaces[v].interface(iface)?;
        if !visible(type_pkg, ty)
            || !visible(iface_pkg, iface)
            || type_pkg != iface_pkg && !kept.keys().all(|m| is_exported(m))
        {
            return None;
        }
        let author = self.versions[v].get(&key)?;
        // `C` lacks the methods of `*C`.
        let value_has_all = kept.keys().all(|m| types[v].value_has(ty, m));
        let was_fine = |n: &Narrowed<'a>| {
            let same = |w: &Narrowed<'a>| {
                (w.file, w.pointer) == (n.file, n.pointer) && self.target(key, w, v) == Some(target)
            };
            (n.pointer || value_has_all) && author.narrowed.iter().any(same)
        };
        let first = uses
            .iter()
            .filter(|n| !self.in_some_builds(n.file) && was_fine(n))
            .min_by_key(|n| (n.file, n.line))?;
        // The unchanged files are read last.
        if !self.all_known(type_pkg.0, ty, &broken.missing, false) {
            return None;
        }
        let written = |(qualifier, name): (&str, &str)| match qualifier {
            "" => name.to_string(),
            _ => format!("{qualifier}.{name}"),
        };
        let (iface, name) = (written(first.iface), written(first.ty));
        let star = if first.pointer { "*" } else { "" };
        let (grew, but) = gained(&broken);
        let (author, line) = (side.name(), first.line);
        let does = match first.case {
            true => format!("has `case {star}{name}` in a type switch on it"),
            false => format!("asserts it to `{star}{name}`"),
        };
        Some(Finding {
            path: self.files[first.file].path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: ty.to_string(),
            side: Some(broken.grower),
            message: format!(
                "`{iface}` {grew}, but {author} {does} (line {line}) and `{name}` {but}"
            ),
        })
    }

    /// The side that has a type assertion or a type switch about `target` in any
    /// package, if neither base nor the other side does.
    fn narrowing_side(&self, target: Target<'a>) -> Option<MergeSide> {
        let has = |v: usize| {
            self.versions[v].iter().any(|(&key, pkg)| {
                let mut narrowed = pkg.narrowed.iter();
                narrowed.any(|n| self.target(key, n, v) == Some(target))
            })
        };
        match (has(BASE), has(OURS), has(THEIRS)) {
            (false, true, false) => Some(MergeSide::Ours),
            (false, false, true) => Some(MergeSide::Theirs),
            _ => None,
        }
    }

    /// The uses that the [`Pkg::calls`] of each version make, with the version
    /// and the package they are in.
    fn called(&self) -> Vec<(usize, PkgKey<'a>, Foreign<'a>)> {
        let mut found = Vec::new();
        for (v, pkgs) in self.versions.iter().enumerate() {
            for (&key, pkg) in pkgs {
                let uses = pkg.calls.iter();
                let uses = uses.filter_map(|(call, u)| self.argument(key, call, u, v));
                found.extend(uses.map(|used| (v, key, used)));
            }
        }
        found
    }

    /// The use that the argument `u` of `call`, in version `v` of package
    /// `key`, makes, if it is certain which method is called and that it takes
    /// an interface of its own package.
    fn argument(
        &self,
        key: PkgKey<'a>,
        call: &Call<'a>,
        u: &Foreign<'a>,
        v: usize,
    ) -> Option<Foreign<'a>> {
        let from = self.versions[v].get(&self.imported(key, u.file, u.qualifier, v)?)?;
        let declared = from.concrete(call.receiver)?;
        let mut methods = from
            .methods
            .iter()
            .filter(|m| m.name == call.method && mentions(m.receiver, call.receiver));
        let method = methods.next()?;
        // In `(S T)`, `S` is only the receiver's name.
        let on = method.receiver.trim_matches(['(', ')', ' ']);
        let on = on.split_whitespace().last()?.trim_start_matches('*');
        if methods.next().is_some()
            || on != call.receiver
            || !is_exported(call.receiver)
            || !is_exported(call.method)
        {
            return None;
        }
        let sig = method.sig.as_ref()?;
        let fits = match sig.variadic {
            true => call.count + 1 >= sig.params.len() && call.index + 1 < sig.params.len(),
            false => call.count == sig.params.len(),
        };
        let Ty::Name(iface) = *sig.params.get(call.index)? else {
            return None;
        };
        let everywhere = |i| !self.is_test(i) && !self.in_some_builds(i);
        (fits && everywhere(declared) && everywhere(method.file)).then_some(Foreign {
            iface,
            via: Some(method.file),
            ..*u
        })
    }

    /// What `n`, in version `v` of package `key`, is about.
    fn target(&self, key: PkgKey<'a>, n: &Narrowed<'a>, v: usize) -> Option<Target<'a>> {
        Some(Target {
            type_pkg: self.resolve(key, n.file, n.ty.0, v)?,
            ty: n.ty.1,
            iface_pkg: self.resolve(key, n.file, n.iface.0, v)?,
            iface: n.iface.1,
        })
    }

    /// [`Merge::imported`], or `key` itself for a name without a qualifier.
    fn resolve(
        &self,
        key: PkgKey<'a>,
        file: usize,
        qualifier: &str,
        v: usize,
    ) -> Option<PkgKey<'a>> {
        match qualifier {
            "" => Some(key),
            _ => self.imported(key, file, qualifier, v),
        }
    }

    /// The package that `qualifier` names in `file`, in version `v` of package
    /// `key`: one of the merge's, in the same module.
    fn imported(
        &self,
        key: PkgKey<'a>,
        file: usize,
        qualifier: &str,
        v: usize,
    ) -> Option<PkgKey<'a>> {
        let imports = self.versions[v].get(&key)?.imports.get(&file)?;
        let (module, _) = self.import_path(key.0)?;
        let mut aliased = imports.iter().filter(|i| i.alias == Some(qualifier));
        let from = if let Some(import) = aliased.next() {
            // The package may have any name, but tests can't be imported.
            let mut keys = self.versions[MERGED].iter().filter(|(k, p)| {
                !p.files.iter().all(|&i| self.is_test(i))
                    && self
                        .import_path(k.0)
                        .is_some_and(|(at, path)| at == module && import.path == path)
            });
            let (&from, _) = keys.next()?;
            if aliased.next().is_some() || keys.next().is_some() {
                return None;
            }
            from
        } else {
            let dirs = self.versions[MERGED].keys().filter(|k| k.1 == qualifier);
            dirs.copied().find(|k| {
                self.import_path(k.0).is_some_and(|(at, path)| {
                    at == module && imports.iter().any(|i| i.alias.is_none() && i.path == path)
                })
            })?
        };
        // The other files of the directory must agree on the package's name.
        let named = self.versions.iter().flatten().all(|(k, p)| {
            k.0 != from.0 || k.1 == from.1 || p.files.iter().all(|&i| self.is_test(i))
        });
        named.then_some(from)
    }

    /// The module directory and the import path of the package in `dir`, if
    /// all versions agree on them and the `go` command does not ignore it.
    fn import_path(&self, dir: &str) -> Option<(&'m str, String)> {
        if ignored_dir(dir) {
            return None;
        }
        let first = import_path(dir, &self.modules[MERGED])?;
        [BASE, OURS, THEIRS]
            .into_iter()
            .all(|v| import_path(dir, &self.modules[v]).as_ref() == Some(&first))
            .then_some(first)
    }

    fn is_test(&self, i: usize) -> bool {
        self.files[i].path.map_or(true, |p| p.ends_with("_test.go"))
    }

    /// Whether file `i` imports `"C"` in any version: builds without cgo leave
    /// it out.
    fn uses_cgo(&self, i: usize) -> bool {
        self.versions
            .iter()
            .flat_map(|pkgs| pkgs.values())
            .filter_map(|p| p.imports.get(&i))
            .flatten()
            .any(|import| import.path == "C")
    }

    /// Whether some builds leave file `i` out, also those without cgo.
    fn in_some_builds(&self, i: usize) -> bool {
        self.constrained(i) || self.uses_cgo(i)
    }

    /// Whether some builds leave file `i` out, in any version.
    fn constrained(&self, i: usize) -> bool {
        let f = self.files[i];
        f.path.map_or(true, constrained_name)
            || f.src.iter().any(|s| {
                s.lines()
                    .map(str::trim_start)
                    .any(|l| l.starts_with("//go:build") || is_plus_build(l))
            })
    }
}

/// How the merge left type `ty` without methods of `iface`, or with their old
/// signatures, given the packages that declare each: one side added the type,
/// the other changed the interface.
fn broken<'m>(
    types: Versions<'m, '_>,
    ifaces: Versions<'m, '_>,
    ty: &str,
    iface: &str,
) -> Option<Broken<'m>> {
    let [base, ours, theirs, _] = types;
    let side = match (ours.types.get(ty), theirs.types.get(ty)) {
        (Some(_), None) => MergeSide::Ours,
        (None, Some(_)) => MergeSide::Theirs,
        _ => return None,
    };
    if base.types.contains_key(ty) {
        return None;
    }
    broken_by(side, types, ifaces, ty, iface)
}

/// The side that uses `ty`, a type of base, as `iface`, if neither base nor the
/// other side does.
fn using_side(pkgs: Versions, ty: &str, iface: &str) -> Option<MergeSide> {
    let uses = |p: &Pkg| {
        let mut uses = p.uses.iter();
        p.asserts.contains_key(&(ty, iface)) || uses.any(|u| (u.ty, u.iface) == (ty, iface))
    };
    let [base, ours, theirs, _] = pkgs;
    match (uses(base), uses(ours), uses(theirs)) {
        (false, true, false) => Some(MergeSide::Ours),
        (false, false, true) => Some(MergeSide::Theirs),
        _ => None,
    }
}

/// [`broken`], when `side` is known to be the one that added the type or a use
/// of it.
fn broken_by<'m>(
    side: MergeSide,
    types: Versions<'m, '_>,
    ifaces: Versions<'m, '_>,
    ty: &str,
    iface: &str,
) -> Option<Broken<'m>> {
    let grower = side.other();
    let author = types[side.version()];
    let merged = types[MERGED];
    if merged.aliases.iter().any(|a| mentions(a, ty)) {
        return None;
    }
    let mut declared = vec![author.concrete(ty)?, merged.concrete(ty)?];

    let (_, old) = ifaces[BASE].interface(iface)?;
    let (_, kept) = ifaces[side.version()].interface(iface)?;
    let (_, grown) = ifaces[grower.version()].interface(iface)?;
    let (_, methods) = ifaces[MERGED].interface(iface)?;
    // Broken before the merge, or written for the new signature.
    let differs = |m: &str, sig: &Option<Sig>| {
        let mut own = author.signatures(ty, m).flatten();
        own.any(|s| sig.as_ref().is_some_and(|sig| s.distinct(sig)))
    };
    if !kept
        .iter()
        .all(|(m, sig)| author.has(ty, m) && !differs(m, sig))
    {
        return None;
    }
    let missing: Vec<&str> = methods
        .keys()
        .copied()
        .filter(|m| !merged.has(ty, m))
        .collect();
    let added = |m: &&str| grown.contains_key(m) && !kept.contains_key(m) && !old.contains_key(m);
    if !missing.iter().all(added) {
        return None;
    }

    // A name in the signature may mean another type in another package.
    let one_package = std::ptr::eq(types[MERGED], ifaces[MERGED]);
    let stale = |m: &str| {
        let sig = |methods: &'m Methods| methods.get(m)?.as_ref();
        let (before, after) = (sig(kept)?, sig(methods)?);
        let caused = sig(old)? == before && sig(grown)? == after && before.distinct(after);
        let has_old =
            |p: &Pkg| p.has(ty, m) && p.signatures(ty, m).all(|s| s.as_ref() == Some(before));
        let readable = one_package || before.is_portable();
        (caused && readable && has_old(author) && has_old(merged)).then_some(())
    };
    let redefines = |p: &&Pkg| BASIC.iter().any(|name| p.types.contains_key(name));
    let changed: Vec<&str> = match types.iter().chain(&ifaces).any(redefines) {
        true => Vec::new(),
        false => {
            let names = kept.keys().copied();
            names.filter(|m| stale(m).is_some()).collect()
        }
    };
    if missing.is_empty() && changed.is_empty() {
        return None;
    }
    let interfaces = ifaces.iter().filter_map(|p| p.interface(iface));
    declared.extend(interfaces.map(|(file, _)| file));
    Some(Broken {
        grower,
        missing,
        changed,
        declared,
        of_base: types[BASE].types.contains_key(ty),
    })
}

/// Whether the `go` command leaves `dir` out of `./...`, or it is `vendor`.
fn ignored_dir(dir: &str) -> bool {
    dir.split('/')
        .any(|d| matches!(d, "testdata" | "vendor") || d.starts_with(['_', '.']))
}

/// The directory of the module that holds `dir`, the innermost of `modules`
/// (directory, module path), and the import path of the package in `dir`.
fn import_path<'m>(dir: &str, modules: &[(&'m str, &'m str)]) -> Option<(&'m str, String)> {
    let below = |at: &str| match at {
        "" => Some(dir),
        _ if dir == at => Some(""),
        _ => dir.strip_prefix(at)?.strip_prefix('/'),
    };
    let (at, module, rest) = modules
        .iter()
        .filter_map(|&(at, module)| Some((at, module, below(at)?)))
        .max_by_key(|(at, ..)| at.len())?;
    let path = match rest {
        "" => module.to_string(),
        _ => format!("{module}/{rest}"),
    };
    Some((at, path))
}

/// An old-style constraint: `// +build linux`.
fn is_plus_build(line: &str) -> bool {
    line.strip_prefix("//")
        .is_some_and(|l| l.trim_start().starts_with("+build"))
}

/// Whether Go leaves out a file of this name in some builds (`x_linux.go`),
/// or in all of them (`_x.go`, `.x.go`).
fn constrained_name(path: &str) -> bool {
    let name = path.rsplit_once('/').map_or(path, |(_, n)| n);
    let stem = name.strip_suffix(".go").unwrap_or(name);
    let stem = stem.strip_suffix("_test").unwrap_or(stem);
    name.starts_with(['_', '.'])
        || stem
            .rsplit_once('_')
            .is_some_and(|(_, last)| PLATFORMS.contains(&last))
}

fn message(ty: &str, iface: &str, broken: &Broken) -> String {
    let (grew, but) = gained(broken);
    format!(
        "`{iface}` {grew}, but `{ty}` from {} is asserted to implement it and {but}",
        broken.grower.other().name(),
    )
}

/// What happened to the interface ("gained method `B` in ours"), and what is
/// wrong with the type ("lacks it").
fn gained(broken: &Broken) -> (String, String) {
    fn list(names: &[&str]) -> String {
        let names: Vec<String> = names.iter().map(|m| format!("`{m}`")).collect();
        names.join(", ")
    }
    let (missing, changed) = (list(&broken.missing), list(&broken.changed));
    let (method, it) = match broken.missing.len() {
        1 => ("method", "it"),
        _ => ("methods", "them"),
    };
    let (signature, one) = match broken.changed.len() {
        1 => ("signature", "one"),
        _ => ("signatures", "ones"),
    };
    let side = broken.grower.name();
    if changed.is_empty() {
        let grew = format!("gained {method} {missing} in {side}");
        (grew, format!("lacks {it}"))
    } else if missing.is_empty() {
        let grew = format!("changed the {signature} of {changed} in {side}");
        (grew, format!("has the old {one}"))
    } else {
        (
            format!("gained {method} {missing} and changed the {signature} of {changed} in {side}"),
            format!("lacks {missing} and has the old {signature} of {changed}"),
        )
    }
}

// ------------------------------------------------------------ Signatures

/// The parameters and results of a method, without their names.
#[derive(PartialEq)]
struct Sig<'a> {
    params: Vec<Ty<'a>>,
    /// The last parameter is `...T`.
    variadic: bool,
    results: Vec<Ty<'a>>,
}

/// A type in a signature.
#[derive(PartialEq)]
enum Ty<'a> {
    /// A predeclared type, under one name for each.
    Basic(&'a str),
    /// Another plain name, which may be an alias.
    Name(&'a str),
    /// A pointer, slice or map, by its node kind, of these types.
    Built(&'static str, Vec<Ty<'a>>),
    /// Anything else, as written.
    Other(&'a str),
}

/// How deep a type in a signature is read.
const MAX_DEPTH: usize = 16;

impl<'a> Sig<'a> {
    /// The signature of a `method_elem` or a `method_declaration`; `None` if
    /// it is unclear.
    fn of(method: Node, src: &'a str) -> Option<Sig<'a>> {
        let read = |list: Node| {
            let (mut types, mut variadic) = (Vec::new(), false);
            for p in go_param_list(list) {
                if variadic {
                    return None; // Only the last one may be.
                }
                match p.role {
                    ParamRole::Required => {}
                    ParamRole::Variadic => variadic = true,
                    _ => return None,
                }
                types.push(Ty::of(p.node.child_by_field_name("type")?, src, MAX_DEPTH)?);
            }
            Some((types, variadic))
        };
        let (params, variadic) = read(method.child_by_field_name("parameters")?)?;
        let results = match method.child_by_field_name("result") {
            None => Vec::new(),
            Some(list) if list.kind() == "parameter_list" => read(list)?.0,
            Some(ty) => vec![Ty::of(ty, src, MAX_DEPTH)?],
        };
        Some(Sig {
            params,
            variadic,
            results,
        })
    }

    /// Whether the two are certainly not identical.
    fn distinct(&self, other: &Sig) -> bool {
        self.variadic != other.variadic
            || any_distinct(&self.params, &other.params)
            || any_distinct(&self.results, &other.results)
    }

    /// Whether it means the same in another package.
    fn is_portable(&self) -> bool {
        self.params.iter().chain(&self.results).all(Ty::is_portable)
    }
}

impl<'a> Ty<'a> {
    fn of(node: Node, src: &'a str, depth: usize) -> Option<Ty<'a>> {
        let written = text(node, src)?;
        let Some(depth) = depth.checked_sub(1) else {
            return Some(Ty::Other(written));
        };
        let built = |kind, parts: &[Node]| {
            let parts = parts.iter().map(|&n| Ty::of(n, src, depth));
            Some(Ty::Built(kind, parts.collect::<Option<_>>()?))
        };
        let field = |name| node.child_by_field_name(name);
        match node.kind() {
            "type_identifier" => Some(match written {
                "byte" => Ty::Basic("uint8"),
                "rune" => Ty::Basic("int32"),
                _ if BASIC.contains(&written) => Ty::Basic(written),
                _ => Ty::Name(written),
            }),
            "interface_type" if children(node).is_empty() => Some(Ty::Basic("any")),
            "parenthesized_type" => Ty::of(only(node)?, src, depth),
            "pointer_type" => built("pointer", &[only(node)?]),
            "slice_type" => built("slice", &[field("element")?]),
            "map_type" => built("map", &[field("key")?, field("value")?]),
            _ => Some(Ty::Other(written)),
        }
    }

    /// Whether the two are certainly not the same type.
    fn distinct(&self, other: &Ty) -> bool {
        match (self, other) {
            (Ty::Basic(a), Ty::Basic(b)) => a != b,
            (Ty::Basic(_), Ty::Built(..)) | (Ty::Built(..), Ty::Basic(_)) => true,
            (Ty::Built(a, of), Ty::Built(b, with)) => a != b || any_distinct(of, with),
            // `T` and `*T` or `[]T`.
            (Ty::Name(_), Ty::Built("pointer" | "slice", of)) => of.first() == Some(self),
            (Ty::Built("pointer" | "slice", of), Ty::Name(_)) => of.first() == Some(other),
            _ => false,
        }
    }

    fn is_portable(&self) -> bool {
        match self {
            Ty::Basic(_) => true,
            Ty::Name(_) => false,
            Ty::Built(_, of) => of.iter().all(Ty::is_portable),
            // `context.Context`.
            Ty::Other(text) => {
                let is_name = |s: &str| s.chars().all(|c| c.is_alphanumeric() || c == '_');
                text.split_once('.')
                    .is_some_and(|(package, name)| is_name(package) && is_name(name))
            }
        }
    }
}

/// Whether two lists of types differ in length or in a type.
fn any_distinct(a: &[Ty], b: &[Ty]) -> bool {
    a.len() != b.len() || a.iter().zip(b).any(|(a, b)| a.distinct(b))
}

// -------------------------------------------------------------- Packages

/// The methods of an interface; no signature for one that is unclear.
type Methods<'a> = BTreeMap<&'a str, Option<Sig<'a>>>;

/// A type declaration, as far as its method set can be read.
enum TypeDef<'a> {
    /// An interface that lists all its methods.
    Interface(Methods<'a>),
    /// A type whose only methods are those declared on it.
    Concrete,
    Unknown,
}

/// What one version of the merge's files declares at the top level of one
/// package. Files are indices.
#[derive(Default)]
struct Pkg<'a> {
    files: Vec<usize>,
    types: BTreeMap<&'a str, Vec<(usize, TypeDef<'a>)>>,
    /// The types that aliases stand for, as written.
    aliases: Vec<&'a str>,
    methods: Vec<Method<'a>>,
    /// By type and interface.
    asserts: BTreeMap<(&'a str, &'a str), Vec<Assert>>,
    /// The uses of a type as an interface of another package.
    foreign: Vec<Foreign<'a>>,
    /// The arguments of methods that may be such uses. The interface is not
    /// known yet, and the qualifier is that of the receiver's type.
    calls: Vec<(Call<'a>, Foreign<'a>)>,
    /// The uses, other than assertions, of a type as one of the
    /// [`grown_interfaces`] of this package.
    uses: Vec<Foreign<'a>>,
    /// The type assertions and type switches, if one side may have broken them
    /// ([`adds_narrowing`]).
    narrowed: Vec<Narrowed<'a>>,
    /// The functions and structs, by name, if the directory has one of the
    /// [`grown_interfaces`].
    funcs: BTreeMap<&'a str, Vec<Func<'a>>>,
    structs: BTreeMap<&'a str, Vec<Struct<'a>>>,
    /// By file.
    imports: BTreeMap<usize, Vec<Import<'a>>>,
}

/// A method declaration.
struct Method<'a> {
    file: usize,
    /// As written: `(s *S)`.
    receiver: &'a str,
    name: &'a str,
    /// `None` if it is unclear.
    sig: Option<Sig<'a>>,
}

/// One argument of `s.Use(x, y)`, where `s` is a parameter `a.S` or `*a.S`.
struct Call<'a> {
    /// `S`.
    receiver: &'a str,
    /// `Use`.
    method: &'a str,
    /// Which argument, and how many there are.
    index: usize,
    count: usize,
}

/// A package-level `var _ I = C{}`.
struct Assert {
    file: usize,
    /// The value is a `*C`, not a `C`.
    pointer: bool,
}

/// A top-level function.
struct Func<'a> {
    file: usize,
    /// The type of each parameter, if it is a plain name and not `...T`.
    params: Vec<Option<&'a str>>,
    variadic: bool,
    /// It has type parameters, or a parameter that can't be read.
    unclear: bool,
}

/// A struct type that is not generic.
struct Struct<'a> {
    file: usize,
    /// In order: the name, and the type if it is a plain name. Neither for an
    /// embedded field.
    fields: Vec<(Option<&'a str>, Option<&'a str>)>,
}

/// Where a value like `C{}` goes.
#[derive(Clone, Copy)]
enum Slot<'a> {
    /// `[]I{C{}}`: the type.
    Element(&'a str),
    /// `x = C{}` after `var x I`: the type.
    Assigned(&'a str),
    /// `append(x, C{})` after `var x []I`: the type.
    Appended(&'a str),
    /// `x <- C{}` after `var x chan I`: the type.
    Sent(&'a str),
    /// `Use(C{})`: the function, which argument, and how many there are.
    Argument(&'a str, usize, usize),
    /// `S{f: C{}}`: the struct and the field.
    Field(&'a str, &'a str),
    /// `S{C{}}`: the struct, which value, and how many there are.
    Position(&'a str, usize, usize),
}

/// `var _ a.I = C{}`, `return C{}` where the result is an `a.I`, or `s.Use(C{})`
/// where the parameter is one; in [`Pkg::uses`], a value where an `I` is needed.
struct Foreign<'a> {
    file: usize,
    /// From 1.
    line: usize,
    /// `C`.
    ty: &'a str,
    /// The value is a `*C`, not a `C`.
    pointer: bool,
    /// `a`; empty for an interface of the same package.
    qualifier: &'a str,
    /// `I`.
    iface: &'a str,
    /// The file of the function, method or struct that says that an `I` is needed, if
    /// that is not the use itself.
    via: Option<usize>,
    how: How,
}

/// The kinds of use that are not all judged or described alike.
#[derive(Clone, Copy, PartialEq)]
enum How {
    /// An assignment to a variable of a function.
    Assigned,
    /// An argument of `append`.
    Appended,
    Other,
}

/// `i.(C)`, or `case C:` in a `switch i.(type)`, where `i` is a variable of type
/// `I`. A name comes after its qualifier, which is empty for one of the same
/// package.
struct Narrowed<'a> {
    file: usize,
    /// From 1.
    line: usize,
    /// It is a `case`.
    case: bool,
    /// The type is `*C`, not `C`.
    pointer: bool,
    /// `a` and `C`.
    ty: (&'a str, &'a str),
    /// `a` and `I`.
    iface: (&'a str, &'a str),
}

/// The type and the interface that a [`Narrowed`] is about.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Target<'a> {
    type_pkg: PkgKey<'a>,
    ty: &'a str,
    iface_pkg: PkgKey<'a>,
    iface: &'a str,
}

struct Import<'a> {
    /// The name given to it, also `.` or `_`.
    alias: Option<&'a str>,
    path: &'a str,
}

/// A package's directory and name.
type PkgKey<'a> = (&'a str, &'a str);

/// The packages of one version.
type Pkgs<'a> = BTreeMap<PkgKey<'a>, Pkg<'a>>;

/// The packages of version `v`, with the uses as an interface of `grown` and
/// those that only an interface of `abroad` ([`grown_abroad`]) makes worth
/// reading, and, if `narrowing`, the type assertions and type switches; `None` if
/// a file can't be read.
fn collect<'a>(
    files: &[&FileAnalysis<'a>],
    v: usize,
    grown: &Names,
    abroad: &BTreeSet<&str>,
    narrowing: bool,
) -> Option<Pkgs<'a>> {
    let mut pkgs = Pkgs::new();
    let grown_dirs: HashSet<&str> = grown.iter().map(|&(dir, _)| dir).collect();
    // `Use` in `Use(C{})` may be in a file that is read later.
    let mut sites: Vec<(PkgKey<'a>, Slot<'a>, Foreign<'a>)> = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let Some(path) = f.path else { continue };
        let tree = f.tree(v)?;
        let src = f.src[v];
        let decls = children(tree.root_node());
        let Some(name) = decls
            .iter()
            .find(|n| n.kind() == "package_clause")
            .and_then(|&n| text(*children(n).first()?, src))
        else {
            continue; // No such file in this version.
        };
        let key = (go_dir(path), name);
        let pkg = pkgs.entry(key).or_default();
        let in_grown = grown_dirs.contains(key.0);
        pkg.files.push(i);
        let grew = |name: &str| grown.contains(&(go_dir(path), name));
        for decl in decls {
            if in_grown {
                let found = values(i, decl, src).into_iter();
                sites.extend(found.map(|(slot, value)| (key, slot, value)));
            }
            if !abroad.is_empty() {
                let found = method_arguments(i, decl, src);
                pkg.calls.extend(found.unwrap_or_default());
            }
            if narrowing {
                pkg.narrowed
                    .extend(narrowed(i, decl, src).unwrap_or_default());
            }
            match decl.kind() {
                "type_declaration" => {
                    for spec in children(decl) {
                        pkg.add_type(i, spec, src);
                        if in_grown {
                            pkg.add_struct(i, spec, src);
                        }
                    }
                }
                "import_declaration" => {
                    let specs = decl_specs(decl, "import_spec_list");
                    let imports = specs.into_iter().filter_map(|s| import(s, src));
                    pkg.imports.entry(i).or_default().extend(imports);
                }
                "function_declaration" => {
                    returns(i, decl, src, grew, abroad, pkg);
                    if in_grown {
                        pkg.add_func(i, decl, src);
                    }
                }
                "method_declaration" => {
                    let field = |name| text(decl.child_by_field_name(name)?, src);
                    if let Some((receiver, name)) = field("receiver").zip(field("name")) {
                        pkg.methods.push(Method {
                            file: i,
                            receiver,
                            name,
                            sig: Sig::of(decl, src),
                        });
                    }
                    returns(i, decl, src, grew, abroad, pkg);
                }
                "var_declaration" => {
                    for spec in decl_specs(decl, "var_spec_list") {
                        if let Some((pair, pointer)) = assertion(spec, src) {
                            let assert = Assert { file: i, pointer };
                            pkg.asserts.entry(pair).or_default().push(assert);
                        }
                        pkg.foreign.extend(foreign_variable(i, spec, src, abroad));
                    }
                }
                _ => {}
            }
        }
    }
    for (key, slot, value) in sites {
        let Some(pkg) = pkgs.get_mut(&key) else {
            continue;
        };
        if let Some((iface, via)) = pkg.needed(slot) {
            if grown.contains(&(key.0, iface)) {
                pkg.uses.push(Foreign {
                    iface,
                    via,
                    how: match slot {
                        Slot::Assigned(_) => How::Assigned,
                        Slot::Appended(_) => How::Appended,
                        _ => How::Other,
                    },
                    ..value
                });
            }
        }
    }
    Some(pkgs)
}

impl<'a> Pkg<'a> {
    /// Add a `type_spec` or a `type_alias` of file `file`.
    fn add_type(&mut self, file: usize, spec: Node, src: &'a str) {
        let field = |name| spec.child_by_field_name(name);
        let Some(name) = field("name").and_then(|n| text(n, src)) else {
            return;
        };
        let def = if spec.kind() == "type_alias" {
            self.aliases
                .extend(field("type").and_then(|t| text(t, src)));
            TypeDef::Unknown
        } else if field("type_parameters").is_some() {
            TypeDef::Unknown
        } else {
            field("type").map_or(TypeDef::Unknown, |t| type_def(t, src))
        };
        self.types.entry(name).or_default().push((file, def));
    }

    /// Add a `type_spec` of file `file`, if it is a struct.
    fn add_struct(&mut self, file: usize, spec: Node, src: &'a str) {
        let field = |name| spec.child_by_field_name(name);
        let Some((name, ty)) = field("name").and_then(|n| text(n, src)).zip(field("type")) else {
            return;
        };
        if spec.kind() != "type_spec"
            || field("type_parameters").is_some()
            || ty.kind() != "struct_type"
        {
            return;
        }
        let fields = children(ty)
            .into_iter()
            .flat_map(|list| go_struct_members(list, src))
            .map(|m| match m.embedded {
                true => (None, None),
                false => (m.name, plain_type(m.node, src)),
            })
            .collect();
        let fields = Struct { file, fields };
        self.structs.entry(name).or_default().push(fields);
    }

    /// Add a `function_declaration` of file `file`.
    fn add_func(&mut self, file: usize, decl: Node, src: &'a str) {
        let field = |name| decl.child_by_field_name(name);
        let Some(name) = field("name").and_then(|n| text(n, src)) else {
            return;
        };
        let mut func = Func {
            file,
            params: Vec::new(),
            variadic: false,
            unclear: field("type_parameters").is_some(),
        };
        for p in field("parameters").map_or(vec![], go_param_list) {
            func.unclear |= func.variadic; // Only the last one may be.
            func.params.push(match p.role {
                ParamRole::Required => plain_type(p.node, src),
                _ => None,
            });
            func.variadic |= p.role == ParamRole::Variadic;
            func.unclear |= !matches!(p.role, ParamRole::Required | ParamRole::Variadic);
        }
        self.funcs.entry(name).or_default().push(func);
    }

    /// The plain name of the type that a value in `slot` must have, and the
    /// file of the function or struct that says so.
    fn needed(&self, slot: Slot<'a>) -> Option<(&'a str, Option<usize>)> {
        let fields = |name: &str| match self.structs.get(name)?.as_slice() {
            [s] if self.types.get(name)?.len() == 1 => Some(s),
            _ => None,
        };
        match slot {
            Slot::Element(ty) | Slot::Assigned(ty) | Slot::Appended(ty) | Slot::Sent(ty) => {
                Some((ty, None))
            }
            // `I(C{})`
            Slot::Argument(name, 0, 1)
                if !self.funcs.contains_key(name) && self.interface(name).is_some() =>
            {
                Some((name, None))
            }
            Slot::Argument(name, index, count) => {
                let [f] = self.funcs.get(name)?.as_slice() else {
                    return None;
                };
                let fits = match f.variadic {
                    true => count + 1 >= f.params.len(),
                    false => count == f.params.len(),
                };
                let ty = (*f.params.get(index)?)?;
                (fits && !f.unclear).then_some((ty, Some(f.file)))
            }
            Slot::Field(name, field) => {
                let s = fields(name)?;
                let mut named = s.fields.iter().filter(|(n, _)| *n == Some(field));
                let (_, ty) = named.next()?;
                named.next().is_none().then_some(((*ty)?, Some(s.file)))
            }
            Slot::Position(name, index, count) => {
                let s = fields(name)?;
                let (_, ty) = s.fields.get(index)?;
                (count == s.fields.len()).then_some(((*ty)?, Some(s.file)))
            }
        }
    }

    /// The file of the only declaration of `name`, if it is a type whose
    /// methods can all be read.
    fn concrete(&self, name: &str) -> Option<usize> {
        match self.types.get(name)?.as_slice() {
            [(file, TypeDef::Concrete)] => Some(*file),
            _ => None,
        }
    }

    /// The only declaration of `name`, if it is a readable interface: its file
    /// and methods.
    fn interface(&self, name: &str) -> Option<(usize, &Methods<'a>)> {
        match self.types.get(name)?.as_slice() {
            [(file, TypeDef::Interface(methods))] => Some((*file, methods)),
            _ => None,
        }
    }

    /// Whether type `ty` may have the method: one with a pointer receiver counts
    /// too, even where the assertion is about the value.
    fn has(&self, ty: &str, method: &str) -> bool {
        self.signatures(ty, method).next().is_some()
    }

    /// The signature of each method of this name that type `ty` may have.
    fn signatures<'p>(
        &'p self,
        ty: &'p str,
        method: &'p str,
    ) -> impl Iterator<Item = &'p Option<Sig<'a>>> {
        self.methods
            .iter()
            .filter(move |m| m.name == method && mentions(m.receiver, ty))
            .map(|m| &m.sig)
    }

    /// Whether a value of type `ty`, not only a pointer to one, has the method.
    fn value_has(&self, ty: &str, method: &str) -> bool {
        self.methods
            .iter()
            .any(|m| m.name == method && mentions(m.receiver, ty) && !m.receiver.contains('*'))
    }
}

/// The specs of a declaration, alone or grouped in a node of kind `list`.
fn decl_specs<'t>(decl: Node<'t>, list: &str) -> Vec<Node<'t>> {
    let specs = children(decl).into_iter();
    specs
        .flat_map(|n| match n.kind() == list {
            true => children(n),
            false => vec![n],
        })
        .collect()
}

fn import<'a>(spec: Node, src: &'a str) -> Option<Import<'a>> {
    let path = text(spec.child_by_field_name("path")?, src)?;
    Some(Import {
        alias: spec.child_by_field_name("name").and_then(|n| text(n, src)),
        path: path.trim_matches(['"', '`']),
    })
}

fn type_def<'a>(ty: Node, src: &'a str) -> TypeDef<'a> {
    match ty.kind() {
        "interface_type" => children(ty)
            .into_iter()
            .map(|m| match m.kind() {
                "method_elem" => {
                    let name = text(m.child_by_field_name("name")?, src)?;
                    Some((name, Sig::of(m, src)))
                }
                _ => None, // An embedded interface or a union.
            })
            .collect::<Option<_>>()
            .map_or(TypeDef::Unknown, TypeDef::Interface),
        "struct_type" => {
            let embeds = children(ty)
                .into_iter()
                .flat_map(|list| go_struct_members(list, src))
                .any(|m| m.embedded);
            match embeds {
                true => TypeDef::Unknown,
                false => TypeDef::Concrete,
            }
        }
        "map_type" | "slice_type" | "function_type" => TypeDef::Concrete,
        _ => TypeDef::Unknown,
    }
}

/// The type and the interface of a `var_spec` like `_ I = T{}`, and whether the
/// value is a pointer.
fn assertion<'a>(spec: Node, src: &'a str) -> Option<((&'a str, &'a str), bool)> {
    let (name, ty, value) = single_var(spec, src)?;
    if name != "_" {
        return None;
    }
    let iface = of_kind(ty, "type_identifier")?;
    let pair = (asserted(value, src)?, text(iface, src)?);
    Some((pair, is_pointer(value)))
}

/// The use that a `var_spec` like `_ a.I = C{}` of file `file` makes, or one
/// like `X a.I = C{}` if `I` is in `abroad`.
fn foreign_variable<'a>(
    file: usize,
    spec: Node,
    src: &'a str,
    abroad: &BTreeSet<&str>,
) -> Option<Foreign<'a>> {
    let (name, ty, value) = single_var(spec, src)?;
    let of = qualified(ty, src).filter(|(_, iface)| name == "_" || abroad.contains(iface))?;
    foreign(file, value, of, src)
}

/// The use of `value`, in file `file`, as the interface `iface` of the package
/// `qualifier`.
fn foreign<'a>(
    file: usize,
    value: Node,
    (qualifier, iface): (&'a str, &'a str),
    src: &'a str,
) -> Option<Foreign<'a>> {
    Some(Foreign {
        file,
        line: value.start_position().row + 1,
        ty: asserted(value, src)?,
        pointer: is_pointer(value),
        qualifier,
        iface,
        via: None,
        how: How::Other,
    })
}

/// Whether a value that [`asserted`] accepts is a `*T`, not a `T`.
fn is_pointer(value: Node) -> bool {
    value.kind() != "composite_literal"
}

/// `a` and `I` in the type `a.I`.
fn qualified<'a>(ty: Node, src: &'a str) -> Option<(&'a str, &'a str)> {
    let ty = of_kind(ty, "qualified_type")?;
    let field = |name| text(ty.child_by_field_name(name)?, src);
    Some((field("package")?, field("name")?))
}

/// Add each `return C{}` of a function or method whose result is an `a.I`, or
/// an `I` that `grew`, and each `return C{}, nil` where one of the results is an
/// `a.I` of `abroad`. The body of any other function is not read.
fn returns<'a>(
    file: usize,
    decl: Node,
    src: &'a str,
    grew: impl Fn(&str) -> bool,
    abroad: &BTreeSet<&str>,
    pkg: &mut Pkg<'a>,
) {
    let field = |name| decl.child_by_field_name(name);
    let Some(result) = field("result") else {
        return;
    };
    let plain = || text(of_kind(result, "type_identifier")?, src).filter(|name| grew(name));
    // The interface that each result is, if it is one to look at.
    let (results, out) = if let Some(foreign) = qualified(result, src) {
        (vec![Some(foreign)], &mut pkg.foreign)
    } else if let Some(iface) = plain() {
        (vec![Some(("", iface))], &mut pkg.uses)
    } else if result.kind() == "parameter_list" && !abroad.is_empty() {
        (listed_results(result, src, abroad), &mut pkg.foreign)
    } else {
        return;
    };
    if results.iter().all(Option::is_none) {
        return;
    }
    // `C` may be a type parameter.
    let receiver = field("receiver").and_then(|r| text(r, src));
    if field("type_parameters").is_some() || receiver.is_some_and(|r| r.contains('[')) {
        return;
    }
    let mut found = Vec::new();
    // The names that the function declares, which may hide the type.
    let mut locals = BTreeSet::new();
    let mut stack = vec![decl];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "func_literal" => continue,
            "return_statement" => {
                let list = only(node).and_then(|list| of_kind(list, "expression_list"));
                let values = list.map_or(vec![], children);
                // `return f()` may give all the results.
                if values.len() == results.len() {
                    let pairs = results.iter().zip(values);
                    found.extend(pairs.filter_map(|(of, v)| foreign(file, v, (*of)?, src)));
                }
            }
            _ => locals.extend(declared_names(node, src)),
        }
        stack.extend(children(node));
    }
    out.extend(found.into_iter().filter(|u| !locals.contains(u.ty)));
}

/// For each result of a `parameter_list`, `a` and `I` if it is an `a.I` of
/// `abroad`; nothing if the list is unclear.
fn listed_results<'a>(
    list: Node,
    src: &'a str,
    abroad: &BTreeSet<&str>,
) -> Vec<Option<(&'a str, &'a str)>> {
    let results = go_param_list(list);
    if results.iter().any(|p| p.role != ParamRole::Required) {
        return Vec::new();
    }
    let of = |p: Node| qualified(p.child_by_field_name("type")?, src);
    let results = results.iter().map(|p| of(p.node));
    results
        .map(|r| r.filter(|(_, iface)| abroad.contains(iface)))
        .collect()
}

/// The names that `node` itself, not a node in it, declares in a function.
fn declared_names<'a>(node: Node, src: &'a str) -> Vec<&'a str> {
    let names: Vec<Node> = match node.kind() {
        "type_spec"
        | "type_alias"
        | "var_spec"
        | "const_spec"
        | "parameter_declaration"
        | "variadic_parameter_declaration" => {
            let mut c = node.walk();
            node.children_by_field_name("name", &mut c).collect()
        }
        "short_var_declaration"
        | "range_clause"
        | "receive_statement"
        | "type_switch_statement" => {
            let names = ["left", "alias"].map(|f| node.child_by_field_name(f));
            names.into_iter().flatten().flat_map(children).collect()
        }
        _ => return Vec::new(),
    };
    names.into_iter().filter_map(|n| text(n, src)).collect()
}

/// Each argument like `C{}` of a method of a parameter `s a.S` or `s *a.S` in
/// the function or method `decl`. The body of one without such a parameter is
/// not read.
fn method_arguments<'a>(
    file: usize,
    decl: Node,
    src: &'a str,
) -> Option<Vec<(Call<'a>, Foreign<'a>)>> {
    if !matches!(decl.kind(), "function_declaration" | "method_declaration") {
        return None;
    }
    let field = |name| decl.child_by_field_name(name);
    let receiver = field("receiver").and_then(|r| text(r, src));
    // `C` may be a type parameter.
    if field("type_parameters").is_some() || receiver.is_some_and(|r| r.contains('[')) {
        return None;
    }
    // By name: `a` and `S`.
    let params: BTreeMap<&str, (&str, &str)> = go_param_list(field("parameters")?)
        .iter()
        .filter(|p| p.role == ParamRole::Required)
        .filter_map(|p| {
            let ty = p.node.child_by_field_name("type")?;
            let ty = of_kind(ty, "pointer_type").map_or(Some(ty), only)?;
            Some((text(p.name?, src)?, qualified(ty, src)?))
        })
        .collect();
    if params.is_empty() {
        return None;
    }
    let mut found = Vec::new();
    let mut locals = Vec::new();
    let mut stack = vec![decl];
    while let Some(node) = stack.pop() {
        if node.kind() == "call_expression" {
            found.extend(method_call(file, node, &params, src).unwrap_or_default());
        }
        locals.extend(declared_names(node, src));
        stack.extend(children(node));
    }
    let times = |name: &str| locals.iter().filter(|l| **l == name).count();
    let known = found
        .into_iter()
        .filter(|(on, _, used)| times(on) == 1 && times(used.ty) == 0);
    Some(known.map(|(_, call, used)| (call, used)).collect())
}

/// The arguments like `C{}` of the call `s.Use(C{})`, each after `s`, if that
/// is one of `params`.
fn method_call<'a>(
    file: usize,
    call: Node,
    params: &BTreeMap<&str, (&'a str, &'a str)>,
    src: &'a str,
) -> Option<Vec<(&'a str, Call<'a>, Foreign<'a>)>> {
    if call.child_by_field_name("type_arguments").is_some() {
        return None;
    }
    let function = of_kind(call.child_by_field_name("function")?, "selector_expression")?;
    let on = of_kind(function.child_by_field_name("operand")?, "identifier")?;
    let on = text(on, src)?;
    let &(qualifier, receiver) = params.get(on)?;
    let method = text(function.child_by_field_name("field")?, src)?;
    let args = children(call.child_by_field_name("arguments")?);
    let count = args.len();
    let args = args.into_iter().enumerate().filter_map(|(index, arg)| {
        let used = foreign(file, arg, (qualifier, ""), src)?;
        let call = Call {
            receiver,
            method,
            index,
            count,
        };
        Some((on, call, used))
    });
    Some(args.collect())
}

/// Each argument, each value in a literal and each value that is assigned or sent
/// like `C{}` in a function, method or `var` declaration, and where it goes; the
/// interface is not known yet.
fn values<'a>(file: usize, decl: Node, src: &'a str) -> Vec<(Slot<'a>, Foreign<'a>)> {
    let field = |name| decl.child_by_field_name(name);
    let receiver = field("receiver").and_then(|r| text(r, src));
    // `C` may be a type parameter.
    if !matches!(
        decl.kind(),
        "function_declaration" | "method_declaration" | "var_declaration"
    ) || field("type_parameters").is_some()
        || receiver.is_some_and(|r| r.contains('['))
    {
        return Vec::new();
    }
    let mut found = Vec::new();
    // How often each name is declared anywhere in it, which may hide the ones
    // used.
    let mut locals: BTreeMap<&str, usize> = BTreeMap::new();
    let mut variables: BTreeMap<&str, Variable> = BTreeMap::new();
    variables.extend(parameters(decl, src).unwrap_or_default());
    // The values that go to a variable, each after what that must hold and its
    // name.
    let mut stored: Vec<(Holds, &str, Node)> = Vec::new();
    let mut stack = vec![decl];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "call_expression" => {
                found.extend(arguments(node, src).unwrap_or_default());
                stored.extend(appended(node, src).unwrap_or_default());
            }
            "composite_literal" => found.extend(elements(node, src).unwrap_or_default()),
            "assignment_statement" => stored.extend(assignment(node, src)),
            "send_statement" => stored.extend(sent(node, src)),
            "var_declaration" if node != decl => variables.extend(local_variables(node, src)),
            _ => {
                for name in declared_names(node, src) {
                    *locals.entry(name).or_default() += 1;
                }
            }
        }
        stack.extend(children(node));
    }
    let own_append = locals.contains_key("append");
    found.extend(stored.into_iter().filter_map(|(holds, name, value)| {
        let x = variables.get(name).filter(|x| x.holds == holds)?;
        let in_scope = x.scope.start <= value.start_byte() && value.end_byte() <= x.scope.end;
        let slot = match holds {
            Holds::Itself => Slot::Assigned(x.ty),
            Holds::Slice if own_append => return None,
            Holds::Slice => Slot::Appended(x.ty),
            Holds::Chan => Slot::Sent(x.ty),
        };
        (in_scope && locals.get(name) == Some(&1)).then_some((slot, value))
    }));
    let known = found.into_iter().filter_map(|(slot, value)| {
        let used = foreign(file, value, ("", ""), src)?;
        let (Slot::Element(name)
        | Slot::Assigned(name)
        | Slot::Appended(name)
        | Slot::Sent(name)
        | Slot::Argument(name, ..)
        | Slot::Field(name, _)
        | Slot::Position(name, ..)) = slot;
        let hidden = locals.contains_key(name) || locals.contains_key(used.ty);
        (!hidden).then_some((slot, used))
    });
    known.collect()
}

/// A variable that a function declares with `var x I`, or a parameter `x []I`.
struct Variable<'a> {
    holds: Holds,
    /// `I`.
    ty: &'a str,
    /// The bytes from the end of the declaration to the end of its block, or
    /// the body of the function.
    scope: Range<usize>,
}

/// How the type of a variable is made of the named one.
#[derive(Clone, Copy, PartialEq)]
enum Holds {
    /// `I`
    Itself,
    /// `[]I`
    Slice,
    /// `chan I` or `chan<- I`
    Chan,
}

/// What a variable of type `I`, `[]I`, `chan I` or `chan<- I` holds, and `I`.
fn held<'a>(ty: Node, src: &'a str) -> Option<(Holds, &'a str)> {
    let (holds, name) = match ty.kind() {
        "type_identifier" => (Holds::Itself, ty),
        "slice_type" => (Holds::Slice, ty.child_by_field_name("element")?),
        // Nothing can be sent to a `<-chan I`.
        "channel_type" if !text(ty, src)?.starts_with("<-") => {
            (Holds::Chan, ty.child_by_field_name("value")?)
        }
        _ => return None,
    };
    Some((holds, text(of_kind(name, "type_identifier")?, src)?))
}

/// The parameters of a function or method that are slices or channels of a plain
/// name, by their names.
fn parameters<'a>(decl: Node, src: &'a str) -> Option<Vec<(&'a str, Variable<'a>)>> {
    let scope = decl.child_by_field_name("body")?.byte_range();
    let params = go_param_list(decl.child_by_field_name("parameters")?);
    let params = params.iter().filter(|p| p.role == ParamRole::Required);
    let known = params.filter_map(|p| {
        let (holds, ty) = held(p.node.child_by_field_name("type")?, src)?;
        let scope = scope.clone();
        let variable = Variable { holds, ty, scope };
        (holds != Holds::Itself).then_some((text(p.name?, src)?, variable))
    });
    Some(known.collect())
}

/// Each type assertion and each case of a type switch in the function or method
/// `decl` whose operand is surely a variable of a named type: a parameter
/// `i a.I`, or a local `var i a.I`.
fn narrowed<'a>(file: usize, decl: Node, src: &'a str) -> Option<Vec<Narrowed<'a>>> {
    if !matches!(decl.kind(), "function_declaration" | "method_declaration")
        || !text(decl, src)?.contains(".(")
    {
        return None;
    }
    let field = |name| decl.child_by_field_name(name);
    let receiver = field("receiver").and_then(|r| text(r, src));
    // `C` may be a type parameter.
    if field("type_parameters").is_some() || receiver.is_some_and(|r| r.contains('[')) {
        return None;
    }
    // By name: the type and the scope.
    let mut variables: BTreeMap<&str, ((&str, &str), Range<usize>)> = BTreeMap::new();
    let body = field("body")?.byte_range();
    for p in go_param_list(field("parameters")?) {
        let ty = p.node.child_by_field_name("type");
        let ty = ty.and_then(|ty| named_type(ty, src));
        let name = p.name.and_then(|n| text(n, src));
        if let (ParamRole::Required, Some(name), Some(ty)) = (p.role, name, ty) {
            variables.insert(name, (ty, body.clone()));
        }
    }
    // The operand and the type of each, and whether it is a case.
    let mut found: Vec<(Node, Node, bool)> = Vec::new();
    // How often each name is declared anywhere in it.
    let mut locals: BTreeMap<&str, usize> = BTreeMap::new();
    let mut stack = vec![decl];
    while let Some(node) = stack.pop() {
        let field = |name| node.child_by_field_name(name);
        match node.kind() {
            "type_assertion_expression" => {
                let of = field("operand").zip(field("type"));
                found.extend(of.map(|(operand, ty)| (operand, ty, false)));
            }
            "type_switch_statement" => {
                if let Some(value) = field("value") {
                    for case in children(node) {
                        if case.kind() == "type_case" {
                            let mut c = case.walk();
                            let types = case.children_by_field_name("type", &mut c);
                            let types = types.filter(Node::is_named);
                            found.extend(types.map(|ty| (value, ty, true)));
                        }
                    }
                }
            }
            "var_declaration" => {
                if let Some(block) = node.parent() {
                    let scope = node.end_byte()..block.end_byte();
                    for spec in decl_specs(node, "var_spec_list") {
                        let ty = spec.child_by_field_name("type");
                        if let Some(ty) = ty.and_then(|ty| named_type(ty, src)) {
                            let names = declared_names(spec, src).into_iter();
                            variables.extend(names.map(|name| (name, (ty, scope.clone()))));
                        }
                    }
                }
            }
            _ => {}
        }
        for name in declared_names(node, src) {
            *locals.entry(name).or_default() += 1;
        }
        stack.extend(children(node));
    }
    let known = found.into_iter().filter_map(|(operand, ty, case)| {
        let name = text(of_kind(operand, "identifier")?, src)?;
        let (iface, scope) = variables.get(name)?;
        let in_scope = scope.start <= operand.start_byte() && operand.end_byte() <= scope.end;
        let target = of_kind(ty, "pointer_type").map_or(Some(ty), only)?;
        let used = Narrowed {
            file,
            line: ty.start_position().row + 1,
            case,
            pointer: ty.kind() == "pointer_type",
            ty: named_type(target, src)?,
            iface: *iface,
        };
        // The name that the function could give another meaning.
        let hidden = [used.ty, used.iface].into_iter().any(|(qualifier, name)| {
            let first = if qualifier.is_empty() {
                name
            } else {
                qualifier
            };
            locals.contains_key(first)
        });
        (in_scope && !hidden && locals.get(name) == Some(&1)).then_some(used)
    });
    Some(known.collect())
}

/// `a` and `I` in the type `a.I`; for a plain `I`, the first is empty.
fn named_type<'a>(ty: Node, src: &'a str) -> Option<(&'a str, &'a str)> {
    match ty.kind() {
        "type_identifier" => Some(("", text(ty, src)?)),
        _ => qualified(ty, src),
    }
}

/// The variables that a `var` declaration in a function gives a type that
/// [`held`] can read, by their names.
fn local_variables<'a>(decl: Node, src: &'a str) -> Vec<(&'a str, Variable<'a>)> {
    let Some(block) = decl.parent() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for spec in decl_specs(decl, "var_spec_list") {
        let ty = spec.child_by_field_name("type");
        let Some((holds, ty)) = ty.and_then(|ty| held(ty, src)) else {
            continue;
        };
        found.extend(declared_names(spec, src).into_iter().map(|name| {
            let scope = decl.end_byte()..block.end_byte();
            (name, Variable { holds, ty, scope })
        }));
    }
    found
}

/// `x` and the value of an assignment like `x = C{}`. Anything can be assigned
/// to `_`, whatever its declaration says.
fn assignment<'t, 'a>(node: Node<'t>, src: &'a str) -> Option<(Holds, &'a str, Node<'t>)> {
    let field = |name| node.child_by_field_name(name);
    let name = text(of_kind(only(field("left")?)?, "identifier")?, src)?;
    let value = only(field("right")?)?;
    asserted(value, src)?;
    let sets = text(field("operator")?, src)? == "=" && name != "_";
    sets.then_some((Holds::Itself, name, value))
}

/// `x` and the value of a send like `x <- C{}`.
fn sent<'t, 'a>(node: Node<'t>, src: &'a str) -> Option<(Holds, &'a str, Node<'t>)> {
    let to = of_kind(node.child_by_field_name("channel")?, "identifier")?;
    let value = node.child_by_field_name("value")?;
    asserted(value, src)?;
    Some((Holds::Chan, text(to, src)?, value))
}

/// `x` and each value like `C{}` that a call `append(x, C{})` adds to it.
fn appended<'t, 'a>(call: Node<'t>, src: &'a str) -> Option<Vec<(Holds, &'a str, Node<'t>)>> {
    let function = of_kind(call.child_by_field_name("function")?, "identifier")?;
    if text(function, src)? != "append" || call.child_by_field_name("type_arguments").is_some() {
        return None;
    }
    let mut args = children(call.child_by_field_name("arguments")?).into_iter();
    let to = text(of_kind(args.next()?, "identifier")?, src)?;
    let values = args.filter(|&arg| asserted(arg, src).is_some());
    Some(values.map(|value| (Holds::Slice, to, value)).collect())
}

/// The arguments of a call like `Use(x, y)`.
fn arguments<'t, 'a>(call: Node<'t>, src: &'a str) -> Option<Vec<(Slot<'a>, Node<'t>)>> {
    if call.child_by_field_name("type_arguments").is_some() {
        return None;
    }
    let name = of_kind(call.child_by_field_name("function")?, "identifier")?;
    let name = text(name, src)?;
    let args = children(call.child_by_field_name("arguments")?);
    let count = args.len();
    let slots = args.into_iter().enumerate();
    Some(
        slots
            .map(|(i, arg)| (Slot::Argument(name, i, count), arg))
            .collect(),
    )
}

/// The values, not the keys, of a literal like `[]I{x}`, `map[K]I{k: x}`,
/// `S{f: x}` or `S{x}`.
fn elements<'t, 'a>(literal: Node<'t>, src: &'a str) -> Option<Vec<(Slot<'a>, Node<'t>)>> {
    let ty = literal.child_by_field_name("type")?;
    let element = match ty.kind() {
        "map_type" => Some(ty.child_by_field_name("value")?),
        "slice_type" | "array_type" | "implicit_length_array_type" => {
            Some(ty.child_by_field_name("element")?)
        }
        "type_identifier" => None,
        _ => return None,
    };
    let name = text(of_kind(element.unwrap_or(ty), "type_identifier")?, src)?;
    let items = children(literal.child_by_field_name("body")?);
    let count = items.len();
    let slots = items.into_iter().enumerate().filter_map(|(i, item)| {
        let (key, value) = match item.kind() {
            "keyed_element" => (
                Some(item.child_by_field_name("key")?),
                item.child_by_field_name("value")?,
            ),
            _ => (None, item),
        };
        let slot = match (element, key) {
            (Some(_), _) => Slot::Element(name),
            (None, Some(key)) => Slot::Field(name, text(key, src)?),
            (None, None) => Slot::Position(name, i, count),
        };
        Some((slot, only(of_kind(value, "literal_element")?)?))
    });
    Some(slots.collect())
}

/// The type of a field or parameter, if it is a plain name.
fn plain_type<'a>(declaration: Node, src: &'a str) -> Option<&'a str> {
    let ty = declaration.child_by_field_name("type")?;
    text(of_kind(ty, "type_identifier")?, src)
}

/// The name, the type and the value of a `var_spec` like `x I = T{}`.
fn single_var<'t, 'a>(spec: Node<'t>, src: &'a str) -> Option<(&'a str, Node<'t>, Node<'t>)> {
    let mut c = spec.walk();
    let mut names = spec.children_by_field_name("name", &mut c);
    let name = names.next()?;
    if names.next().is_some() {
        return None;
    }
    let value = only(spec.child_by_field_name("value")?)?;
    Some((text(name, src)?, spec.child_by_field_name("type")?, value))
}

/// `T` in `T{}`, `&T{}` or `(*T)(nil)`.
fn asserted<'a>(value: Node, src: &'a str) -> Option<&'a str> {
    let name = match value.kind() {
        "composite_literal" => literal_type(value)?,
        "unary_expression" => literal_type(operand(value, "&", src)?)?,
        // `(*T)(nil)` reads as a call or as a conversion.
        "call_expression" => {
            let arg = only(value.child_by_field_name("arguments")?)?;
            of_kind(arg, "nil")?;
            let function = value.child_by_field_name("function")?;
            let deref = only(of_kind(function, "parenthesized_expression")?)?;
            of_kind(operand(deref, "*", src)?, "identifier")?
        }
        "type_conversion_expression" => {
            of_kind(value.child_by_field_name("operand")?, "nil")?;
            let ty = value.child_by_field_name("type")?;
            let pointer = only(of_kind(ty, "parenthesized_type")?)?;
            of_kind(only(of_kind(pointer, "pointer_type")?)?, "type_identifier")?
        }
        _ => return None,
    };
    text(name, src)
}

/// The plain type name of a composite literal.
fn literal_type(node: Node) -> Option<Node> {
    let ty = of_kind(node, "composite_literal")?.child_by_field_name("type")?;
    of_kind(ty, "type_identifier")
}

/// The operand of a unary expression with operator `op`.
fn operand<'t>(node: Node<'t>, op: &str, src: &str) -> Option<Node<'t>> {
    let node = of_kind(node, "unary_expression")?;
    (text(node.child_by_field_name("operator")?, src)? == op)
        .then(|| node.child_by_field_name("operand"))?
}

fn of_kind<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    (node.kind() == kind).then_some(node)
}

/// The named children, without comments.
fn children(node: Node) -> Vec<Node> {
    let mut c = node.walk();
    node.named_children(&mut c)
        .filter(|n| n.kind() != "comment")
        .collect()
}

/// The only named child.
fn only(node: Node) -> Option<Node> {
    match children(node).as_slice() {
        [child] => Some(*child),
        _ => None,
    }
}

fn text<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    src.get(node.byte_range())
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[[&str; 4]]) -> (usize, bool) {
        let (found, peak) = cost_in(["a/i.go", "a/u.go"], &Default::default(), files);
        (found, peak > 0)
    }

    /// The findings, and the length of the longest text that was parsed again.
    fn cost_in(paths: [&str; 2], modules: &GoModules, files: &[[&str; 4]]) -> (usize, usize) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .zip(paths)
            .map(|(&[base, ours, theirs, merged], path)| {
                let f = FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                };
                analyze_file(&f, false).unwrap()
            })
            .collect();
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], modules, None, &mut out));
        (out.len(), peak)
    }

    #[test]
    fn trees_are_read_only_after_an_interface_changed_and_a_type_was_added() {
        const IFACE: &str = "package a\n\ntype I interface {\n\tRun()\n}\n";
        const USER: &str = "package a\n\nfunc F() int { return 1 }\n";
        const TYPE: &str = "\ntype C struct{}\n\nfunc (C) Run() {}\n";
        let grown = IFACE.replace("Run()\n", "Run()\n\tStop()\n");
        let used = format!("{USER}{TYPE}\nfunc G() I {{ return C{{}} }}\n");
        let called = format!("{USER}\nfunc G() int {{ return F() }}\n");
        let unused = format!("package a\n{TYPE}");
        let commented = format!("// Package a.\n{IFACE}");
        let documented = IFACE.replace("\tRun()", "\t// Run runs.\n\tRun()");
        let resigned = IFACE.replace("Run()", "Run(n int)");
        let passed = format!("package a\n{TYPE}\nfunc Use(I) {{}}\n\nfunc G() {{ Use(C{{}}) }}\n");
        let grows = [IFACE, &grown, IFACE, &grown];
        let by_theirs = |text| [USER, USER, text, text];
        let resigns = [IFACE, &resigned, IFACE, &resigned];
        let adds = |text| ["package a\n", "package a\n", text, text];
        for (name, files) in [
            ("a return", [grows, by_theirs(&used)]),
            ("a call", [grows, adds(&passed)]),
            ("a signature and a return", [resigns, by_theirs(&used)]),
            ("a signature and a call", [resigns, adds(&passed)]),
        ] {
            assert_eq!(cost(&files), (1, true), "{name}");
        }
        for (name, files) in [
            ("only the interface grows", [grows, [USER; 4]]),
            ("only a signature changes", [resigns, [USER; 4]]),
            ("only the type is added", [[IFACE; 4], by_theirs(&used)]),
            ("only a call is added", [[IFACE; 4], adds(&passed)]),
            (
                "a method gets a comment",
                [[IFACE, &documented, IFACE, &documented], by_theirs(&used)],
            ),
            ("neither", [[IFACE; 4], by_theirs(&called)]),
            ("no type is added", [grows, by_theirs(&called)]),
            (
                "no return",
                [grows, ["package a\n", "package a\n", &unused, &unused]],
            ),
            (
                "the interface does not change",
                [[IFACE, &commented, IFACE, &commented], by_theirs(&used)],
            ),
            ("one side does both", [grows, [USER, &used, USER, &used]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }

    #[test]
    fn assignments_are_read_only_after_both_changes() {
        const IFACE: &str = "package a\n\ntype I interface {\n\tRun()\n}\n";
        const USER: &str = "package a\n";
        const USED: &str = "package a\n\ntype C struct{}\n\nfunc (C) Run() {}\n\n\
                            func G() {\n\tvar x I\n\tx = C{}\n\tx.Run()\n}\n";
        // The merged files are read for any `var`. Only base has the padding,
        // so a longer text means that the others were read too.
        let padding = format!("\n// {}\n", "x".repeat(1000));
        let cost = |files: [[&str; 4]; 2]| {
            let base = files.map(|f| format!("{}{padding}", f[0]));
            let mut files = files;
            for (f, base) in files.iter_mut().zip(&base) {
                f[0] = base;
            }
            let (found, longest) = cost_in(["a/i.go", "a/u.go"], &Default::default(), &files);
            (found, longest > padding.len(), longest > 0)
        };
        let grown = IFACE.replace("Run()\n", "Run()\n\tStop()\n");
        let grows = [IFACE, &grown, IFACE, &grown];
        let adds = [USER, USER, USED, USED];
        assert_eq!(cost([grows, adds]), (1, true, true));
        for (name, files, reads_merged) in [
            ("only the interface grows", [grows, [USER; 4]], false),
            ("only the assignment is added", [[IFACE; 4], adds], true),
            (
                "one side does both",
                [grows, [USER, USED, USER, USED]],
                true,
            ),
        ] {
            assert_eq!(cost(files), (0, false, reads_merged), "{name}");
        }
    }

    /// The unchanged files of the repository. A file without a text can't be
    /// read, and without files the directory can't be listed.
    struct Repo<'r>(Option<&'r [(&'r str, Option<&'r str>)]>);

    impl RepoFiles for Repo<'_> {
        fn files_in(&self, dir: &str) -> Option<Vec<String>> {
            let paths = self.0?.iter().map(|(path, _)| path.to_string());
            Some(paths.filter(|p| go_dir(p) == dir).collect())
        }

        fn read(&self, paths: &[String]) -> Vec<Option<String>> {
            let files = self.0.unwrap_or_default();
            let text = |p: &String| files.iter().find(|(path, _)| path == p)?.1;
            paths.iter().map(|p| text(p).map(str::to_string)).collect()
        }
    }

    /// The messages when one side changes the first text of each file to the
    /// second and the other to the third, and whether a dropped tree was parsed
    /// again.
    fn found_in(
        files: &[(&str, [&str; 3])],
        grower: MergeSide,
        repo: Option<&dyn RepoFiles>,
    ) -> (Vec<String>, bool) {
        let merge = |&(_, [base, grown, used]): &(&str, [&str; 3])| {
            let m = crate::line::merge_lines(base, grown, used, &Default::default());
            assert!(m.is_clean(), "{}", m.text);
            m.text
        };
        let merged: Vec<String> = files.iter().map(merge).collect();
        let versions = files.iter().zip(&merged);
        let analyzed: Vec<FileAnalysis> = versions
            .map(|(&(path, [base, grown, used]), merged)| {
                let (ours, theirs) = match grower {
                    MergeSide::Ours => (grown, used),
                    MergeSide::Theirs => (used, grown),
                };
                let f = FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                };
                analyze_file(&f, false).unwrap()
            })
            .collect();
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| {
            run(&analyzed, &[], &Default::default(), repo, &mut out);
        });
        assert!(out.iter().all(|f| f.side == Some(grower)));
        (out.into_iter().map(|f| f.message).collect(), peak > 0)
    }

    const SIDES: [(MergeSide, &str, &str); 2] = [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ];
    const H: &str = "package b\n\ntype I interface {\n\tA()\n}\n";
    const H_GROWN: &str = "package b\n\ntype I interface {\n\tA()\n\tB()\n}\n";
    const B: &str = "package b\n\ntype C struct{}\n\nfunc (C) A() {}\n\n\
                     func Z() int { return 0 }\n";
    const Z: &str = "func Z() int {\n\tvar x I\n\tx = C{}\n\tx.A()\n\treturn 0\n}\n";

    /// [`B`] after `edit`, and the same with the assignment `z` in `Z`.
    fn user(edit: (&str, &str), z: &str) -> [String; 2] {
        let base = B.replace(edit.0, edit.1);
        let used = base.replace("func Z() int { return 0 }\n", z);
        [base, used]
    }

    #[test]
    fn an_assignment_of_a_type_of_base_is_reported_with_a_repository() {
        let other = "package b\n\nvar _ = (*C)(nil)\n\nfunc (C) Other() {}\n";
        let unchanged = [
            ("b/x.go", Some(other)),
            ("b/notes.txt", None),
            (
                "c/c.go",
                Some("package c\n\ntype C struct{}\n\nfunc (C) B() {}\n"),
            ),
        ];
        let pointer = Z.replace("C{}", "&C{}");
        let nil = Z.replace("C{}", "(*C)(nil)");
        let tight = Z.replace("x = C{}", "x=C{}");
        for z in [Z, &pointer, &nil, &tight] {
            let [base, used] = user(("", ""), z);
            let files = [
                ("b/h.go", [H, H_GROWN, H]),
                ("b/b.go", [&*base, &*base, &*used]),
            ];
            for repo in [Repo(Some(&[])), Repo(Some(&unchanged))] {
                for (side, grower, author) in SIDES {
                    let want = format!(
                        "`I` gained method `B` in {grower}, but {author} assigns `C` to a \
                         variable of it (line 9) and `C` lacks it"
                    );
                    let (found, _) = found_in(&files, side, Some(&repo));
                    assert_eq!(found, [want], "{z}");
                }
            }
        }
        let resigned = H.replace("A()", "A(n int)");
        let [base, used] = user(("", ""), &Z.replace("\tx.A()\n", "\t_ = x\n"));
        let files = [
            ("b/h.go", [H, &*resigned, H]),
            ("b/b.go", [&*base, &*base, &*used]),
        ];
        for (side, grower, author) in SIDES {
            let want = format!(
                "`I` changed the signature of `A` in {grower}, but {author} assigns `C` to a \
                 variable of it (line 9) and `C` has the old one"
            );
            let (found, _) = found_in(&files, side, Some(&Repo(Some(&[]))));
            assert_eq!(found, [want]);
        }
    }

    #[test]
    fn a_type_of_base_whose_methods_are_not_all_known_is_not_reported() {
        let [base, used] = user(("", ""), Z);
        let files = [
            ("b/h.go", [H, H_GROWN, H]),
            ("b/b.go", [&*base, &*base, &*used]),
        ];
        let silent = |name: &str, repo: Option<&dyn RepoFiles>| {
            for (side, ..) in SIDES {
                assert_eq!(found_in(&files, side, repo).0, [""; 0], "{name}");
            }
        };
        silent("no repository", None);
        silent("no listing", Some(&Repo(None)));
        silent("unreadable", Some(&Repo(Some(&[("b/x.go", None)]))));
        for text in [
            "package b\n\nfunc (C) B() {}\n",
            "package b\n\nfunc (c *C) B() {}\n",
            "package b\n\ntype D = C\n",
            "package b\n\ntype (\n\tD = *C // An alias.\n)\n",
            "package b\n\ntype D =\n\t(C)",
            "package b\n\n//go:generate stringer\n",
        ] {
            silent(text, Some(&Repo(Some(&[("b/x.go", Some(text))]))));
        }
    }

    #[test]
    fn an_unclear_assignment_of_a_type_of_base_is_not_reported() {
        let inner = "func Z() int {\n\tvar x I\n\t{\n\t\tvar x any\n\t\tx = C{}\n\t\t_ = x\n\t}\n\
                     \t_ = x\n\treturn 0\n}\n";
        let embeds = ("C struct{}", "C struct{ D }");
        let same = ("", "");
        for (name, path, edit, z) in [
            ("`x` declared again", "b/b.go", same, inner),
            ("embedded type", "b/b.go", embeds, Z),
            (
                "build constraint",
                "b/b.go",
                ("package", "//go:build linux\n\npackage"),
                Z,
            ),
            ("file for Linux", "b/b_linux.go", same, Z),
            ("alias", "b/b.go", ("func (C)", "type D = C\n\nfunc (C)"), Z),
            ("pointer receiver", "b/b.go", ("(C) A", "(c *C) A"), Z),
            ("never implemented it", "b/b.go", (") A()", ") Other()"), Z),
            (
                "has the method",
                "b/b.go",
                ("func Z", "func (C) B() {}\n\nfunc Z"),
                Z,
            ),
            (
                "used before",
                "b/b.go",
                ("func Z", "var _ I = C{}\n\nfunc Z"),
                Z,
            ),
        ] {
            let [base, used] = user(edit, z);
            assert_ne!(base, used, "{name}");
            let files = [
                ("b/h.go", [H, H_GROWN, H]),
                (path, [&*base, &*base, &*used]),
            ];
            for (side, ..) in SIDES {
                let (found, _) = found_in(&files, side, Some(&Repo(Some(&[]))));
                assert_eq!(found, [""; 0], "{name}");
            }
        }
    }

    #[test]
    fn a_type_of_base_costs_nothing_without_both_changes() {
        let [base, used] = user(("", ""), Z);
        let (base, used) = (&*base, &*used);
        // No `var` in the merged files, so that only the new line can be a
        // reason to read them.
        let commented = base.replace("func Z", "// Z is 0.\nfunc Z");
        let y = |body: &str| format!("{base}\nfunc Y() {{ {body} }}\n");
        let (defined, listed) = (y("c := C{}; _ = c"), y("_ = []I{C{}}"));
        let of_itself = y("c := []C{}; _ = c");
        for (name, h, b, reads) in [
            ("both", [H, H_GROWN, H], [base, base, used], true),
            (
                "only the interface grows",
                [H, H_GROWN, H],
                [base; 3],
                false,
            ),
            (
                "another change",
                [H, H_GROWN, H],
                [base, base, &commented],
                false,
            ),
            (
                "a value of the type",
                [H, H_GROWN, H],
                [base, base, &defined],
                false,
            ),
            (
                "a slice of the type",
                [H, H_GROWN, H],
                [base, base, &of_itself],
                false,
            ),
            (
                "a slice of the interface",
                [H, H_GROWN, H],
                [base, base, &listed],
                true,
            ),
        ] {
            let files = [("b/h.go", h), ("b/b.go", b)];
            for (side, ..) in SIDES {
                let (found, parsed) = found_in(&files, side, Some(&Repo(Some(&[]))));
                assert_eq!((found.len(), parsed), (reads as usize, reads), "{name}");
            }
        }
        for (name, h, b) in [
            ("only the assignment is added", [H; 3], [base, base, used]),
            ("one side does both", [H, H_GROWN, H], [base, used, base]),
            ("already in base", [H, H_GROWN, H], [used; 3]),
        ] {
            // The merged files are read for any `var`, as without a repository.
            let files = [("b/h.go", h), ("b/b.go", b)];
            for (side, ..) in SIDES {
                let (found, _) = found_in(&files, side, Some(&Repo(Some(&[]))));
                assert_eq!(found, [""; 0], "{name}");
            }
        }
    }

    #[test]
    fn type_assertions_are_read_only_after_both_changes() {
        // No `var` or `return` in any file, which would be another reason to
        // read the merged ones.
        const USER: &str = "package b\n\ntype C struct{}\n\nfunc (C) A() {}\n";
        let asserts = format!("{USER}\nfunc F(i I) {{\n\t_ = i.(C)\n}}\n");
        let switches =
            format!("{USER}\nfunc F(i I) {{\n\tswitch i.(type) {{\n\tcase C:\n\t}}\n}}\n");
        let other = format!("{USER}\nfunc F(i I) {{\n\ti.A()\n}}\n");
        let documented = H.replace("\tA()", "\t// A is a method.\n\tA()");
        let grows = [H, H_GROWN, H];
        for (name, h, b, with_repo, reads) in [
            ("an assertion", grows, [USER, USER, &asserts], true, true),
            ("a switch", grows, [USER, USER, &switches], true, true),
            ("no repository", grows, [USER, USER, &asserts], false, false),
            ("only the interface grows", grows, [USER; 3], true, false),
            (
                "only the assertion",
                [H; 3],
                [USER, USER, &asserts],
                true,
                false,
            ),
            ("another change", grows, [USER, USER, &other], true, false),
            (
                "one side does both",
                grows,
                [USER, &asserts, USER],
                true,
                false,
            ),
            (
                "a comment",
                [H, &documented, H],
                [USER, USER, &asserts],
                true,
                false,
            ),
        ] {
            let files = [("b/h.go", h), ("b/b.go", b)];
            let repo = Repo(Some(&[]));
            let repo = with_repo.then_some(&repo as &dyn RepoFiles);
            for (side, ..) in SIDES {
                let (found, parsed) = found_in(&files, side, repo);
                assert_eq!((found.len(), parsed), (reads as usize, reads), "{name}");
            }
        }
    }

    #[test]
    fn a_declaration_of_append_is_found() {
        for text in [
            "func append(x []I, v any) []I { return x }",
            "func append[T any](x []T, v any) []T { return x }",
            "var append = f",
            "var x, append = f()",
            "var (\n\tappend func()\n)",
            "import append \"m/x\"",
            "\tappend=f",
        ] {
            assert!(declares_append(text), "{text}");
        }
        for text in [
            "var x = append(y, 1)",
            "\treturn append(x, 1)",
            "\tappend(x, 1)",
            "func (s S) append(x int) {}",
            "func appendAll() {}",
            "// Values to append are é.",
            "",
        ] {
            assert!(!declares_append(text), "{text}");
        }
    }

    #[test]
    fn uses_of_another_package_are_read_only_after_both_changes() {
        const IFACE: &str = "package a\n\ntype I interface {\n\tRun()\n}\n\n\
                             type S struct{}\n\nfunc (S) Use(i I) {}\n";
        const USER: &str = "package b\n\nimport \"m/a\"\n";
        const TYPE: &str = "\ntype C struct{}\n\nfunc (C) Run() {}\n";
        let modules: GoModules = std::array::from_fn(|_| vec![("", "m")]);
        // The merged files are read for any `var` or `return`. Only base has
        // the padding, so a longer text means that the others were read too.
        let padding = format!("\n// {}\n", "x".repeat(1000));
        let cost = |files: [[&str; 4]; 2]| {
            let base = files.map(|f| format!("{}{padding}", f[0]));
            let mut files = files;
            for (f, base) in files.iter_mut().zip(&base) {
                f[0] = base;
            }
            let (found, longest) = cost_in(["a/a.go", "b/b.go"], &modules, &files);
            (found, longest > padding.len(), longest > 0)
        };
        let grown = IFACE.replace("Run()\n", "Run()\n\tStop()\n");
        let grows = [IFACE, &grown, IFACE, &grown];
        for (name, user, using, reads_merged) in [
            ("a variable", "var N a.I\n", "var X a.I = C{}\n", true),
            (
                "several results",
                "func F() (a.I, error) { return nil, nil }\n",
                "func G() (a.I, error) { return C{}, nil }\n",
                true,
            ),
            (
                "a method call",
                "func F(s a.S) { s.Use(nil) }\n",
                "func G(s a.S) { s.Use(C{}) }\n",
                false,
            ),
        ] {
            let user = format!("{USER}\n{user}");
            let used = format!("{user}{TYPE}\n{using}");
            let adds = [&*user, &*user, &*used, &*used];
            assert_eq!(cost([grows, adds]), (1, true, true), "{name}");
            for (case, files) in [
                ("only the interface grows", [grows, [&*user; 4]]),
                ("only the type is added", [[IFACE; 4], adds]),
                (
                    "one side does both",
                    [grows, [&*user, &*used, &*user, &*used]],
                ),
            ] {
                assert_eq!(cost(files), (0, false, reads_merged), "{name}: {case}");
            }
        }
    }
}
