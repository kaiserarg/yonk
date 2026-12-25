//! Part of check 5, [`FindingKind::MissingField`]: one side turns a Go type
//! into an interface (often moving its methods to a new struct), the other
//! adds code written for the type as it was: a method on it, a literal `K{}`,
//! or a call `k.Run()` on a `*K`. Git merges this cleanly, but Go allows no
//! methods on an interface type, has no literals of one, and gives a pointer
//! to one no methods, so the result does not compile.
//!
//! # What counts
//!
//! The type must be declared exactly once in every version of the merge's
//! files of one package (a directory and a package name): written out as a
//! struct, map, slice, array, function or channel in base and on the side that
//! adds the code, and as an interface on the other side and in the merge.
//!
//! - *Method*: its receiver must be exactly that type or a pointer to it.
//! - *Literal*: `K{..}` or `&K{..}`, if the type had literals (no function or
//!   channel has).
//! - *Call*: `k.Run(..)`, where the file declares `k` with the written type
//!   `*K`, as a parameter, named result or variable, or as `k := new(K)`, and
//!   `Run` was a method of the type itself. On a `k` of type `K` the call
//!   still compiles. A `k := new(K)` counts only if nothing assigns to `k`
//!   again, no other `k` of the file is visible in a part of its scope, and
//!   the file does not declare a `new` of its own.
//!
//! A literal or call is reported once per file and type, and not next to an
//! added method. The side with the interface must have none left, or it was
//! broken before the merge.
//!
//! Anything unclear is left out: aliases, types named after other types, type
//! parameters, build constraints (another file may declare the type again), a
//! side that already had a method on its own interface, a file that gives the
//! type's name another meaning, files that can't be read, and a file without a
//! path (its package is unknown).
//!
//! Missed on purpose: literals and calls in other packages (`a.K{}`); calls on
//! any other `:=` variable (`k := &K{}` too, though its literal is reported),
//! on `var k = new(K)`, on a package-level variable of another file, on a
//! field or a call's result (`new(K).Run()`), and on `(k)`; method values
//! (`k.Run` without a call); promoted methods; literals without their type
//! (`[]K{{}}`); and types in a `type (...)` group that the parser keeps whole.
//!
//! # Cost
//!
//! The top-level declarations of the merged files, when their text has the
//! word `interface`; those of the other versions only when a merged file
//! declares a method on an interface, or when one side made a type an
//! interface and the other changed a file of the directory that names it. In
//! that last case the files the other side changed are walked too, if they
//! have the name, and after a new literal or call those of the first side.

use super::{
    go_dir, mentions, strip_dup_suffix, walk, FileAnalysis, Finding, FindingKind, GoUses,
    MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::entity::EntityKind;
use crate::Language;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use tree_sitter::Node;

/// `GOOS` and `GOARCH` values that constrain a file by its name
/// (`x_linux.go`), from Go's `internal/syslist`.
const PLATFORMS: &str = "aix android darwin dragonfly freebsd hurd illumos ios js linux nacl \
    netbsd openbsd plan9 solaris wasip1 windows zos 386 amd64 amd64p32 arm armbe arm64 arm64be \
    loong64 mips mipsle mips64 mips64le mips64p32 mips64p32le ppc ppc64 ppc64le riscv riscv64 \
    s390 s390x sparc sparc64 wasm";

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = files
        .iter()
        .filter(|f| f.lang == Language::Go && f.path.is_some())
        .collect();
    if !files.iter().any(|f| f.src[MERGED].contains("interface")) {
        return;
    }
    // A file that can't be read may declare anything.
    if !files.iter().all(|f| (0..4).all(|v| f.tree_ok(v))) {
        return;
    }
    let Some(merged) = collect(&files, MERGED) else {
        return;
    };
    let converted = conversions(&files);
    if converted.is_empty() && merged.values().all(|p| p.candidates().next().is_none()) {
        return;
    }
    let (Some(base), Some(ours), Some(theirs)) = (
        collect(&files, BASE),
        collect(&files, OURS),
        collect(&files, THEIRS),
    ) else {
        return;
    };
    for (key, merged) in &merged {
        let (Some(base), Some(ours), Some(theirs)) =
            (base.get(key), ours.get(key), theirs.get(key))
        else {
            continue; // The package is not in every version.
        };
        if opaque.iter().any(|t| in_package(t, key.1)) {
            continue;
        }
        let merge = Merge {
            files: &files,
            dir: key.0,
            package: key.1,
            pkgs: [base, ours, theirs, merged],
        };
        let mut reported = BTreeSet::new();
        for (ty, method) in merged.candidates() {
            if let Some(finding) = merge.judge(ty, method) {
                reported.insert(ty);
                out.push(finding);
            }
        }
        for &(_, ty) in converted.iter().filter(|(dir, _)| *dir == key.0) {
            if !reported.contains(ty) {
                // `None` means something is unclear: report nothing.
                let found = merge.judge_uses(ty, out).unwrap_or_default();
                out.extend(found);
            }
        }
    }
}

/// The types, by directory, that one side seems to have made an interface
/// while the other changed a file of the directory that has the name. Reads
/// no tree.
fn conversions<'f>(files: &[&'f FileAnalysis]) -> BTreeSet<(&'f str, &'f str)> {
    let mut found = BTreeSet::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        for f in files.iter().filter(|f| f.src[x] != f.src[BASE]) {
            let Some(dir) = f.path.map(go_dir) else {
                continue;
            };
            let in_dir = || files.iter().filter(|g| g.path.map(go_dir) == Some(dir));
            for (ty, interface) in type_entities(f, x) {
                if interface
                    && in_dir()
                        .flat_map(|g| type_entities(g, BASE))
                        .any(|(name, interface)| name == ty && !interface)
                    && in_dir().any(|g| g.src[y] != g.src[BASE] && mentions(g.src[y], ty))
                {
                    found.insert((dir, ty));
                }
            }
        }
    }
    found
}

/// The types that are entities in version `v`, and whether their declaration
/// reads `K interface`.
fn type_entities<'f>(
    f: &'f FileAnalysis<'_>,
    v: usize,
) -> impl Iterator<Item = (&'f str, bool)> + 'f {
    let src: &'f str = f.src[v];
    f.entities[v]
        .iter()
        .filter(|e| e.kind == EntityKind::Type)
        .map(|e| (strip_dup_suffix(&e.name), e))
        // Members (`K.x`), and the ends of types and groups (`K }`).
        .filter(|(name, _)| !name.contains(['.', ' ']))
        .map(move |(name, e)| {
            let text = src.get(e.span.clone()).unwrap_or_default();
            (name, reads_interface(text, name))
        })
}

/// Whether the first line of `text` that declares `name`, below any doc
/// comment, makes it an interface.
fn reads_interface(text: &str, name: &str) -> bool {
    text.lines()
        .find_map(|line| {
            let line = line.trim_start();
            let spec = line.strip_prefix("type").map_or(line, str::trim_start);
            let rest = [spec, line].iter().find_map(|l| l.strip_prefix(name))?;
            rest.starts_with([' ', '\t']).then(|| rest.trim_start())
        })
        .is_some_and(|ty| ty.starts_with("interface"))
}

/// One package in the four versions.
struct Merge<'m, 'a> {
    files: &'m [&'m FileAnalysis<'a>],
    dir: &'a str,
    package: &'a str,
    pkgs: [&'m Pkg<'a>; 4],
}

impl Merge<'_, '_> {
    /// The side that made `ty` an interface, if the other side still has it
    /// as it was in base and every build has all of its declarations.
    fn conversion(&self, ty: &str) -> Option<MergeSide> {
        let [base, ours, theirs, merged] = self.pkgs;
        let side = match (ours.only_type(ty)?.1, theirs.only_type(ty)?.1) {
            (Def::Interface, Def::Concrete { .. }) => MergeSide::Ours,
            (Def::Concrete { .. }, Def::Interface) => MergeSide::Theirs,
            _ => return None,
        };
        let converter = self.pkgs[side.version()];
        if !matches!(base.only_type(ty)?.1, Def::Concrete { .. })
            || merged.only_type(ty)?.1 != Def::Interface
            || converter.methods.keys().any(|&(t, _)| t == ty)
        {
            return None;
        }
        let mut types = self.pkgs.iter().filter_map(|p| p.only_type(ty));
        types
            .all(|(file, _)| self.for_every_build(file))
            .then_some(side)
    }

    fn for_every_build(&self, file: usize) -> bool {
        self.files.get(file).is_some_and(|f| !constrained(f))
    }

    /// The finding for `method`, which the merge declares on the interface
    /// `ty`, if the merge broke it.
    fn judge(&self, ty: &str, method: &str) -> Option<Finding> {
        let side = self.conversion(ty)?;
        let [base, _, _, merged] = self.pkgs;
        let adder = self.pkgs[side.other().version()];
        if base.methods.contains_key(&(ty, method)) {
            return None;
        }
        let added = adder.methods.get(&(ty, method))?;
        let kept = merged.methods.get(&(ty, method))?;
        if !added
            .iter()
            .chain(kept)
            .all(|&(file, _)| self.for_every_build(file))
        {
            return None;
        }
        let &(file, pointer) = kept.first()?;
        let shown = match pointer {
            true => format!("(*{ty}).{method}"),
            false => format!("{ty}.{method}"),
        };
        Some(Finding {
            path: self.files.get(file)?.path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: format!("{ty}.{method}"),
            side: Some(side),
            message: format!(
                "{} made `{ty}` an interface, but {} added the method `{shown}`; \
                 Go allows no methods on an interface type",
                side.name(),
                side.other().name(),
            ),
        })
    }

    /// The findings, one per file, for the literals and calls that only
    /// compile while `ty` is no interface. `out` has what other checks found.
    fn judge_uses(&self, ty: &str, out: &[Finding]) -> Option<Vec<Finding>> {
        let side = self.conversion(ty)?;
        let (x, y) = (side.version(), side.other().version());
        let adder = self.pkgs[y];
        let Def::Concrete { literal } = adder.only_type(ty)?.1 else {
            return None;
        };
        let in_dir = || {
            let files = self.files.iter().copied();
            files.filter(|f| f.path.map(go_dir) == Some(self.dir))
        };
        let mut found = Vec::new();
        for f in in_dir().filter(|f| f.src[y] != f.src[BASE] && !constrained(f)) {
            let read = |v: usize| read_uses(f, v, self.package, ty);
            // Each only if the one before has a use.
            let Some(merged) = read(MERGED).filter(|m| !m.is_empty()) else {
                continue;
            };
            let Some(added) = read(y).filter(|a| !a.is_empty()) else {
                continue;
            };
            let Some(base) = read(BASE) else { continue };
            let times = |all: &[Use], u: &Use| all.iter().filter(|o| o.text == u.text).count();
            let reported = |symbol: &str| {
                out.iter()
                    .any(|o| o.path.as_deref() == f.path && o.symbol == symbol)
            };
            let new = merged.iter().find(|u| {
                !u.unsure
                    && times(&added, u) > times(&base, u)
                    && match u.method {
                        None => literal && !reported(ty),
                        // Otherwise it was broken before, or is promoted.
                        Some(m) => adder.methods.contains_key(&(ty, m)) && !reported(m),
                    }
            });
            let Some(new) = new else { continue };
            let (symbol, what) = match new.method {
                None => (
                    ty.to_string(),
                    format!(
                        "the literal `{}`; an interface type has no literals",
                        new.shown
                    ),
                ),
                Some(method) => (
                    format!("{ty}.{method}"),
                    format!(
                        "the call `{}` on a `*{ty}`; a pointer to an interface has no methods",
                        new.shown
                    ),
                ),
            };
            found.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::MissingField,
                symbol,
                side: Some(side),
                message: format!(
                    "{} made `{ty}` an interface, but {} added {what}",
                    side.name(),
                    side.other().name(),
                ),
            });
        }
        // A use on the converting side was broken before the merge.
        if !found.is_empty() {
            for f in in_dir() {
                if !read_uses(f, x, self.package, ty)?.is_empty() {
                    return None;
                }
            }
        }
        Some(found)
    }
}

// ------------------------------------------------------------------ Uses

/// Longer literals and calls are not shown whole.
const SHOWN_MAX: usize = 40;

/// A literal of a type, or a call on a variable that is a pointer to it.
struct Use<'a> {
    /// The called method; `None` for a literal.
    method: Option<&'a str>,
    /// The whole expression, with single spaces.
    text: String,
    /// The expression as a message shows it.
    shown: String,
    /// The variable is assigned again or shares its name: counted, not
    /// reported.
    unsure: bool,
}

impl<'a> Use<'a> {
    /// `head` and `short` make the shown text of a long expression.
    fn new(
        node: Node,
        head: &str,
        short: &str,
        method: Option<&'a str>,
        src: &str,
    ) -> Option<Self> {
        let whole = text(node, src)?;
        let shown = if whole.len() > SHOWN_MAX || whole.contains(['\n', '`']) {
            format!("{head}{short}")
        } else {
            whole.to_string()
        };
        Some(Self {
            method,
            text: whole.split_whitespace().collect::<Vec<_>>().join(" "),
            shown,
            unsure: false,
        })
    }
}

/// The literals of the package's type `ty` in version `v` of the file, and the
/// calls on variables written as `*ty` or `k := new(ty)`, in source order; none
/// if the file is not in `package`. `None` if the version can't be read or may
/// give `ty` another meaning.
fn read_uses<'a>(f: &FileAnalysis<'a>, v: usize, package: &str, ty: &str) -> Option<Vec<Use<'a>>> {
    let src = f.src[v];
    if !mentions(src, ty) {
        return Some(Vec::new());
    }
    let tree = f.tree(v)?;
    if package_name(&children(tree.root_node()), src)? != package {
        return Some(Vec::new());
    }
    let scan = GoUses::new(&tree, src, "");
    let bound = scan.bindings.get(ty);
    if scan.imports.contains_key(ty)
        || bound.is_some_and(|all| all.iter().any(|b| b.range.start != 0))
    {
        return None;
    }
    let mut other_meaning = false;
    let mut found: Vec<Use> = Vec::new();
    // The variables written as `*ty`, by name and start of their binding.
    let mut pointers: HashSet<(&str, usize)> = HashSet::new();
    let mut note = |node: Node, start: usize| {
        let ty_node = node.child_by_field_name("type");
        if ty_node.is_some_and(|t| is_pointer_to(t, ty, src)) {
            let mut c = node.walk();
            let names = node.children_by_field_name("name", &mut c);
            pointers.extend(names.filter_map(|n| Some((text(n, src)?, start))));
        }
    };
    // The variables of `k := new(ty)`, in the same way.
    let mut made: HashSet<(&str, usize)> = HashSet::new();
    // The variables that are assigned to, and where.
    let mut assigned: Vec<(&str, usize)> = Vec::new();
    let mut own_new = scan.imports.contains_key("new") || scan.bindings.contains_key("new");
    // The calls in `found`: their index, variable and offset. Judged after the
    // walk, as a package-level variable may be declared below its use.
    let mut calls: Vec<(usize, &str, usize)> = Vec::new();
    walk(&tree, |node| match node.kind() {
        "function_declaration" | "method_declaration" | "func_literal" => {
            own_new |= node.kind() == "function_declaration"
                && node.child_by_field_name("name").and_then(|n| text(n, src)) == Some("new");
            // `[K, V]` of `func (m *Map[K, V])` binds names too.
            let receiver = node.child_by_field_name("receiver");
            let args = receiver
                .and_then(|r| text(r, src))
                .and_then(|r| r.split_once('['));
            other_meaning |= args.is_some_and(|(_, args)| mentions(args, ty));
            if let Some(body) = node.child_by_field_name("body") {
                for list in ["parameters", "result"] {
                    let list = node.child_by_field_name(list);
                    for p in list.map(children).unwrap_or_default() {
                        if p.kind() == "parameter_declaration" {
                            note(p, body.start_byte());
                        }
                    }
                }
            }
        }
        "var_spec" => {
            let start = if package_level(node) {
                0
            } else {
                node.end_byte()
            };
            note(node, start);
        }
        "type_parameter_declaration" => {
            let mut c = node.walk();
            for name in node.children_by_field_name("name", &mut c) {
                let name = text(name, src);
                other_meaning |= name == Some(ty);
                own_new |= name == Some("new");
            }
        }
        "short_var_declaration" => {
            let list = |field| node.child_by_field_name(field).map(children);
            let (left, right) = (list("left"), list("right"));
            let (left, right) = (left.unwrap_or_default(), right.unwrap_or_default());
            if left.len() == right.len() {
                let pairs = left.into_iter().zip(right);
                let new = pairs.filter(|(_, value)| is_new_of(*value, ty, src));
                made.extend(new.filter_map(|(k, _)| Some((text(k, src)?, node.end_byte()))));
            }
        }
        // With `:=` the last two declare; that is a second binding anyway.
        "assignment_statement" | "range_clause" | "receive_statement" => {
            let left = node.child_by_field_name("left").map(children);
            let names = left.unwrap_or_default().into_iter();
            let names = names.filter(|n| n.kind() == "identifier");
            assigned.extend(names.filter_map(|n| Some((text(n, src)?, n.start_byte()))));
        }
        "composite_literal" => {
            let literal = node
                .child_by_field_name("type")
                .filter(|t| t.kind() == "type_identifier" && text(*t, src) == Some(ty));
            if literal.is_some() {
                found.extend(Use::new(node, ty, "{...}", None, src));
            }
        }
        "call_expression" => {
            if let Some((on, method)) = called(node, src) {
                let head = format!("{on}.{method}");
                if let Some(call) = Use::new(node, &head, "(...)", Some(method), src) {
                    calls.push((found.len(), on, node.start_byte()));
                    found.push(call);
                }
            }
        }
        _ => {}
    });
    if other_meaning {
        return None;
    }
    let mut dropped: HashSet<usize> = HashSet::new();
    for (i, on, at) in calls {
        let all = scan.bindings.get(on).map_or(&[][..], Vec::as_slice);
        let around = || all.iter().filter(|b| b.range.contains(&at));
        let innermost = around().max_by_key(|b| b.range.start);
        if innermost.is_some_and(|b| pointers.contains(&(on, b.range.start))) {
            continue;
        }
        // `k, err := f()` in the same scope assigns to the `k` before it.
        let variable = innermost.and_then(|inner| {
            around().find(|b| b.range.end == inner.range.end && made.contains(&(on, b.range.start)))
        });
        let Some(variable) = variable else {
            dropped.insert(i);
            continue;
        };
        let scope = &variable.range;
        let shared = all
            .iter()
            .filter(|b| b.range.start < scope.end && scope.start < b.range.end)
            .count()
            > 1;
        let again = || {
            assigned
                .iter()
                .any(|(k, at)| *k == on && scope.contains(at))
        };
        if let Some(call) = found.get_mut(i) {
            call.unsure = own_new || shared || again();
        }
    }
    let mut i = 0;
    found.retain(|_| {
        i += 1;
        !dropped.contains(&(i - 1))
    });
    Some(found)
}

/// `k` and `Run` of a call `k.Run(..)` on a plain identifier.
fn called<'a>(call: Node, src: &'a str) -> Option<(&'a str, &'a str)> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "selector_expression" {
        return None;
    }
    let on = function.child_by_field_name("operand")?;
    if on.kind() != "identifier" {
        return None;
    }
    let method = function.child_by_field_name("field")?;
    Some((text(on, src)?, text(method, src)?))
}

/// Whether the type is written `*name`.
fn is_pointer_to(ty: Node, name: &str, src: &str) -> bool {
    ty.kind() == "pointer_type"
        && only(ty).is_some_and(|t| t.kind() == "type_identifier" && text(t, src) == Some(name))
}

/// Whether the expression is `new(name)`.
fn is_new_of(value: Node, name: &str, src: &str) -> bool {
    let field = |field| value.child_by_field_name(field);
    value.kind() == "call_expression"
        && field("function")
            .is_some_and(|f| f.kind() == "identifier" && text(f, src) == Some("new"))
        && field("arguments")
            .and_then(only)
            .is_some_and(|t| t.kind() == "type_identifier" && text(t, src) == Some(name))
}

/// Whether a `var_spec` stands outside any function.
fn package_level(spec: Node) -> bool {
    let mut up = spec.parent();
    while let Some(node) = up.filter(|n| matches!(n.kind(), "var_spec_list" | "var_declaration")) {
        up = node.parent();
    }
    up.is_some_and(|n| n.kind() == "source_file")
}

/// Whether a line of `text` starts with the clause `package <name>`.
fn in_package(text: &str, name: &str) -> bool {
    text.lines().any(|l| {
        l.trim_start()
            .strip_prefix("package")
            .is_some_and(|rest| rest.starts_with([' ', '\t']) && mentions(rest, name))
    })
}

/// Whether some builds leave the file out, in any version: by a build
/// constraint, or by its name (`x_linux.go`, `_x.go`).
fn constrained(f: &FileAnalysis) -> bool {
    let Some(path) = f.path else { return true };
    let name = path.rsplit_once('/').map_or(path, |(_, n)| n);
    let stem = name.strip_suffix(".go").unwrap_or(name);
    let stem = stem.strip_suffix("_test").unwrap_or(stem);
    name.starts_with(['_', '.'])
        || stem
            .rsplit_once('_')
            .is_some_and(|(_, last)| PLATFORMS.split(' ').any(|p| p == last))
        || f.src.iter().flat_map(|s| s.lines()).any(|l| {
            l.trim_start()
                .strip_prefix("//")
                .is_some_and(|l| l.starts_with("go:build") || l.trim_start().starts_with("+build"))
        })
}

// -------------------------------------------------------------- Packages

/// What a type declaration says the type is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Def {
    Interface,
    /// A type literal that can have methods, and whether it has composite
    /// literals (`K{}`).
    Concrete {
        literal: bool,
    },
    /// An alias, a generic type, or a type named after another.
    Unknown,
}

/// What one version of the merge's files declares at the top level of one
/// package. Files are indices.
#[derive(Default)]
struct Pkg<'a> {
    types: BTreeMap<&'a str, Vec<(usize, Def)>>,
    /// (type, method) -> the files that declare it, and whether the receiver
    /// is a pointer.
    methods: BTreeMap<(&'a str, &'a str), Vec<(usize, bool)>>,
}

/// The packages of one version, by directory and name.
type Pkgs<'a> = BTreeMap<(&'a str, &'a str), Pkg<'a>>;

impl<'a> Pkg<'a> {
    /// The only declaration of `name`: its file and what it is.
    fn only_type(&self, name: &str) -> Option<(usize, Def)> {
        match self.types.get(name)?.as_slice() {
            [only] => Some(*only),
            _ => None,
        }
    }

    /// The methods declared on an interface, with their type.
    fn candidates(&self) -> impl Iterator<Item = (&'a str, &'a str)> + '_ {
        self.methods
            .keys()
            .copied()
            .filter(|(ty, _)| matches!(self.only_type(ty), Some((_, Def::Interface))))
    }
}

/// The packages of version `v`; `None` if a file can't be read.
fn collect<'a>(files: &[&FileAnalysis<'a>], v: usize) -> Option<Pkgs<'a>> {
    let mut pkgs = Pkgs::new();
    for (i, f) in files.iter().enumerate() {
        let Some(path) = f.path else { continue };
        let tree = f.tree(v)?;
        let src = f.src[v];
        let decls = children(tree.root_node());
        let Some(name) = package_name(&decls, src) else {
            continue; // No such file in this version.
        };
        let dir = go_dir(path);
        let pkg = pkgs.entry((dir, name)).or_default();
        for decl in decls {
            match decl.kind() {
                "type_declaration" => {
                    for spec in children(decl) {
                        if let Some(name) =
                            spec.child_by_field_name("name").and_then(|n| text(n, src))
                        {
                            pkg.types.entry(name).or_default().push((i, def(spec)));
                        }
                    }
                }
                "method_declaration" => {
                    if let Some((ty, method, pointer)) = method(decl, src) {
                        let at = pkg.methods.entry((ty, method)).or_default();
                        at.push((i, pointer));
                    }
                }
                _ => {}
            }
        }
    }
    Some(pkgs)
}

/// The name in the package clause among a file's top-level nodes.
fn package_name<'a>(decls: &[Node], src: &'a str) -> Option<&'a str> {
    let clause = decls.iter().find(|n| n.kind() == "package_clause")?;
    text(*children(*clause).first()?, src)
}

/// What a `type_spec` or a `type_alias` declares.
fn def(spec: Node) -> Def {
    if spec.kind() != "type_spec" || spec.child_by_field_name("type_parameters").is_some() {
        return Def::Unknown;
    }
    match spec.child_by_field_name("type").map(|t| t.kind()) {
        Some("interface_type") => Def::Interface,
        Some("struct_type" | "map_type" | "slice_type" | "array_type") => {
            Def::Concrete { literal: true }
        }
        Some("function_type" | "channel_type") => Def::Concrete { literal: false },
        _ => Def::Unknown,
    }
}

/// The receiver's type, the name, and whether the receiver is a pointer;
/// `None` for a receiver that is not a plain type name.
fn method<'a>(decl: Node, src: &'a str) -> Option<(&'a str, &'a str, bool)> {
    let name = text(decl.child_by_field_name("name")?, src)?;
    let param = only(decl.child_by_field_name("receiver")?)?;
    if param.kind() != "parameter_declaration" {
        return None;
    }
    let mut ty = param.child_by_field_name("type")?;
    let mut pointer = false;
    loop {
        match ty.kind() {
            "type_identifier" => return Some((text(ty, src)?, name, pointer)),
            "parenthesized_type" => {}
            "pointer_type" if !pointer => pointer = true,
            _ => return None,
        }
        ty = only(ty)?;
    }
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

    const K: &str = "package a\n\ntype K struct{}\n";
    const INTERFACE: &str = "package a\n\ntype K interface{ Run() }\n";
    const USE: &str = "package a\n\nfunc G() { _ = K{} }\n";
    const NEW: &str = "package a\n\nfunc G() {\n\tk := new(K)\n\tk.Run()\n}\n";
    const OTHER: &str = "package a\n\nfunc G() {}\n";

    /// The files as `[base, ours, theirs, merged]`, without their trees.
    fn analyzed<'a>(files: &[[&'a str; 4]]) -> Vec<FileAnalysis<'a>> {
        files
            .iter()
            .zip(["a/k.go", "a/u.go"])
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
            .collect()
    }

    /// The findings, and the most source bytes parsed again at once.
    fn cost(files: &[[&str; 4]]) -> (usize, usize) {
        let files = analyzed(files);
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], &mut out));
        (out.len(), peak)
    }

    #[test]
    fn a_conversion_needs_an_interface_and_a_use_of_the_name() {
        let doc =
            |text: &str| text.replace("type K", "// K interface\n// type K interface\ntype K");
        let grouped =
            |ty: &str| format!("package a\n\ntype (\n\tN int\n\n\t// K is a type.\n\tK {ty}\n)\n");
        let two = INTERFACE.replace("{ Run() }", "{\n\tRun()\n\tStop()\n}");
        let field = K.replace("{}", "{\n\tx interface{}\n}");
        let one_line = K.replace("{}", "{ x interface{} }");
        let alias = K.replace("K struct{}", "K = interface{}");
        let (doc_k, doc_i) = (doc(K), doc(INTERFACE));
        let (group_k, group_i) = (grouped("struct{}"), grouped("interface{ Run() }"));
        let ours = |base, ours| [base, ours, base, ours];
        let added = |text| ["", "", text, text];
        for (name, files, want) in [
            ("converted", [ours(K, INTERFACE), added(USE)], true),
            ("doc comment", [ours(&doc_k, &doc_i), added(USE)], true),
            ("group", [ours(&group_k, &group_i), added(USE)], true),
            ("a new method", [ours(INTERFACE, &two), added(USE)], false),
            ("a new field", [ours(K, &field), added(USE)], false),
            ("a one-line field", [ours(K, &one_line), added(USE)], false),
            ("an alias", [ours(K, &alias), added(USE)], false),
            ("a new interface", [ours("", INTERFACE), added(USE)], false),
            ("no use", [ours(K, INTERFACE), added(OTHER)], false),
            ("one side", [ours(K, INTERFACE), ours("", USE)], false),
        ] {
            let files = analyzed(&files);
            let files: Vec<&FileAnalysis> = files.iter().collect();
            let mut found = BTreeSet::new();
            let peak = reparsed::peak_of(|| found = conversions(&files));
            let want: BTreeSet<_> = want.then_some(("a", "K")).into_iter().collect();
            assert_eq!((found, peak), (want, 0), "{name}");
        }
    }

    #[test]
    fn no_tree_is_read_without_an_interface() {
        let edited = K.replace("{}", "{ n int }");
        for used in [USE, NEW] {
            let files = [[K, &edited, K, &edited], ["", "", used, used]];
            assert_eq!(cost(&files), (0, 0));
        }
    }

    #[test]
    fn only_the_merge_is_read_without_a_conversion() {
        let padded = format!("{INTERFACE}\n// {}\n", "x".repeat(500));
        let edited = INTERFACE.replace("Run()", "Run(); Stop()");
        let (found, peak) = cost(&[[&padded, &edited, &padded, &edited], ["", "", USE, USE]]);
        assert_eq!(found, 0);
        assert!(peak <= edited.len().max(USE.len()), "{peak}");
    }

    #[test]
    fn a_conversion_with_a_use_reads_one_tree_at_a_time() {
        let method = format!("{K}\nfunc (K) Run() {{}}\n");
        for (k, used) in [(K, USE), (method.as_str(), NEW)] {
            let files = [[k, INTERFACE, k, INTERFACE], ["", "", used, used]];
            let (found, peak) = cost(&files);
            assert_eq!(found, 1, "{used}");
            let longest = k.len().max(INTERFACE.len()).max(used.len());
            assert!(peak <= longest, "{peak}");
        }
    }
}
