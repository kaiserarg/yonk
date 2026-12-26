//! A Go comparison of two structs, or a struct as the key of a map, after the
//! other side made the struct impossible to compare: one side adds
//! `T []string` to `K`, and the other adds `x == y` or `map[a.K]bool`. Git
//! merges this cleanly, but the result does not compile.
//!
//! # What counts
//!
//! Slices, maps and functions can't be compared, nor can an array or a struct
//! that holds one. One side must add a field of such a type to `K`, exported or
//! not, embedded or not. The type is written in the struct, or leads there
//! through types that the package (a directory and a package name) declares in
//! the merge's files (`type Tags []string`). `K` must be known to be comparable
//! in base and on the other side, and known not to be on the side that adds
//! the field and in the merge.
//!
//! A use is one of these, added by the other side in a file of the package:
//!
//! - `==` or `!=`, not with `nil`, where an operand is a literal `K{..}` or a
//!   variable of the type `K` itself: a parameter, receiver, named result or
//!   local variable whose type is written where it is declared (`x K`,
//!   `x := K{..}`).
//! - The type `map[K]V`, anywhere.
//!
//! The side that added the field must have no such use left, or it was broken
//! before the merge.
//!
//! # Other packages
//!
//! Uses of an `a.K` count too. The file must import exactly the path that the
//! innermost `go.mod` in or above the package's directory gives it, and be in
//! the same module. `a` is the import's alias or the package's own name.
//!
//! Such uses are not reported at all if the package is `main` or an external
//! test package, a `_test.go` file declares the struct, or a file that may have
//! such a use can't be read. If the side that added the field still has one,
//! nothing is reported for the struct, in its own package either.
//!
//! # Missed on purpose
//!
//! - Operands of another form: `*p == *q`, the result of a call, a
//!   package-level variable, a field (`x.f == y.f`), and a local variable
//!   without a written type (`x := f()`, `var x = K{}`) or declared with
//!   others (`x, y := K{}, K{}`).
//! - The cases of a `switch`, `K` inside another key (`map[[2]K]bool`), as a
//!   type argument (`Set[K]`), through an alias, or as a field of a struct that
//!   is compared, and a `K` stored in an interface, which panics only at run
//!   time.
//! - A field that was there before and whose type changed, or the declaration
//!   of its type.
//! - Structs with a field whose type the merge's files don't show, such as one
//!   of another package (`time.Time`): they may never have been comparable.
//! - Generic structs, structs in a one-line `type (...)` group, and types that
//!   the package declares twice.
//! - Files with build constraints, packages with files that can't be read, and
//!   files that the merge did not change.
//! - From other packages: dot imports, files that use cgo, another module, and
//!   any import when no `go.mod` is known or it is unclear which one counts.
//!
//! # Cost
//!
//! A look at the text of the types in changed Go files. Trees are read only
//! when one side seems to have added such a field to a struct and the other
//! side added a line with `==`, `!=` or `map[` to a file that has the struct's
//! name, in the directory or with the package's import path; then only those of
//! the directory's files and of the files with the import path and the name,
//! each distinct version once. The `go.mod` files are read from the repository
//! at most once, after such a change to an exported struct.

use super::{
    count, fields::go_struct_members, go_dir, mentions, node_field, strip_dup_suffix, walk,
    FileAnalysis, Finding, FindingKind, GoUses, MergeSide, RepoFiles, BASE, MERGED, OURS, THEIRS,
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

/// How deep types are followed, by nesting and by name.
const DEPTH: usize = 8;

/// The most characters of code that a message quotes.
const QUOTED: usize = 80;

/// A struct that `side` seems to have made impossible to compare.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Candidate<'a> {
    ty: &'a str,
    side: MergeSide,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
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
    let known = OnceCell::new();
    let known = || known.get_or_init(|| modules(&all, opaque, repo)).as_slice();
    for (dir, files) in dirs {
        if skipped_dir(dir) {
            continue;
        }
        let import = OnceCell::new();
        let import = || import.get_or_init(|| import_path(dir, known())).as_ref();
        // Whether side `y` seems to have added a use of the package's `ty`.
        let used = |ty: &str, y: usize| {
            files.iter().any(|f| may_add_use(f, y, ty))
                || exported(ty)
                    && all.iter().any(|f| {
                        may_add_use(f, y, ty)
                            && import().is_some_and(|(_, path)| f.src[y].contains(path.as_str()))
                    })
        };
        let candidates = candidates(&files, &used);
        // A file that can't be read may declare anything.
        if candidates.is_empty() || !files.iter().all(|f| (0..4).all(|v| f.tree_ok(v))) {
            continue;
        }
        let facts: Option<Vec<Versions>> = files.iter().map(|f| read(f)).collect();
        let Some(facts) = facts else { continue };
        let package = Package {
            files: &files,
            facts: &facts,
        };
        // Only an exported struct needs the `go.mod` files.
        let visible = candidates.iter().any(|c| exported(c.ty));
        let others = visible.then(import).flatten().map(|(module, path)| Others {
            files: &all,
            facts: all.iter().map(|_| OnceCell::new()).collect(),
            modules: known(),
            dir,
            module,
            path,
        });
        for c in &candidates {
            for name in package.declaring(c.ty, c.side.version()) {
                // `None` means something is unclear: report nothing.
                let _ = package.judge(c, name, others.as_ref(), opaque, out);
            }
        }
    }
}

/// The structs of one directory to which a side seems to have added a field
/// that can't be compared, when `used` says that the other side, given by its
/// version, may have added a use. Reads no tree.
fn candidates<'f>(
    files: &[&'f FileAnalysis],
    used: &dyn Fn(&str, usize) -> bool,
) -> BTreeSet<Candidate<'f>> {
    let mut found = BTreeSet::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        let declared = |name: &str| files.iter().any(|f| count(&f.defs[x], name) > 0);
        let mut written: [BTreeMap<&str, Written>; 2] = Default::default();
        for f in files.iter().filter(|f| f.src[x] != f.src[BASE]) {
            for (all, v) in written.iter_mut().zip([BASE, x]) {
                written_fields(f, v, &declared, all);
            }
        }
        let [before, after] = &written;
        for (&ty, new) in after {
            let Some(old) = before.get(ty) else { continue };
            let added = new.fields.iter().any(|field| !old.fields.contains(field));
            if added && old.is_struct && new.is_struct && used(ty, y) {
                found.insert(Candidate { ty, side });
            }
        }
    }
    found
}

/// What the text of a type seems to declare.
#[derive(Default)]
struct Written {
    is_struct: bool,
    /// The fields that may not be comparable, with single spaces.
    fields: BTreeSet<String>,
}

/// Add what the text of the types in version `v` seems to declare, by name.
/// `declared` tells whether the directory declares a name.
fn written_fields<'f>(
    f: &'f FileAnalysis,
    v: usize,
    declared: &dyn Fn(&str) -> bool,
    out: &mut BTreeMap<&'f str, Written>,
) {
    for e in f.entities[v].iter().filter(|e| e.kind == EntityKind::Type) {
        // `K`, or `K.N` for a member split from it; not `K }` or `type (`.
        let full = strip_dup_suffix(&e.name);
        let ty = full.split('.').next().unwrap_or(full);
        if full.contains(' ') {
            continue;
        }
        let Some(text) = f.src[v].get(e.span.clone()) else {
            continue;
        };
        let written = out.entry(ty).or_default();
        for piece in text.split(['\n', ';', '{', '}']) {
            let end = ["//", "/*", "`", "\""]
                .iter()
                .filter_map(|m| piece.find(m))
                .min();
            let piece = end.and_then(|end| piece.get(..end)).unwrap_or(piece).trim();
            written.is_struct |= mentions(piece, "struct");
            let literal = ["[]", "map[", "func("].iter().any(|m| piece.contains(m));
            if literal || ends_in_name(piece, declared) {
                written.fields.insert(one_line(piece));
            }
        }
    }
}

/// Whether the text ends in a name that is `declared`, not of a pointer or of
/// another package: `T Tags`, `T [2]Tags` or `Tags`.
fn ends_in_name(piece: &str, declared: &dyn Fn(&str) -> bool) -> bool {
    let piece = piece.trim_end_matches([')', ' ', '\t']);
    let head = piece.trim_end_matches(|c: char| c.is_alphanumeric() || c == '_');
    let name = piece.strip_prefix(head).unwrap_or_default();
    !name.is_empty() && !head.ends_with(['*', '.']) && declared(name)
}

/// Whether version `y` of the file has the name `ty` and more of some line with
/// `==`, `!=` or `map[` than base.
fn may_add_use(f: &FileAnalysis, y: usize, ty: &str) -> bool {
    if f.src[y] == f.src[BASE] || !mentions(f.src[y], ty) {
        return false;
    }
    let lines = |v: usize| {
        let uses = |l: &&str| ["==", "!=", "map["].iter().any(|m| l.contains(m));
        f.src[v].lines().map(str::trim).filter(uses)
    };
    let mut known: HashMap<&str, usize> = HashMap::new();
    for line in lines(BASE) {
        *known.entry(line).or_default() += 1;
    }
    let mut added = lines(y).filter(|line| match known.get_mut(line) {
        Some(left) if *left > 0 => {
            *left -= 1;
            false
        }
        _ => true,
    });
    added.next().is_some()
}

/// The text with every run of white space as one space.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The text for a message, cut if it is long.
fn quoted(text: &str) -> String {
    match text.char_indices().nth(QUOTED) {
        Some((end, _)) => format!("{}...", text.get(..end).unwrap_or(text)),
        None => text.to_string(),
    }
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

    /// The names of the directory's packages that declare the type `ty` in
    /// version `v`.
    fn declaring(&self, ty: &str, v: usize) -> BTreeSet<&'a str> {
        let facts = self.facts.iter().filter_map(|all| all[v].as_deref());
        facts
            .filter(|f| f.types.contains_key(ty))
            .map(|f| f.package)
            .collect()
    }

    /// Report the uses that `c` breaks, in the package and through an import
    /// of it, once per file.
    fn judge(
        &self,
        c: &Candidate,
        package: &str,
        others: Option<&Others<'_, 'a>>,
        opaque: &[&str],
        out: &mut Vec<Finding>,
    ) -> Option<()> {
        let (x, y) = (c.side.version(), c.side.other().version());
        for (v, want) in [(BASE, true), (y, true), (x, false), (MERGED, false)] {
            let fields = self.fields(c.ty, v, package)?;
            if self.all_comparable(fields, v, package, DEPTH)? != want {
                return None;
            }
        }
        let field = self.added_field(c, package)?;
        if opaque.iter().any(|t| in_package(t, package)) {
            return None;
        }
        for i in 0..self.files.len() {
            // Broken before the merge.
            if let Some(f) = self.at(i, x, package) {
                if !f.own_uses(c.ty)?.is_empty() {
                    return None;
                }
            }
        }
        let importers = others.and_then(|o| self.importers(c, package, o, opaque));
        let importers = importers.unwrap_or_default();
        // Broken before the merge, too.
        if importers.iter().any(|(_, uses)| !uses[x].is_empty()) {
            return None;
        }
        for (i, f) in self.files.iter().enumerate() {
            let (Some(merged), Some(user)) = (self.at(i, MERGED, package), self.at(i, y, package))
            else {
                continue;
            };
            let base = match self.facts.get(i)?[BASE].as_deref() {
                Some(base) => base.own_uses(c.ty),
                None => Some(Vec::new()),
            };
            let (Some(merged), Some(user), Some(base)) =
                (merged.own_uses(c.ty), user.own_uses(c.ty), base)
            else {
                continue;
            };
            report(c, f, &field, [&base, &user, &merged], out);
        }
        for (f, uses) in &importers {
            // Without cgo, the build leaves the file out.
            if !uses_cgo(f) {
                report(c, f, &field, [&uses[BASE], &uses[y], &uses[MERGED]], out);
            }
        }
        Some(())
    }

    /// The first field, as written, that the side added and that can't be
    /// compared, there and in the merge.
    fn added_field(&self, c: &Candidate, package: &str) -> Option<String> {
        let (x, y) = (c.side.version(), c.side.other().version());
        let [base, user, merged] = [BASE, y, MERGED].map(|v| self.fields(c.ty, v, package));
        let (base, user, merged) = (base?, user?, merged?);
        let broken = |field: &Member, v: usize| {
            self.comparable(&field.shape, v, package, DEPTH) == Some(false)
        };
        let added = self.fields(c.ty, x, package)?.iter().find(|field| {
            let same = |other: &&Member| other.name == field.name;
            !base.iter().chain(user).any(|other| same(&other))
                && broken(field, x)
                && merged
                    .iter()
                    .filter(same)
                    .any(|other| broken(other, MERGED))
        })?;
        let ty = one_line(added.ty);
        Some(match added.embedded {
            true => ty,
            false => format!("{} {ty}", added.name),
        })
    }

    /// The files that may use the struct through an import of the package,
    /// which is named `package`, with the uses in each version. `None` if they
    /// are not all known, or no other package can use the struct.
    fn importers<'o>(
        &self,
        c: &Candidate,
        package: &str,
        others: &Others<'o, 'a>,
        opaque: &[&str],
    ) -> Option<Vec<Importer<'o, 'a>>> {
        // Other packages don't see what a `_test.go` file declares.
        let in_test = |(i, f): (usize, &&FileAnalysis)| {
            let declares = |v| {
                self.at(i, v, package)
                    .is_some_and(|facts| facts.types.contains_key(c.ty))
            };
            f.path.is_some_and(|p| p.ends_with("_test.go")) && (0..4).any(declares)
        };
        let path = others.path;
        let may_use = |text: &str| text.contains(path) && mentions(text, c.ty);
        if !exported(c.ty)
            || package == "main"
            || package.ends_with("_test")
            || self.files.iter().enumerate().any(in_test)
            || opaque.iter().any(|t| may_use(t))
        {
            return None;
        }
        let mut found = Vec::new();
        for (i, f) in others.files.iter().enumerate() {
            let dir = go_dir(f.path?);
            if !f.src.iter().any(|t| may_use(t))
                || skipped_dir(dir)
                || innermost(others.modules, dir).map(|(at, _)| at) != Some(others.module)
            {
                continue;
            }
            // `None` if the file can't be read: it may have been broken before.
            let facts = others.read(i)?;
            let uses = [BASE, OURS, THEIRS, MERGED].map(|v| match facts[v].as_deref() {
                // The package itself, which `judge` looks at.
                Some(facts) if dir == others.dir && facts.package == package => Vec::new(),
                Some(facts) => facts.foreign_uses(c.ty, path, package),
                None => Vec::new(),
            });
            found.push((*f, uses));
        }
        Some(found)
    }

    /// The fields of the struct `ty` in version `v`. `None` unless the package
    /// declares it once, for every build, as a struct of its own.
    fn fields(&self, ty: &str, v: usize, package: &str) -> Option<&[Member<'a>]> {
        match self.declared(ty, v, package) {
            Declared::Once(Decl {
                shape: Shape::Struct(fields),
                alias: false,
            }) => Some(fields),
            _ => None,
        }
    }

    /// Whether values of the type can be compared in version `v`. `None` if it
    /// is unclear, also after `depth` names.
    fn comparable(&self, shape: &Shape, v: usize, package: &str, depth: usize) -> Option<bool> {
        match shape {
            Shape::Never => Some(false),
            Shape::Always => Some(true),
            Shape::Unknown => None,
            Shape::Array(element) => self.comparable(element, v, package, depth),
            Shape::Struct(fields) => self.all_comparable(fields, v, package, depth),
            Shape::Named(name) => match self.declared(name, v, package) {
                Declared::Once(decl) => {
                    self.comparable(&decl.shape, v, package, depth.checked_sub(1)?)
                }
                Declared::Never => predeclared(name).then_some(true),
                Declared::Unclear => None,
            },
        }
    }

    /// Whether a struct of these fields can be compared: not if one of them
    /// can't be, whatever the others are.
    fn all_comparable(
        &self,
        fields: &[Member],
        v: usize,
        package: &str,
        depth: usize,
    ) -> Option<bool> {
        let mut all = Some(true);
        for field in fields {
            match self.comparable(&field.shape, v, package, depth) {
                Some(false) => return Some(false),
                Some(true) => {}
                None => all = None,
            }
        }
        all
    }

    /// What the package declares as the type `ty` in version `v`.
    fn declared(&self, ty: &str, v: usize, package: &str) -> Declared<'_, 'a> {
        let mut decls = self.files.iter().enumerate().flat_map(|(i, f)| {
            let facts = self.at(i, v, package);
            let decls = facts.and_then(|facts| facts.types.get(ty));
            decls.into_iter().flatten().map(move |d| (f, d))
        });
        match (decls.next(), decls.next()) {
            (None, _) => Declared::Never,
            (Some((f, decl)), None) if !constrained(f) => Declared::Once(decl),
            _ => Declared::Unclear,
        }
    }
}

/// How the merge's files of a package declare a type.
enum Declared<'p, 'a> {
    Never,
    /// Once, for every build.
    Once(&'p Decl<'a>),
    Unclear,
}

/// Whether Go declares the name itself, as a type that can be compared.
fn predeclared(name: &str) -> bool {
    matches!(
        name,
        "int"
            | "int8"
            | "int16"
            | "int32"
            | "int64"
            | "uint"
            | "uint8"
            | "uint16"
            | "uint32"
            | "uint64"
            | "uintptr"
            | "byte"
            | "rune"
            | "float32"
            | "float64"
            | "complex64"
            | "complex128"
            | "string"
            | "bool"
            | "error"
            | "any"
    )
}

/// A file that may use a struct through an import, and its uses per version.
type Importer<'o, 'a> = (&'o FileAnalysis<'a>, [Vec<String>; 4]);

/// What is needed to find a package's uses through an import.
struct Others<'o, 'a> {
    /// Every Go file of the merge.
    files: &'o [&'o FileAnalysis<'a>],
    /// What each of `files` says, once read; `None` inside if it can't be.
    facts: Vec<OnceCell<Option<Versions<'a>>>>,
    modules: &'o [Module],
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
            readable.then(|| read(f)).flatten()
        });
        facts.as_ref()
    }
}

/// Report the first use in `f` that the side which didn't add `field` added,
/// given the uses in base, on that side and in the merge.
fn report(
    c: &Candidate,
    f: &FileAnalysis,
    field: &str,
    [base, user, merged]: [&[String]; 3],
    out: &mut Vec<Finding>,
) {
    let Candidate { ty, side } = *c;
    let times = |all: &[String], text: &String| all.iter().filter(|u| *u == text).count();
    let added = merged
        .iter()
        .find(|text| times(user, text) > times(base, text));
    let Some(text) = added.filter(|_| user.len() > base.len() && !constrained(f)) else {
        return;
    };
    let reported = out.iter().any(|o| {
        o.kind != FindingKind::BothEdited && o.path.as_deref() == f.path && o.symbol == ty
    });
    if reported {
        return;
    }
    out.push(Finding {
        path: f.path.map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: ty.to_string(),
        side: Some(side),
        message: format!(
            "{} added the field `{}` to `{ty}`, which can't be compared any more, \
             but {} adds `{}`",
            side.name(),
            quoted(field),
            side.other().name(),
            quoted(text),
        ),
    });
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

/// Whether the file imports `"C"` in any version.
fn uses_cgo(f: &FileAnalysis) -> bool {
    f.src.iter().flat_map(|s| s.lines()).any(|l| {
        let l = l.trim_start();
        let spec = l.strip_prefix("import").unwrap_or(l);
        spec.trim_start_matches([' ', '\t', '('])
            .starts_with("\"C\"")
    })
}

/// Whether other packages see the name.
fn exported(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
}

// --------------------------------------------------------------- Modules

/// The directory of a `go.mod`, and the module's path.
type Module = (String, String);

/// The modules in or above the directories of `files`. Empty if there is none,
/// or it is unclear which there are.
fn modules(files: &[&FileAnalysis], opaque: &[&str], repo: Option<&dyn RepoFiles>) -> Vec<Module> {
    let mut dirs: BTreeSet<&str> = BTreeSet::new();
    for mut at in files.iter().filter_map(|f| Some(go_dir(f.path?))) {
        while dirs.insert(at) && !at.is_empty() {
            at = go_dir(at);
        }
    }
    let paths: Vec<String> = dirs
        .iter()
        .map(|d| match *d {
            "" => "go.mod".to_string(),
            d => format!("{d}/go.mod"),
        })
        .collect();
    let read = repo.map(|r| r.read(&paths)).unwrap_or_default();
    let mut known = Vec::new();
    for (dir, text) in dirs.iter().zip(read) {
        let Some(text) = text else { continue };
        let Some(module) = module_line(&text) else {
            return Vec::new();
        };
        known.push((dir.to_string(), module.to_string()));
    }
    // A changed `go.mod` is only here, without its path. At the root it is the
    // common one; elsewhere no import path fits it.
    let changed: Vec<&str> = opaque.iter().filter_map(|t| module_line(t)).collect();
    match (known.is_empty(), changed.as_slice()) {
        (_, []) => known,
        (true, [module]) => vec![(String::new(), module.to_string())],
        _ => Vec::new(),
    }
}

/// The directory of the module that holds `dir`, and the import path of the
/// package in `dir`.
fn import_path<'m>(dir: &str, modules: &'m [Module]) -> Option<(&'m str, String)> {
    let (at, module) = innermost(modules, dir)?;
    let path = match below(dir, at)? {
        "" => module.to_string(),
        rest => format!("{module}/{rest}"),
    };
    Some((at, path))
}

/// `dir` relative to the directory `at`, if it is that or below it.
fn below<'d>(dir: &'d str, at: &str) -> Option<&'d str> {
    match at {
        "" => Some(dir),
        _ if dir == at => Some(""),
        _ => dir.strip_prefix(at)?.strip_prefix('/'),
    }
}

/// The module that holds `dir`: its directory and path.
fn innermost<'m>(modules: &'m [Module], dir: &str) -> Option<(&'m str, &'m str)> {
    modules
        .iter()
        .filter(|(at, _)| below(dir, at).is_some())
        .max_by_key(|(at, _)| at.len())
        .map(|(at, module)| (at.as_str(), module.as_str()))
}

/// The path in the `module` line of a `go.mod`, which must be the first line
/// that is not a comment.
fn module_line(text: &str) -> Option<&str> {
    let mut lines = text
        .lines()
        .filter_map(|l| Some(l.split("//").next()?.trim()));
    let rest = lines.find(|l| !l.is_empty())?.strip_prefix("module")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let path = rest.trim().trim_matches(['"', '`']);
    (!path.is_empty() && !path.contains(char::is_whitespace)).then_some(path)
}

// ----------------------------------------------------------------- Files

/// The facts of a file's four versions; `None` for one that is empty.
type Versions<'a> = [Option<Rc<Facts<'a>>>; 4];

/// `None` if a version can't be read. Equal versions are read once.
fn read<'a>(f: &FileAnalysis<'a>) -> Option<Versions<'a>> {
    let mut out: Versions = Default::default();
    for v in [BASE, OURS, THEIRS, MERGED] {
        let src = f.src[v];
        out[v] = if let Some(same) = (0..v).find(|&w| f.src[w] == src) {
            out[same].clone()
        } else if src.trim().is_empty() {
            None
        } else {
            Some(Rc::new(Facts::read(f, v)?))
        };
    }
    Some(out)
}

/// What a type is, as far as comparing its values goes.
enum Shape<'a> {
    /// A slice, map or function.
    Never,
    /// A pointer, channel or interface.
    Always,
    /// Another type of the package, or a predeclared one.
    Named(&'a str),
    Array(Box<Shape<'a>>),
    Struct(Vec<Member<'a>>),
    /// A type of another package, a generic one, or anything else.
    Unknown,
}

/// A field of a struct.
struct Member<'a> {
    /// The name; that of the type if the field is embedded.
    name: &'a str,
    embedded: bool,
    /// The type as written.
    ty: &'a str,
    shape: Shape<'a>,
}

/// What a package-level type is declared as.
struct Decl<'a> {
    shape: Shape<'a>,
    /// `type T = ..`.
    alias: bool,
}

/// A type as written: the name before the dot of `a.T`, and `T`.
type TypeName<'a> = (Option<&'a str>, &'a str);

/// What says that a use is of a struct.
enum On<'a> {
    /// The variable of this name, at this offset.
    Variable(&'a str, usize),
    /// The type itself.
    Type(TypeName<'a>),
}

/// A comparison, by its operands, or a map type, by its key.
struct Use<'a> {
    on: Vec<On<'a>>,
    /// The whole comparison or type.
    text: &'a str,
}

/// What one version of a file says, apart from any tree.
struct Facts<'a> {
    package: &'a str,
    /// What the file binds, and where.
    uses: GoUses<'a>,
    /// The imports: the name, if one is written (also `.` and `_`), and the
    /// path.
    imported: Vec<(Option<&'a str>, &'a str)>,
    /// The type `T` of the bindings in `uses` that are written as `T` (not as
    /// `*T`), also of another package (`a.T`), by name and start of the range.
    typed: HashMap<(&'a str, usize), TypeName<'a>>,
    /// The comparisons and map types.
    values: Vec<Use<'a>>,
    /// The package-level types.
    types: HashMap<&'a str, Vec<Decl<'a>>>,
    type_parameters: HashSet<&'a str>,
    /// The type arguments of the methods' receivers, which bind names too:
    /// `[K, V]` of `func (m *Map[K, V])`.
    receiver_arguments: Vec<&'a str>,
}

impl<'a> Facts<'a> {
    /// `None` if the version can't be read.
    fn read(f: &FileAnalysis<'a>, v: usize) -> Option<Self> {
        let src = f.src[v];
        let tree = f.tree(v)?;
        let text = |n: Node| src.get(n.byte_range());
        let root = children(tree.root_node());
        let clause = root.iter().find(|n| n.kind() == "package_clause")?;
        let mut facts = Self {
            package: text(*children(*clause).first()?)?,
            uses: GoUses::new(&tree, src, ""),
            imported: Vec::new(),
            typed: HashMap::new(),
            values: Vec::new(),
            types: HashMap::new(),
            type_parameters: HashSet::new(),
            receiver_arguments: Vec::new(),
        };
        for node in root.into_iter().filter(|n| n.kind() == "type_declaration") {
            for spec in children(node) {
                if let Some(name) = node_field(spec, "name", src) {
                    let all = facts.types.entry(name).or_default();
                    all.push(declaration(spec, src));
                }
            }
        }
        walk(&tree, |node| match node.kind() {
            "binary_expression" => facts.values.extend(comparison(node, src)),
            "map_type" => facts.values.extend(map_key(node, src)),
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
                    facts.typed.insert((name, node.end_byte()), ty);
                }
            }
            "import_spec" => {
                if let Some(path) = node_field(node, "path", src) {
                    let name = node_field(node, "name", src);
                    let path = path.trim_matches(['"', '`']);
                    facts.imported.push((name, path));
                }
            }
            "type_parameter_declaration" => {
                let mut c = node.walk();
                let names = node.children_by_field_name("name", &mut c);
                facts.type_parameters.extend(names.filter_map(text));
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
            .and_then(|t| named_type(t, src))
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

    /// The uses of the struct `ty` in its own package. `None` if the file gives
    /// its name to something else.
    fn own_uses(&self, ty: &str) -> Option<Vec<String>> {
        let bound = self.uses.bindings.get(ty);
        if bound.is_some_and(|all| all.iter().any(|b| b.range.start != 0))
            || self.uses.imports.contains_key(ty)
            || self.binds_type(ty)
        {
            return None;
        }
        Some(self.texts(|on| on == (None, ty)))
    }

    /// The uses of the struct `ty` through an import of exactly `path`, the
    /// package named `package`.
    fn foreign_uses(&self, ty: &str, path: &str, package: &str) -> Vec<String> {
        let imports = self.imported.iter().filter(|(_, p)| *p == path);
        let locals: Vec<&str> = imports
            .map(|(alias, _)| alias.unwrap_or(package))
            .filter(|local| !matches!(*local, "." | "_"))
            .collect();
        self.texts(|(from, name)| name == ty && from.is_some_and(|from| locals.contains(&from)))
    }

    /// The uses of a type that `counts` accepts, each on one line.
    fn texts(&self, counts: impl Fn(TypeName<'a>) -> bool) -> Vec<String> {
        let is_struct = |on: &On<'a>| match *on {
            On::Variable(name, at) => self.type_of(name, at).is_some_and(&counts),
            On::Type(ty) => counts(ty),
        };
        self.values
            .iter()
            .filter(|u| u.on.iter().any(is_struct))
            .map(|u| one_line(u.text))
            .collect()
    }

    /// Whether a type parameter of the file has the name.
    fn binds_type(&self, name: &str) -> bool {
        let mut arguments = self.receiver_arguments.iter();
        self.type_parameters.contains(name) || arguments.any(|args| mentions(args, name))
    }

    /// The type of the variable `name` at the offset `at`, if it is written.
    fn type_of(&self, name: &'a str, at: usize) -> Option<TypeName<'a>> {
        let start = self
            .uses
            .bindings
            .get(name)?
            .iter()
            .filter(|b| b.range.contains(&at))
            .map(|b| b.range.start)
            .max()?;
        self.typed.get(&(name, start)).copied()
    }
}

/// The comparison that a binary expression is, if it has `==` or `!=`, no `nil`
/// and an operand that may be a struct.
fn comparison<'a>(node: Node, src: &'a str) -> Option<Use<'a>> {
    if !matches!(node_field(node, "operator", src), Some("==" | "!=")) {
        return None;
    }
    let mut on = Vec::new();
    for side in ["left", "right"] {
        let operand = unwrapped(node.child_by_field_name(side)?)?;
        match operand.kind() {
            "nil" => return None,
            "identifier" => {
                let name = src.get(operand.byte_range())?;
                on.push(On::Variable(name, operand.start_byte()));
            }
            "composite_literal" => on.extend(literal_type(operand, src).map(On::Type)),
            _ => {}
        }
    }
    let text = src.get(node.byte_range())?;
    (!on.is_empty()).then_some(Use { on, text })
}

/// The use that a map type is, if its key is a `T` or `a.T`.
fn map_key<'a>(node: Node, src: &'a str) -> Option<Use<'a>> {
    let key = named_type(node.child_by_field_name("key")?, src)?;
    Some(Use {
        on: vec![On::Type(key)],
        text: src.get(node.byte_range())?,
    })
}

/// The expression inside any parentheses.
fn unwrapped(mut node: Node) -> Option<Node> {
    while node.kind() == "parenthesized_expression" {
        node = *children(node).first()?;
    }
    Some(node)
}

/// The type `T` or `a.T`.
fn named_type<'a>(ty: Node, src: &'a str) -> Option<TypeName<'a>> {
    if ty.kind() == "qualified_type" {
        let package = node_field(ty, "package", src)?;
        return Some((Some(package), node_field(ty, "name", src)?));
    }
    Some((None, plain_type(ty, src)?))
}

/// The type `T`.
fn plain_type<'a>(ty: Node, src: &'a str) -> Option<&'a str> {
    let plain = ty.kind() == "type_identifier";
    plain.then(|| src.get(ty.byte_range())).flatten()
}

/// The type `T` or `a.T` of a literal `T{..}`.
fn literal_type<'a>(literal: Node, src: &'a str) -> Option<TypeName<'a>> {
    named_type(literal.child_by_field_name("type")?, src)
}

/// The name and type `T` of `v := T{..}`, also with an `a.T`. Of one variable
/// only: `v, w := ..` may assign to a `v` that has another type.
fn typed_value<'a>(node: Node, src: &'a str) -> Option<(&'a str, TypeName<'a>)> {
    let name = only(node.child_by_field_name("left")?)?;
    let value = unwrapped(only(node.child_by_field_name("right")?)?)?;
    if value.kind() != "composite_literal" {
        return None;
    }
    Some((src.get(name.byte_range())?, literal_type(value, src)?))
}

/// What a `type_spec` or `type_alias` declares.
fn declaration<'a>(spec: Node, src: &'a str) -> Decl<'a> {
    let shape = match spec.child_by_field_name("type") {
        Some(ty) if spec.child_by_field_name("type_parameters").is_none() => shape(ty, src, DEPTH),
        _ => Shape::Unknown,
    };
    Decl {
        shape,
        alias: spec.kind() != "type_spec",
    }
}

/// What the type is; unknown if it is nested deeper than `depth`.
fn shape<'a>(ty: Node, src: &'a str, depth: usize) -> Shape<'a> {
    let Some(depth) = depth.checked_sub(1) else {
        return Shape::Unknown;
    };
    let known = match ty.kind() {
        "slice_type" | "map_type" | "function_type" => Some(Shape::Never),
        "pointer_type" | "channel_type" | "interface_type" => Some(Shape::Always),
        "type_identifier" => plain_type(ty, src).map(Shape::Named),
        "parenthesized_type" => children(ty).first().map(|ty| shape(*ty, src, depth)),
        "array_type" => ty
            .child_by_field_name("element")
            .map(|element| Shape::Array(Box::new(shape(element, src, depth)))),
        "struct_type" => members(ty, src, depth).map(Shape::Struct),
        _ => None,
    };
    known.unwrap_or(Shape::Unknown)
}

/// The fields of a struct type. `None` if one can't be read.
fn members<'a>(ty: Node, src: &'a str, depth: usize) -> Option<Vec<Member<'a>>> {
    let lists = children(ty).into_iter();
    let fields = lists.flat_map(|list| go_struct_members(list, src));
    let member = fields.map(|f| {
        let ty = f.node.child_by_field_name("type")?;
        let mut c = f.node.walk();
        // An embedded `*T` has the `*` beside its type.
        let pointer = f.embedded && f.node.children(&mut c).any(|n| n.kind() == "*");
        Some(Member {
            name: f.name?,
            embedded: f.embedded,
            ty: src.get(ty.byte_range())?,
            shape: match pointer {
                true => Shape::Always,
                false => shape(ty, src, depth),
            },
        })
    });
    member.collect()
}

/// The only named child.
fn only(node: Node) -> Option<Node> {
    match children(node).as_slice() {
        [one] => Some(*one),
        _ => None,
    }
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
    fn cost(files: &[(&str, [&str; 4])]) -> (usize, bool) {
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
        let peak = reparsed::peak_of(|| run(&files, &["module m\n"], None, &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_such_a_field_and_a_use() {
        const K: &str = "package a\n\ntype K struct {\n\tN int\n\tOld []int\n}\n";
        let k = &*K.replace("\tOld []int\n", "");
        let with = |field: &str| k.replace("N int\n", &format!("N int\n\t{field}\n"));
        let slice = &*with("T []string");
        const SAME: &str = "package a\n\nfunc same(x, y K) bool { return x == y }\n";
        const FROM_B: &str =
            "package b\n\nimport \"m/a\"\n\nfunc same(x, y a.K) bool { return x == y }\n";
        for (path, user) in [("a/b.go", SAME), ("b/b.go", FROM_B)] {
            let less = user.replace("==", "<");
            let another = user.replace('K', "L");
            for (name, ours, user, want) in [
                ("a slice", slice, user, (1, true)),
                ("a string", &with("T string"), user, (0, false)),
                ("a pointer", &with("T *K"), user, (0, false)),
                (
                    "a type that is not in the merge",
                    &with("T Tags"),
                    user,
                    (0, false),
                ),
                ("no use", slice, &less, (0, false)),
                ("another struct", slice, &another, (0, false)),
                ("no change", k, user, (0, false)),
            ] {
                let files = [("a/a.go", [k, ours, k, ours]), (path, ["", "", user, user])];
                assert_eq!(cost(&files), want, "{path}: {name}");
            }
            // Only the spaces before a type change.
            let wider = &*K.replace("N int\n\tOld ", "N int\n\tLonger int\n\tOld    ");
            let files = [
                ("a/a.go", [K, wider, K, wider]),
                (path, ["", "", user, user]),
            ];
            assert_eq!(cost(&files), (0, false), "{path}: aligned again");
            // The use was there, and the file changed elsewhere.
            let more = &*format!("{user}\nfunc more() {{}}\n");
            let files = [
                ("a/a.go", [k, slice, k, slice]),
                (path, [user, user, more, more]),
            ];
            assert_eq!(cost(&files), (0, false), "{path}: an old use");
        }
    }

    #[test]
    fn long_code_is_cut_between_characters() {
        assert_eq!(quoted("x == y"), "x == y");
        let long = "\u{e9}".repeat(QUOTED + 1);
        assert_eq!(quoted(&long), format!("{}...", "\u{e9}".repeat(QUOTED)));
    }
}
