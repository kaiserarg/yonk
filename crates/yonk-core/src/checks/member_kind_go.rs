//! A Go use written for a field or variable that the other side turned into a
//! method or function: one side turns the field `Timeout` of `C` into
//! `func (c C) Timeout() int`, or `var Root` into `func Root() string`, and
//! the other adds `c.Timeout + 1` or `Root + "/b"`. Git merges this cleanly,
//! but the result does not compile.
//!
//! The same goes for an assignment to a variable that the other side turned
//! into a constant: `var Max` becomes `const Max`, and the other side adds
//! `Max = 4`.
//!
//! # What counts
//!
//! In one package (a directory and a package name) of the merge's files, the
//! field or variable must be declared in base and on the side that adds the
//! use, the method, function or constant on the other side and in the merge,
//! and neither anywhere else. The side that made the change must have no such
//! use left, or it was broken before the merge.
//!
//! A method or function is a value too, so only a use that no such value
//! allows counts: an operand of an arithmetic, bitwise or comparison operator
//! (`==` and `!=` only if the other operand is not `nil`), or the operand of
//! an index or slice expression.
//!
//! - *Field to method*: `v.Timeout` counts if `v` is a parameter, receiver,
//!   named result or local variable whose type `C` or `*C` is written where
//!   it is declared, and `C` is a struct in every version.
//! - *Variable to function*: `Root` counts unless the file gives the name to
//!   something else where the use is.
//! - *Variable to constant*: every read stays valid, so only an assignment
//!   counts: `Max = 4`, `Max += 1`, `Max++`, or `Max` among the targets of
//!   `Max, x = 1, 2`. `Max := 4` declares a new variable. The same rules
//!   decide whether `Max` is the package's, and the finding gives the line.
//!
//! # Other packages
//!
//! A use through an import counts too: `a.Root + "/b"`, `a.Max = 4`, or
//! `t.Timeout + 1` where `t` is written as an `a.C` or `*a.C`. The file must
//! import exactly the path that the nearest `go.mod` gives the package, be in
//! the same module, and both must hold in every version. `a` is the import's
//! alias or the package's own name, and no local may hide it.
//!
//! Such uses are not reported at all if a file of the changed package has a
//! build constraint, its directory's files disagree on the package's name, a
//! `_test.go` file there declares a name involved, a file that may have such a
//! use can't be read, or the side that made the change still has one.
//!
//! # Missed on purpose
//!
//! - Operands of unknown type (a call result such as `a.New().Root`, a
//!   package-level variable, the field in `a.b.Timeout`), `&&`, `||` and unary
//!   operators, assignments to what became a method or function (`+=`,
//!   `++`), and names like a builtin's.
//! - What else a constant does not allow: `&a.Max`, and an assignment by
//!   `for a.Max = range` or `case a.Max = <-c`. Also a variable that is not
//!   the first name of its declaration (`var A, Max = 1, 2`).
//! - Packages with build constraints or files that can't be read where they
//!   matter.
//! - From other packages: dot imports, files that use cgo, another module, and
//!   any import when no `go.mod` is known or one side changed the module path.
//!
//! # Cost
//!
//! A look at the names that changed Go files define. Trees are read only when
//! one side seems to have converted a field or variable (for a constant, by
//! the keyword `var` or `const` in its text) and the other side changed a file
//! that has its name (in another directory, also the package's import path);
//! then only those of the files in that directory, or with that import path,
//! that have the names involved, each distinct version once.

use super::{
    arity::GoModules, count, fields::go_struct_members, go_dir, mentions, node_field,
    strip_dup_suffix, walk, FileAnalysis, Finding, FindingKind, GoUses, MergeSide, BASE, MERGED,
    OURS, THEIRS,
};
use crate::entity::EntityKind;
use crate::Language;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use tree_sitter::Node;

/// `GOOS` and `GOARCH` values that constrain a file by its name
/// (`x_linux.go`), from Go's `internal/syslist`.
const PLATFORMS: &str = "aix android darwin dragonfly freebsd hurd illumos ios js linux nacl \
    netbsd openbsd plan9 solaris wasip1 windows zos 386 amd64 amd64p32 arm armbe arm64 arm64be \
    loong64 mips mipsle mips64 mips64le mips64p32 mips64p32le ppc ppc64 ppc64le riscv riscv64 \
    s390 s390x sparc sparc64 wasm";

/// Names that are never looked at: Go's special ones, and the predeclared
/// ones, which still mean something without a declaration.
const SKIPPED: &str = "_ init main any append bool byte cap clear close comparable complex \
    complex128 complex64 copy delete error false float32 float64 imag int int16 int32 int64 int8 \
    iota len make max min new nil panic print println real recover rune string true uint uint16 \
    uint32 uint64 uint8 uintptr";

/// A name whose definition `side` seems to have converted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Candidate<'a> {
    name: &'a str,
    side: MergeSide,
    /// The type that had the field and has the method; `None` for a variable
    /// that became a function or a constant.
    ty: Option<&'a str>,
    /// Whether a variable became a constant.
    constant: bool,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    modules: &GoModules,
    out: &mut Vec<Finding>,
) {
    let mut dirs: BTreeMap<&str, Vec<&FileAnalysis>> = BTreeMap::new();
    let mut all: Vec<&FileAnalysis> = Vec::new();
    for f in files.iter().filter(|f| f.lang == Language::Go) {
        if let Some(path) = f.path {
            dirs.entry(go_dir(path)).or_default().push(f);
            all.push(f);
        }
    }
    for (dir, files) in dirs {
        let import = OnceCell::new();
        let import = || import.get_or_init(|| sure_import(dir, modules)).as_ref();
        // Whether side `y` changed a file that may use the package's `name`
        // through an import.
        let elsewhere = |name: &str, y: usize| {
            exported(name)
                && import().is_some_and(|(_, path)| {
                    all.iter().any(|f| {
                        let has = |v: usize| f.src[v].contains(path) && mentions(f.src[v], name);
                        f.src[y] != f.src[BASE] && has(y) && has(MERGED)
                    })
                })
        };
        let candidates = candidates(&files, &elsewhere);
        // A file that can't be read may declare anything.
        if candidates.is_empty()
            || skipped_dir(dir)
            || !files.iter().all(|f| (0..4).all(|v| f.tree_ok(v)))
        {
            continue;
        }
        let names: BTreeSet<&str> = candidates
            .iter()
            .flat_map(|c| [Some(c.name), c.ty])
            .flatten()
            .collect();
        let facts: Option<Vec<Versions>> = files.iter().map(|f| read(f, &names)).collect();
        let Some(facts) = facts else { continue };
        let package = Package {
            files: &files,
            facts: &facts,
        };
        let others = import().map(|(module, path)| Others {
            files: &all,
            facts: all.iter().map(|_| OnceCell::new()).collect(),
            names: &names,
            modules,
            dir,
            module,
            path,
        });
        for c in &candidates {
            // `None` means something is unclear: report nothing.
            let _ = package.judge(c, others.as_ref(), opaque, out);
        }
    }
}

/// The conversions in one directory, when the other side changed a file that
/// has the name, in the directory or, as `elsewhere` tells for a name and that
/// side's version, in another one. Reads no tree.
fn candidates<'f>(
    files: &[&'f FileAnalysis],
    elsewhere: &dyn Fn(&str, usize) -> bool,
) -> BTreeSet<Candidate<'f>> {
    let mut found = BTreeSet::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        let versions = [BASE, y, x, MERGED];
        // Whether every version defines the name once, as anything.
        let once = |name: &str| {
            versions.iter().all(|&v| {
                let all = files.iter().map(|f| count(&f.defs[v], name));
                all.sum::<usize>() == 1
            })
        };
        // How often the name is defined as a `kind`, in each version.
        let totals = |kind: EntityKind, name: &str| {
            versions.map(|v| {
                let has = files.iter().filter(|f| count(&f.defs[v], name) > 0);
                has.flat_map(|f| definitions(f, v))
                    .filter(|d| *d == (kind, name))
                    .count()
            })
        };
        let came = |kind, name: &str| totals(kind, name) == [0, 0, 1, 1];
        // The names that the files `x` changed declare with `keyword`.
        let changed = |v: usize, keyword: &'static str| {
            let files = files.iter().filter(|f| f.src[x] != f.src[BASE]);
            files
                .flat_map(move |f| keywords(f, v))
                .filter(move |(_, k)| *k == keyword)
                .map(|(name, _)| name)
        };
        let were_vars: HashSet<&str> = changed(BASE, "var").collect();
        let to_const: HashSet<&str> = changed(x, "const")
            .filter(|name| were_vars.contains(name))
            .collect();
        let declared = |v: usize, keyword: &str, name: &str| {
            let mut all = files.iter().flat_map(|f| keywords(f, v));
            all.any(|d| d == (name, keyword))
        };
        for f in files.iter().filter(|f| f.src[x] != f.src[BASE]) {
            for (kind, full) in definitions(f, x) {
                let c = match kind {
                    EntityKind::Method => {
                        let Some((ty, name)) = full.split_once('.') else {
                            continue;
                        };
                        let had_field = |v: usize| files.iter().any(|f| type_has(f, v, ty, name));
                        if !once(ty) || !had_field(BASE) || !had_field(y) || !came(kind, full) {
                            continue;
                        }
                        let ty = Some(ty);
                        Candidate {
                            name,
                            side,
                            ty,
                            constant: false,
                        }
                    }
                    EntityKind::Function => {
                        if !once(full)
                            || !came(kind, full)
                            || totals(EntityKind::Constant, full) != [1, 1, 0, 0]
                        {
                            continue;
                        }
                        Candidate {
                            name: full,
                            side,
                            ty: None,
                            constant: false,
                        }
                    }
                    EntityKind::Constant => {
                        if !to_const.contains(full)
                            || !once(full)
                            || totals(kind, full) != [1; 4]
                            || !declared(y, "var", full)
                            || !declared(MERGED, "const", full)
                        {
                            continue;
                        }
                        Candidate {
                            name: full,
                            side,
                            ty: None,
                            constant: true,
                        }
                    }
                    _ => continue,
                };
                let used = || {
                    files.iter().any(|f| {
                        f.src[y] != f.src[BASE]
                            && mentions(f.src[y], c.name)
                            && mentions(f.src[MERGED], c.name)
                    }) || elsewhere(c.name, y)
                };
                if !SKIPPED.split(' ').any(|s| s == c.name) && used() {
                    found.insert(c);
                }
            }
        }
    }
    found
}

/// Whether the text of the type `ty`, or of a member split from it, has
/// `name` in version `v`.
fn type_has(f: &FileAnalysis, v: usize, ty: &str, name: &str) -> bool {
    count(&f.defs[v], ty) > 0
        && f.entities[v].iter().any(|e| {
            e.kind == EntityKind::Type
                && strip_dup_suffix(&e.name)
                    .strip_prefix(ty)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
                && f.src[v]
                    .get(e.span.clone())
                    .is_some_and(|text| mentions(text, name))
        })
}

/// The variables and constants of version `v`, each with the keyword `var` or
/// `const` that seems to declare it. Judged by the text: a tree must confirm
/// it.
fn keywords<'f>(
    f: &'f FileAnalysis<'_>,
    v: usize,
) -> impl Iterator<Item = (&'f str, &'static str)> {
    let src: &'f str = f.src[v];
    let mut group = None;
    let all = f.entities[v].iter();
    all.filter(|e| e.kind == EntityKind::Constant)
        .filter_map(move |e| {
            let name = strip_dup_suffix(&e.name);
            match name {
                "var (" => group = Some("var"),
                "const (" => group = Some("const"),
                "var )" | "const )" => group = None,
                _ => {
                    let own = || src.get(e.span.clone())?.lines().find_map(keyword);
                    return Some((name, group.or_else(own)?));
                }
            }
            None
        })
}

/// The keyword `var` or `const` that `line` starts with.
fn keyword(line: &str) -> Option<&'static str> {
    ["var", "const"].into_iter().find(|k| {
        let rest = line.trim_start().strip_prefix(k);
        rest.is_some_and(|rest| rest.starts_with([' ', '\t', '(']))
    })
}

/// The definitions of version `v`, by kind and name.
fn definitions<'f>(
    f: &'f FileAnalysis<'_>,
    v: usize,
) -> impl Iterator<Item = (EntityKind, &'f str)> {
    f.entities[v]
        .iter()
        .map(|e| (e.kind, strip_dup_suffix(&e.name)))
}

/// The Go files of a directory, and what their versions say.
struct Package<'p, 'a> {
    files: &'p [&'p FileAnalysis<'a>],
    facts: &'p [Versions<'a>],
}

impl<'a> Package<'_, 'a> {
    /// What version `v` of file `i` says, if it is in package `package`.
    fn at(&self, i: usize, v: usize, package: &str) -> Option<&Facts<'a>> {
        let facts = self.facts.get(i)?[v].as_deref()?;
        (facts.package == package).then_some(facts)
    }

    /// The facts of the file that defines the entity in version `v`. `None`
    /// if some builds leave it out.
    fn defined(&self, v: usize, kind: EntityKind, name: &str) -> Option<&Facts<'a>> {
        let i = self.files.iter().position(|f| {
            count(&f.defs[v], name) > 0 && definitions(f, v).any(|d| d == (kind, name))
        })?;
        if constrained(self.files.get(i)?) {
            return None;
        }
        self.facts.get(i)?[v].as_deref()
    }

    /// Report the uses that `c` breaks, once per file.
    fn judge(
        &self,
        c: &Candidate,
        others: Option<&Others<'_, 'a>>,
        opaque: &[&str],
        out: &mut Vec<Finding>,
    ) -> Option<()> {
        let (x, y) = (c.side.version(), c.side.other().version());
        let name = c.name;
        let package = match c.ty {
            Some(ty) => self.field_to_method(ty, name, x, y)?,
            None if c.constant => self.var_to_const(name, x, y)?,
            None => self.var_to_func(name, x, y)?,
        };
        if opaque.iter().any(|t| in_package(t, package)) {
            return None;
        }
        let uses = |f: &Facts<'a>| match c.ty {
            Some(ty) => f.field_uses(name, ty),
            None => f.var_uses(name, c.constant),
        };
        for i in 0..self.files.len() {
            // Broken before the merge.
            if let Some(f) = self.at(i, x, package) {
                if !uses(f)?.is_empty() {
                    return None;
                }
            }
        }
        for (i, f) in self.files.iter().enumerate() {
            let (Some(merged), Some(user)) = (self.at(i, MERGED, package), self.at(i, y, package))
            else {
                continue;
            };
            let base = match self.facts.get(i)?[BASE].as_deref() {
                Some(base) => uses(base),
                None => Some(Vec::new()),
            };
            let (Some(merged), Some(user), Some(base)) = (uses(merged), uses(user), base) else {
                continue;
            };
            report(c, f, [&base, &user, &merged], out);
        }
        self.judge_others(c, package, others?, opaque, out)
    }

    /// Report the uses that `c` breaks in files that import the package, once
    /// per file. `package` is its name.
    fn judge_others(
        &self,
        c: &Candidate,
        package: &'a str,
        others: &Others<'_, 'a>,
        opaque: &[&str],
        out: &mut Vec<Finding>,
    ) -> Option<()> {
        let name = c.name;
        if !exported(name) || !c.ty.map_or(true, exported) {
            return None;
        }
        let method = c.ty.map(|ty| format!("{ty}.{name}"));
        let involved = [Some(name), c.ty, method.as_deref()];
        for (f, facts) in self.files.iter().zip(self.facts) {
            let unclear = if f.path.is_some_and(|p| p.ends_with("_test.go")) {
                // Other packages don't see what it declares.
                let mut names = involved.iter().flatten();
                names.any(|n| f.defs.iter().any(|defs| count(defs, n) > 0))
            } else {
                facts.iter().flatten().any(|f| f.package != package)
            };
            if unclear || constrained(f) {
                return None;
            }
        }
        let path = others.path;
        let may_use = |text: &str| text.contains(path) && mentions(text, name);
        if opaque.iter().any(|t| may_use(t)) {
            return None;
        }
        let mut users = Vec::new();
        for (i, f) in others.files.iter().enumerate() {
            let dir = go_dir(f.path?);
            if !f.src.iter().any(|t| may_use(t))
                || sure_import(dir, others.modules).map_or(true, |(at, _)| at != others.module)
            {
                continue;
            }
            // `None` if the file can't be read: it may have been broken before.
            let facts = self.facts_of(f).or_else(|| others.read(i))?;
            let uses = [BASE, OURS, THEIRS, MERGED].map(|v| match facts[v].as_deref() {
                // The package itself, which `judge` looks at.
                Some(facts) if dir == others.dir && facts.package == package => Vec::new(),
                Some(facts) => facts.foreign_uses(c, path, package),
                None => Vec::new(),
            });
            // Broken before the merge.
            if !uses[c.side.version()].is_empty() {
                return None;
            }
            // Without cgo, the build leaves the file out.
            let cgo = |facts: &Rc<Facts>| facts.imported.iter().any(|(_, path)| *path == "C");
            if !facts.iter().flatten().any(cgo) {
                users.push((f, uses));
            }
        }
        let y = c.side.other().version();
        for (f, uses) in &users {
            report(c, f, [&uses[BASE], &uses[y], &uses[MERGED]], out);
        }
        Some(())
    }

    /// The facts of `f`, if it is one of the directory's files.
    fn facts_of(&self, f: &FileAnalysis<'a>) -> Option<&Versions<'a>> {
        let i = self.files.iter().position(|own| std::ptr::eq(*own, f))?;
        self.facts.get(i)
    }

    /// The package in which side `x` surely turned the field `name` of the
    /// struct `ty` into a method.
    fn field_to_method(&self, ty: &str, name: &str, x: usize, y: usize) -> Option<&'a str> {
        let method = format!("{ty}.{name}");
        let package = self.defined(x, EntityKind::Method, &method)?.package;
        let merged = self.defined(MERGED, EntityKind::Method, &method)?;
        let known = merged.package == package
            && [(BASE, true), (y, true), (x, false), (MERGED, false)]
                .into_iter()
                .all(|(v, field)| self.has_field(ty, name, v, package) == Some(field));
        known.then_some(package)
    }

    /// The package in which side `x` surely turned the variable `name` into a
    /// function.
    fn var_to_func(&self, name: &str, x: usize, y: usize) -> Option<&'a str> {
        let package = self.defined(x, EntityKind::Function, name)?.package;
        for v in [BASE, y] {
            let facts = self.defined(v, EntityKind::Constant, name)?;
            if facts.package != package || !facts.vars.contains(name) {
                return None;
            }
        }
        for v in [x, MERGED] {
            let facts = self.defined(v, EntityKind::Function, name)?;
            if facts.package != package || facts.generic.contains(name) {
                return None;
            }
        }
        let declared_again = (0..self.files.len())
            .filter_map(|i| self.at(i, MERGED, package)?.uses.bindings.get(name))
            .flatten()
            .any(|b| b.range.start == 0);
        (!declared_again).then_some(package)
    }

    /// The package in which side `x` surely turned the variable `name` into a
    /// constant.
    fn var_to_const(&self, name: &str, x: usize, y: usize) -> Option<&'a str> {
        let package = self.defined(x, EntityKind::Constant, name)?.package;
        for (v, constant) in [(BASE, false), (y, false), (x, true), (MERGED, true)] {
            let facts = self.defined(v, EntityKind::Constant, name)?;
            if facts.package != package
                || facts.consts.contains(name) != constant
                || facts.vars.contains(name) == constant
            {
                return None;
            }
        }
        // The constant itself, and no other declaration of the name.
        let declared = (0..self.files.len())
            .filter_map(|i| self.at(i, MERGED, package)?.uses.bindings.get(name))
            .flatten()
            .filter(|b| b.range.start == 0)
            .count();
        (declared == 1).then_some(package)
    }

    /// Whether the struct `ty` has a field `name` in version `v`. `None`
    /// unless the package declares `ty` once, for every build, as a struct.
    fn has_field(&self, ty: &str, name: &str, v: usize, package: &str) -> Option<bool> {
        let mut decls = self.files.iter().enumerate().flat_map(|(i, f)| {
            let facts = self.at(i, v, package);
            let decls = facts.and_then(|facts| facts.types.get(ty));
            decls.into_iter().flatten().map(move |d| (f, d))
        });
        match (decls.next(), decls.next()) {
            (Some((f, Some(fields))), None) if !constrained(f) => Some(fields.contains(&name)),
            _ => None,
        }
    }
}

/// What is needed to find a package's uses through an import.
struct Others<'o, 'a> {
    /// Every Go file of the merge.
    files: &'o [&'o FileAnalysis<'a>],
    /// What each of `files` says, once read; `None` inside if it can't be.
    facts: Vec<OnceCell<Option<Versions<'a>>>>,
    /// The names to read the files for.
    names: &'o BTreeSet<&'o str>,
    modules: &'o GoModules<'o>,
    /// The package's directory, that of its module, and its import path.
    dir: &'o str,
    module: &'o str,
    path: &'o str,
}

impl<'a> Others<'_, 'a> {
    /// The facts of file `i`. `None` if a version can't be read.
    fn read(&self, i: usize) -> Option<&Versions<'a>> {
        let f = self.files.get(i)?;
        let facts = self.facts.get(i)?.get_or_init(|| {
            let readable = (0..4).all(|v| f.tree_ok(v));
            readable.then(|| read(f, self.names)).flatten()
        });
        facts.as_ref()
    }
}

/// Report the first use in `f` that the side which didn't make the change `c`
/// added, given the uses in base, on that side and in the merge.
fn report(
    c: &Candidate,
    f: &FileAnalysis,
    [base, user, merged]: [&[Found]; 3],
    out: &mut Vec<Finding>,
) {
    let name = c.name;
    // Lines differ between versions.
    let times = |all: &[Found], text: &str| all.iter().filter(|(t, _)| t == text).count();
    let added = merged
        .iter()
        .find(|(text, _)| times(user, text) > times(base, text));
    let Some((text, line)) = added.filter(|_| user.len() > base.len() && !constrained(f)) else {
        return;
    };
    let reported = out.iter().any(|o| {
        o.kind != FindingKind::BothEdited && o.path.as_deref() == f.path && o.symbol == name
    });
    if reported {
        return;
    }
    let (shape, using) = (c.side.name(), c.side.other().name());
    let message = if c.constant {
        format!(
            "{shape} made the variable `{name}` a constant, but {using} assigns to it: \
             `{text}` (line {line})"
        )
    } else {
        let (old, new) = match c.ty {
            Some(_) => ("field", "method"),
            None => ("variable", "function"),
        };
        format!(
            "{shape} made the {old} `{name}` a {new}, but {using} reads it without a call: \
             `{text}`"
        )
    };
    out.push(Finding {
        path: f.path.map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: name.to_string(),
        side: Some(c.side),
        message,
    });
}

/// Whether other packages see the name.
fn exported(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
}

/// The directory of the module that holds `dir` and the import path of the
/// package in `dir`, if they are known and the same in every version.
fn sure_import<'m>(dir: &str, modules: &GoModules<'m>) -> Option<(&'m str, String)> {
    if skipped_dir(dir) {
        return None;
    }
    let base = import_path(dir, &modules[BASE])?;
    let same = |v: usize| import_path(dir, &modules[v]).as_ref() == Some(&base);
    [OURS, THEIRS, MERGED].into_iter().all(same).then_some(base)
}

/// The same for one version, whose modules (directory, module path) are
/// `modules`: the innermost that holds `dir` decides.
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

/// Whether a line of `text` starts with the clause `package <name>`.
fn in_package(text: &str, name: &str) -> bool {
    text.lines().any(|l| {
        l.trim_start()
            .strip_prefix("package")
            .is_some_and(|rest| rest.starts_with([' ', '\t']) && mentions(rest, name))
    })
}

/// Whether `./...` leaves the directory out, or it holds others' code.
fn skipped_dir(dir: &str) -> bool {
    dir.split('/')
        .any(|d| matches!(d, "testdata" | "vendor") || d.starts_with(['_', '.']))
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

// ----------------------------------------------------------------- Files

/// The facts of a file's four versions; `None` for one whose text has none of
/// the wanted names.
type Versions<'a> = [Option<Rc<Facts<'a>>>; 4];

/// `None` if a version can't be read. Equal versions are read once.
fn read<'a>(f: &FileAnalysis<'a>, names: &BTreeSet<&str>) -> Option<Versions<'a>> {
    let mut out: Versions = Default::default();
    for v in [BASE, OURS, THEIRS, MERGED] {
        let src = f.src[v];
        out[v] = if let Some(same) = (0..v).find(|&w| f.src[w] == src) {
            out[same].clone()
        } else if names.iter().any(|n| mentions(src, n)) {
            Some(Rc::new(Facts::read(f, v, names)?))
        } else {
            None
        };
    }
    Some(out)
}

/// The text of a use, on one line, and its line in the file.
type Found = (String, usize);

/// A use of `name`, or of `on.name` for a plain identifier `on`, where no
/// method or function value can be, or an assignment to it.
struct Use<'a> {
    on: Option<&'a str>,
    name: &'a str,
    at: usize,
    /// The expression or statement around it: `c.Timeout + 1`.
    text: &'a str,
    /// Where `text` starts, from 1.
    line: usize,
    /// Whether `text` assigns to it.
    assigned: bool,
}

/// A written type: the package before its name, if any, and the name.
type TypeName<'a> = (Option<&'a str>, &'a str);

/// What one version of a file says, apart from any tree.
struct Facts<'a> {
    package: &'a str,
    /// What the file binds, and where.
    uses: GoUses<'a>,
    /// The type `T` or `p.T` of the bindings in `uses` that are written as
    /// that or a pointer to it, by name and start of the range.
    typed: HashMap<(&'a str, usize), TypeName<'a>>,
    /// The uses of the wanted names as a plain value, and the assignments to
    /// them.
    values: Vec<Use<'a>>,
    /// The package-level variables.
    vars: HashSet<&'a str>,
    /// The package-level constants.
    consts: HashSet<&'a str>,
    /// The functions with type parameters.
    generic: HashSet<&'a str>,
    /// The package-level types: their field names, or `None` for one that is
    /// no plain struct.
    types: HashMap<&'a str, Vec<Option<Vec<&'a str>>>>,
    type_identifiers: HashSet<&'a str>,
    type_parameters: HashSet<&'a str>,
    /// The type arguments of the methods' receivers, which bind names too:
    /// `[K, V]` of `func (m *Map[K, V])`.
    receiver_arguments: Vec<&'a str>,
    dot_import: bool,
    /// The imports: the name written before the path, if any, and the path.
    imported: Vec<(Option<&'a str>, &'a str)>,
}

impl<'a> Facts<'a> {
    /// `None` if the version can't be read.
    fn read(f: &FileAnalysis<'a>, v: usize, names: &BTreeSet<&str>) -> Option<Self> {
        let src = f.src[v];
        let tree = f.tree(v)?;
        let text = |n: Node| src.get(n.byte_range());
        let root = children(tree.root_node());
        let clause = root.iter().find(|n| n.kind() == "package_clause")?;
        let mut facts = Self {
            package: text(*children(*clause).first()?)?,
            uses: GoUses::new(&tree, src, ""),
            typed: HashMap::new(),
            values: Vec::new(),
            vars: HashSet::new(),
            consts: HashSet::new(),
            generic: HashSet::new(),
            types: HashMap::new(),
            type_identifiers: HashSet::new(),
            type_parameters: HashSet::new(),
            receiver_arguments: Vec::new(),
            dot_import: false,
            imported: Vec::new(),
        };
        for decl in root {
            match decl.kind() {
                "type_declaration" => {
                    for spec in children(decl) {
                        if let Some(name) = node_field(spec, "name", src) {
                            let all = facts.types.entry(name).or_default();
                            all.push(field_names(spec, src));
                        }
                    }
                }
                "var_declaration" | "const_declaration" => {
                    let into = match decl.kind() {
                        "var_declaration" => &mut facts.vars,
                        _ => &mut facts.consts,
                    };
                    let specs = children(decl).into_iter().flat_map(|n| match n.kind() {
                        "var_spec_list" => children(n),
                        _ => vec![n],
                    });
                    for spec in specs {
                        let mut c = spec.walk();
                        let names = spec.children_by_field_name("name", &mut c);
                        into.extend(names.filter_map(text));
                    }
                }
                "function_declaration" if decl.child_by_field_name("type_parameters").is_some() => {
                    facts.generic.extend(node_field(decl, "name", src));
                }
                _ => {}
            }
        }
        walk(&tree, |node| match node.kind() {
            "binary_expression" | "index_expression" | "slice_expression" => {
                let uses = value_operands(node, src)
                    .into_iter()
                    .flatten()
                    .filter_map(|operand| value_use(operand, node, false, src));
                facts.values.extend(uses.filter(|u| names.contains(u.name)));
            }
            "assignment_statement" | "inc_statement" | "dec_statement" => {
                // `++` and `--` have the target as their only child.
                let targets = match node.kind() {
                    "assignment_statement" => node.child_by_field_name("left"),
                    _ => Some(node),
                };
                let targets = targets.map(children).unwrap_or_default();
                let uses = targets
                    .into_iter()
                    .filter_map(|target| value_use(unwrapped(target)?, node, true, src));
                facts.values.extend(uses.filter(|u| names.contains(u.name)));
            }
            "function_declaration" | "method_declaration" | "func_literal" => {
                let receiver = node.child_by_field_name("receiver");
                if let Some((_, args)) = receiver.and_then(text).and_then(|t| t.split_once('[')) {
                    facts.receiver_arguments.push(args);
                }
                let Some(body) = node.child_by_field_name("body") else {
                    return;
                };
                for list in ["receiver", "parameters", "result"] {
                    let list = node.child_by_field_name(list);
                    for p in list.map(children).unwrap_or_default() {
                        if p.kind() == "parameter_declaration" {
                            facts.type_names(p, body.start_byte(), src);
                        }
                    }
                }
            }
            "var_spec" => facts.type_names(node, node.end_byte(), src),
            "short_var_declaration" => {
                if let Some((name, ty)) = typed_value(node, src) {
                    // `new(p.x)` of a local `p` names no type.
                    if !ty.0.is_some_and(|p| facts.hides(p, node.start_byte())) {
                        facts.typed.insert((name, node.end_byte()), ty);
                    }
                }
            }
            "type_identifier" => facts.type_identifiers.extend(text(node)),
            "type_parameter_declaration" => {
                let mut c = node.walk();
                let names = node.children_by_field_name("name", &mut c);
                facts.type_parameters.extend(names.filter_map(text));
            }
            "import_spec" => {
                let name = node.child_by_field_name("name");
                facts.dot_import |= name.is_some_and(|n| n.kind() == "dot");
                if let Some(path) = node_field(node, "path", src) {
                    let path = path.trim_matches(['"', '`']);
                    facts.imported.push((name.and_then(text), path));
                }
            }
            _ => {}
        });
        Some(facts)
    }

    /// Note the written type of the names of a parameter or `var` spec, bound
    /// from `start`.
    fn type_names(&mut self, node: Node, start: usize, src: &'a str) {
        let Some(ty) = node
            .child_by_field_name("type")
            .and_then(|t| type_name(t, src))
        else {
            return;
        };
        let mut c = node.walk();
        for name in node.children_by_field_name("name", &mut c) {
            if let Some(name) = src.get(name.byte_range()) {
                self.typed.insert((name, start), ty);
            }
        }
    }

    /// The uses of the package's variable `name`: the assignments to it if
    /// `assigned`, else the others. `None` if the file may give the name to
    /// something else.
    fn var_uses(&self, name: &str, assigned: bool) -> Option<Vec<Found>> {
        if self.dot_import
            || self.uses.imports.contains_key(name)
            || self.type_identifiers.contains(name)
            || self.binds_type(name)
        {
            return None;
        }
        // The variable itself is bound from 0.
        let bound = self.uses.bindings.get(name).map_or(&[][..], Vec::as_slice);
        let local = |at: usize| {
            bound
                .iter()
                .any(|b| b.range.start != 0 && b.range.contains(&at))
        };
        Some(
            self.texts(|u| {
                u.assigned == assigned && u.on.is_none() && u.name == name && !local(u.at)
            }),
        )
    }

    /// The uses of the field `name` of variables of the package's type `ty`.
    /// `None` if the file gives `ty` to something else.
    fn field_uses(&self, name: &str, ty: &str) -> Option<Vec<Found>> {
        let bound = self.uses.bindings.get(ty);
        if bound.is_some_and(|all| all.iter().any(|b| b.range.start != 0))
            || self.uses.imports.contains_key(ty)
            || self.binds_type(ty)
        {
            return None;
        }
        Some(self.texts(|u| !u.assigned && u.name == name && self.type_of(u) == Some((None, ty))))
    }

    /// The uses that `c` breaks through an import of exactly `path`, the
    /// package named `package`.
    fn foreign_uses(&self, c: &Candidate, path: &str, package: &str) -> Vec<Found> {
        let imports = self.imported.iter().filter(|(_, p)| *p == path);
        let locals: Vec<&str> = imports
            .map(|(alias, _)| alias.unwrap_or(package))
            .filter(|local| !matches!(*local, "." | "_"))
            .collect();
        if locals.is_empty() {
            return Vec::new();
        }
        self.texts(|u| {
            u.name == c.name
                && u.assigned == c.constant
                && match c.ty {
                    Some(ty) => matches!(
                        self.type_of(u),
                        Some((Some(p), t)) if t == ty && locals.contains(&p)
                    ),
                    None => {
                        u.on.is_some_and(|p| locals.contains(&p) && !self.hides(p, u.at))
                    }
                }
        })
    }

    /// Whether something other than an import has the name at `at`.
    fn hides(&self, name: &str, at: usize) -> bool {
        let bound = self.uses.bindings.get(name);
        bound.is_some_and(|all| all.iter().any(|b| b.range.contains(&at)))
    }

    /// Whether a type parameter of the file has the name.
    fn binds_type(&self, name: &str) -> bool {
        let mut arguments = self.receiver_arguments.iter();
        self.type_parameters.contains(name) || arguments.any(|args| mentions(args, name))
    }

    /// The type of the variable that `u` reads a field of, if it is written.
    fn type_of(&self, u: &Use<'a>) -> Option<TypeName<'a>> {
        let on = u.on?;
        let start = self
            .uses
            .bindings
            .get(on)?
            .iter()
            .filter(|b| b.range.contains(&u.at))
            .map(|b| b.range.start)
            .max()?;
        self.typed.get(&(on, start)).copied()
    }

    /// The uses that `keep` picks.
    fn texts(&self, keep: impl Fn(&Use<'a>) -> bool) -> Vec<Found> {
        self.values
            .iter()
            .filter(|u| keep(u))
            .map(|u| {
                let words: Vec<&str> = u.text.split_whitespace().collect();
                (words.join(" "), u.line)
            })
            .collect()
    }
}

/// The operands of a binary, index or slice expression that can't be a method
/// or function value, without parentheses.
fn value_operands<'t>(node: Node<'t>, src: &str) -> [Option<Node<'t>>; 2] {
    let operand = |field: &str| node.child_by_field_name(field).and_then(unwrapped);
    if node.kind() != "binary_expression" {
        return [operand("operand"), None];
    }
    let sides = [operand("left"), operand("right")];
    let is_nil = |n: &Option<Node>| n.is_some_and(|n| src.get(n.byte_range()) == Some("nil"));
    match node_field(node, "operator", src) {
        Some(
            "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" | "&^" | "<<" | ">>" | "<" | "<=" | ">"
            | ">=",
        ) => sides,
        // A function can be compared to `nil`.
        Some("==" | "!=") if !sides.iter().any(is_nil) => sides,
        _ => [None, None],
    }
}

/// The expression inside any parentheses.
fn unwrapped(mut node: Node) -> Option<Node> {
    while node.kind() == "parenthesized_expression" {
        node = *children(node).first()?;
    }
    Some(node)
}

/// The use that `operand` of the expression or statement `around` is, if it is
/// a plain name or a member of one. `around` assigns to it if `assigned`.
fn value_use<'a>(operand: Node, around: Node, assigned: bool, src: &'a str) -> Option<Use<'a>> {
    let (on, name) = match operand.kind() {
        "identifier" => (None, src.get(operand.byte_range())?),
        "selector_expression" => {
            let on = operand.child_by_field_name("operand")?;
            if on.kind() != "identifier" {
                return None;
            }
            let name = node_field(operand, "field", src)?;
            (Some(src.get(on.byte_range())?), name)
        }
        _ => return None,
    };
    Some(Use {
        on,
        name,
        at: operand.start_byte(),
        text: src.get(around.byte_range())?,
        line: around.start_position().row + 1,
        assigned,
    })
}

/// The type `T` or `p.T`, also of a pointer to it.
fn type_name<'a>(ty: Node, src: &'a str) -> Option<TypeName<'a>> {
    match ty.kind() {
        "pointer_type" => plain_type(*children(ty).first()?, src),
        _ => plain_type(ty, src),
    }
}

/// The type `T` or `p.T`.
fn plain_type<'a>(ty: Node, src: &'a str) -> Option<TypeName<'a>> {
    match ty.kind() {
        "type_identifier" => Some((None, src.get(ty.byte_range())?)),
        "qualified_type" => Some((
            Some(node_field(ty, "package", src)?),
            node_field(ty, "name", src)?,
        )),
        _ => None,
    }
}

/// The name and type `T` of `v := T{..}`, `v := &T{..}` or `v := new(T)`.
fn typed_value<'a>(node: Node, src: &'a str) -> Option<(&'a str, TypeName<'a>)> {
    let only = |field: &str| match children(node.child_by_field_name(field)?).as_slice() {
        [one] => Some(*one),
        _ => None,
    };
    let (name, mut value) = (only("left")?, only("right")?);
    let name = src.get(name.byte_range())?;
    if value.kind() == "call_expression" {
        if node_field(value, "function", src) != Some("new") {
            return None;
        }
        let args = children(value.child_by_field_name("arguments")?);
        return Some((name, plain_type(*args.first()?, src)?));
    }
    if value.kind() == "unary_expression" && node_field(value, "operator", src) == Some("&") {
        value = value.child_by_field_name("operand")?;
    }
    if value.kind() != "composite_literal" {
        return None;
    }
    Some((name, plain_type(value.child_by_field_name("type")?, src)?))
}

/// The field names of a struct type, including embedded fields. A promoted
/// member can't be mistaken for one of these: the struct's own field or method
/// hides it. `None` for an alias, a generic type and anything that is no
/// struct.
fn field_names<'a>(spec: Node, src: &'a str) -> Option<Vec<&'a str>> {
    if spec.kind() != "type_spec" || spec.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let ty = spec.child_by_field_name("type")?;
    if ty.kind() != "struct_type" {
        return None;
    }
    children(ty)
        .into_iter()
        .flat_map(|list| go_struct_members(list, src))
        .map(|f| f.name)
        .collect()
}

/// The named children, without comments.
fn children(node: Node) -> Vec<Node> {
    let mut c = node.walk();
    node.named_children(&mut c)
        .filter(|n| n.kind() != "comment")
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[(&str, [&str; 4])], modules: &GoModules) -> (usize, bool) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .map(|&(path, [base, ours, theirs, merged])| {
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
        let peak = reparsed::peak_of(|| run(&files, &[], modules, &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_a_conversion() {
        const FIELD: &str = "package a\n\ntype C struct{ Timeout int }\n";
        const METHOD: &str =
            "package a\n\ntype C struct{ t int }\n\nfunc (c C) Timeout() int { return c.t }\n";
        const OTHER_METHOD: &str =
            "package a\n\ntype C struct{ Timeout int }\n\nfunc (c C) Wait() int { return 1 }\n";
        const FIELD_USE: &str = "package a\n\nfunc use(c C) int { return c.Timeout + 1 }\n";
        const VAR: &str = "package a\n\nvar Root = \"x\"\n";
        const EDITED: &str = "package a\n\nvar Root = \"y\"\n";
        const FUNC: &str = "package a\n\nfunc Root() string { return \"x\" }\n";
        const GONE: &str = "package a\n";
        const VAR_USE: &str = "package a\n\nfunc use() string { return Root + \"/b\" }\n";
        const NO_USE: &str = "package a\n\nfunc use() int { return 1 }\n";
        let ours = |base, ours| [base, ours, base, ours];
        let added = |text| ["", "", text, text];
        for (name, files, want) in [
            ("field", [ours(FIELD, METHOD), added(FIELD_USE)], (1, true)),
            ("variable", [ours(VAR, FUNC), added(VAR_USE)], (1, true)),
            ("an edit", [ours(VAR, EDITED), added(VAR_USE)], (0, false)),
            (
                "an unrelated method",
                [ours(FIELD, OTHER_METHOD), added(FIELD_USE)],
                (0, false),
            ),
            ("deleted", [ours(VAR, GONE), added(VAR_USE)], (0, false)),
            (
                "field without a use",
                [ours(FIELD, METHOD), added(NO_USE)],
                (0, false),
            ),
            (
                "variable without a use",
                [ours(VAR, FUNC), added(NO_USE)],
                (0, false),
            ),
        ] {
            let [def, user] = files;
            let files = [("a/a.go", def), ("a/b.go", user)];
            assert_eq!(cost(&files, &Default::default()), want, "{name}");
        }
        const IMPORTED: &str = "package b\n\nimport \"m/a\"\n\nvar X = a.Root + \"/b\"\n";
        const TYPED: &str =
            "package b\n\nimport \"m/a\"\n\nfunc f(c a.C) int { return c.Timeout + 1 }\n";
        let modules: GoModules = [(); 4].map(|()| vec![("", "m")]);
        for (name, def, user, modules, want) in [
            ("variable", ours(VAR, FUNC), IMPORTED, &modules, (1, true)),
            ("field", ours(FIELD, METHOD), TYPED, &modules, (1, true)),
            ("an edit", ours(VAR, EDITED), IMPORTED, &modules, (0, false)),
            (
                "an unrelated method",
                ours(FIELD, OTHER_METHOD),
                TYPED,
                &modules,
                (0, false),
            ),
            (
                "no go.mod",
                ours(VAR, FUNC),
                IMPORTED,
                &Default::default(),
                (0, false),
            ),
        ] {
            let files = [("a/a.go", def), ("b/b.go", added(user))];
            assert_eq!(cost(&files, modules), want, "imported: {name}");
        }
    }

    #[test]
    fn a_constant_reads_trees_only_after_its_keyword_changed() {
        const VAR: &str = "package a\n\nvar Max = 3\n";
        const CONST: &str = "package a\n\nconst Max = 3\n";
        const EDITED: &str = "package a\n\nconst Max = 4\n";
        const SET: &str = "package a\n\nfunc set() { Max = 4 }\n";
        const NO_USE: &str = "package a\n\nfunc set() {}\n";
        for (name, base, ours, user, want) in [
            ("converted", VAR, CONST, SET, (1, true)),
            ("a new value", CONST, EDITED, SET, (0, false)),
            ("without a use", VAR, CONST, NO_USE, (0, false)),
        ] {
            let files = [
                ("a/a.go", [base, ours, base, ours]),
                ("a/b.go", ["", "", user, user]),
            ];
            assert_eq!(cost(&files, &Default::default()), want, "{name}");
        }
    }
}
