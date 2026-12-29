//! Part of check 5, [`FindingKind::MissingField`]: one side changes the
//! signature of a Go function or method (`func H(a, b int) int`), the other
//! passes it as a value to a parameter whose function type is written out
//! (`Use(H)`, `Use(c.H)`, with `func Use(f func(int) int)`, or `Use(C.H)`, with
//! `func Use(f func(C, int) int)`), or gives it to a variable with such a type
//! (`var F func(int) int = H`). Git merges this cleanly, but the types are no
//! longer the same, so the result does not compile.
//!
//! # What counts
//!
//! The value is one of these, as an argument in a call of a plain name, or as
//! the value of a `var`, at the top level or in a function, whose type is
//! written as a function type:
//!
//! - the plain name of a function of the package;
//! - `c.H`, where `H` is a method declared on `C` itself, a defined type of the
//!   package, and `c` is a variable of the same file whose type is written where
//!   it is declared (`var c C`, `c *C` as a parameter, result or receiver) or
//!   built (`c := C{}`, `c := &C{}`, `var c = C{}`);
//! - the method expression `C.H`, where `H` is a method declared on `C` itself,
//!   a defined type of the package, with the receiver `C`, not `*C`. The value
//!   takes the receiver as its first parameter.
//!
//! The function called, the function or method that is the value, and `C` must
//! each be declared exactly once by the merge's files. The written type must be
//! that of the value in base and on the side that adds the use, and must surely
//! differ from that of the value in the merge.
//!
//! Two signatures surely differ if they have another number of parameters or
//! results, if only one is variadic, or if a pair of their types surely
//! differs. Two types do if both are names that Go or the merge's files of the
//! package define and the names differ, if one of them is a pointer or a slice
//! and the other such a name or the other of the two, or if one is a pointer to
//! or a slice of the other. The names of parameters mean nothing, and `byte` is
//! `uint8`.
//!
//! Anything unclear is left out: generic functions and types, a call without an
//! argument for each parameter, a name that a local, a parameter, an import or a
//! type parameter hides, a `c` or `C` with a second declaration around the use,
//! a `var` whose type names a local type or a type parameter of the package, a
//! package that declares a type like `int` itself, build constraints (another
//! file may declare the function again), and files that can't be read. So is a
//! side that changed the function and has such a use itself: it was broken
//! before the merge.
//!
//! Missed on purpose: a function that takes the value in a file that the merge
//! did not change, or in another package; a method as the function called
//! (`s.Use(H)`); promoted methods and those of an interface; a method of
//! anything but a plain variable (`C{}.H`, `s.c.H`), of a variable declared in
//! another file or without its type (`c := newC()`, `c := new(C)`); the method
//! expressions `(*C).H` and `(C).H`, those of a method whose receiver is or
//! becomes `*C`, and those of promoted methods, of interfaces, of generic types
//! and of other packages' types; a parameter or variable with a named function
//! type; a variadic function called; other uses of the value (`var f = H`,
//! `f = H`, a `return`, a field); a change to the parameter instead of to the
//! value; and types that may be the same under two names (aliases, types of
//! other packages) or that are neither names, pointers nor slices.
//!
//! # Cost
//!
//! A look at the headers of the functions and methods in changed Go files, if
//! both sides changed files of one directory. Trees are read only when a side
//! changed the header of a function of base and the other side changed a file of
//! the directory whose text seems to use the function as a value (see
//! [`may_use`]); then only those of the files in the directory, the merged ones
//! first.

use super::{
    go_dir, mentions, node_field, strip_dup_suffix, unwrapped, walk, FileAnalysis, Finding,
    FindingKind, GoUses, MergeSide, RepoFiles, BASE, MERGED, OURS, THEIRS,
};
use crate::entity::EntityKind;
use crate::Language;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use tree_sitter::Node;

/// `GOOS` and `GOARCH` values that constrain a file by its name
/// (`x_linux.go`), from Go's `internal/syslist`.
const PLATFORMS: &str = "aix android darwin dragonfly freebsd hurd illumos ios js linux nacl \
    netbsd openbsd plan9 solaris wasip1 windows zos 386 amd64 amd64p32 arm armbe arm64 arm64be \
    loong64 mips mipsle mips64 mips64le mips64p32 mips64p32le ppc ppc64 ppc64le riscv riscv64 \
    s390 s390x sparc sparc64 wasm";

/// Go's own types, without the aliases `byte` and `rune`.
const PREDECLARED: &str = "any bool complex64 complex128 error float32 float64 int int8 int16 \
    int32 int64 string uint uint8 uint16 uint32 uint64 uintptr";

/// The longest call or type a message shows in full, in bytes.
const MAX_SHOWN: usize = 60;

/// How deep pointers and slices are followed in a type.
const MAX_DEPTH: usize = 8;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let mut dirs: BTreeMap<&str, Vec<&FileAnalysis>> = BTreeMap::new();
    for f in files.iter().filter(|f| f.lang == Language::Go) {
        if let Some(path) = f.path {
            dirs.entry(go_dir(path)).or_default().push(f);
        }
    }
    for (dir, files) in dirs {
        let changed = candidates(&files);
        // A file that can't be read may declare anything.
        if changed.is_empty()
            || skipped_dir(dir)
            || !files.iter().all(|f| (0..4).all(|v| f.tree_ok(v)))
        {
            continue;
        }
        let Some(merged) = collect(&files, MERGED) else {
            continue;
        };
        let used = |value: Value| {
            let mut uses = merged.values().flat_map(|p| &p.uses);
            uses.any(|u| u.value == value)
        };
        if !changed.iter().any(|(value, _)| used(*value)) {
            continue;
        }
        let (Some(base), Some(ours), Some(theirs)) = (
            collect(&files, BASE),
            collect(&files, OURS),
            collect(&files, THEIRS),
        ) else {
            continue;
        };
        for (package, merged) in &merged {
            let (Some(base), Some(ours), Some(theirs)) =
                (base.get(package), ours.get(package), theirs.get(package))
            else {
                continue; // The package is not in every version.
            };
            if opaque.iter().any(|t| in_package(t, package)) {
                continue;
            }
            let merge = Merge {
                files: &files,
                pkgs: [base, ours, theirs, merged],
            };
            for &(value, side) in &changed {
                let mut reported: Vec<&Use> = Vec::new();
                for used in merged.uses.iter().filter(|u| u.value == value) {
                    let same = |r: &&Use| r.file == used.file && r.is_like(used);
                    if reported.iter().any(same) {
                        continue;
                    }
                    if let Some(finding) = merge.judge(used, side) {
                        reported.push(used);
                        out.push(finding);
                    }
                }
            }
        }
    }
}

/// The functions and methods of base whose header a side changed, with that
/// side, when the other side changed one of the `files` that [`may_use`] the
/// function as a value. Reads no tree. `files` are those of one directory.
fn candidates<'f>(files: &[&'f FileAnalysis]) -> BTreeSet<(Value<'f>, MergeSide)> {
    let mut found = BTreeSet::new();
    let changed = |v: usize| files.iter().filter(move |f| f.src[v] != f.src[BASE]);
    if changed(OURS).next().is_none() || changed(THEIRS).next().is_none() {
        return found;
    }
    let base: HashMap<&str, &str> = files.iter().flat_map(|f| functions(f, BASE)).collect();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        for (name, header) in changed(side.version()).flat_map(|f| functions(f, side.version())) {
            let once = |v: usize| {
                let defs = files.iter().filter_map(|f| f.defs[v].get(name));
                defs.sum::<usize>() == 1
            };
            let user = side.other().version();
            let value = Value::of_entity(name);
            if base.get(name).is_some_and(|old| *old != header)
                && (0..4).all(once)
                && changed(user).any(|f| may_use(f.src[user], value))
            {
                found.insert((value, side));
            }
        }
    }
    found
}

/// The entity names and headers of version `v`'s functions and methods.
fn functions<'f>(f: &'f FileAnalysis, v: usize) -> impl Iterator<Item = (&'f str, &'f str)> {
    let src: &'f str = f.src[v];
    f.entities[v]
        .iter()
        .filter(|e| match e.kind {
            EntityKind::Function => true,
            EntityKind::Method => e.name.contains('.'),
            _ => false,
        })
        .filter_map(|e| {
            let header = header(src.get(e.span.clone())?)?;
            Some((strip_dup_suffix(&e.name), header))
        })
}

/// The text of a function (and maybe a comment before it) from `func` to its
/// body, or to a brace in its result.
fn header(text: &str) -> Option<&str> {
    let mut at = 0;
    let start = text.split_inclusive('\n').find_map(|line| {
        let start = at;
        at += line.len();
        line.trim_start().starts_with("func").then_some(start)
    })?;
    let text = text.get(start..)?;
    let mut depth = 0i32;
    let end = text.bytes().position(|b| {
        match b {
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            _ => {}
        }
        b == b'{' && depth <= 0
    });
    text.get(..end.unwrap_or(text.len())).map(str::trim)
}

/// Whether the text seems to use the function or method as a value: alone as an
/// argument, or at the end of what may be the value of a `var`.
fn may_use(src: &str, value: Value) -> bool {
    let name = value.name;
    let ends_after = |starts: &[char], blanks: bool| {
        src.match_indices(name).any(|(at, _)| {
            let before = src.get(..at).unwrap_or_default();
            let before = if blanks { before.trim_end() } else { before };
            let after = src.get(at + name.len()..).unwrap_or_default();
            let after = after.trim_start_matches([' ', '\t', '\r']);
            before.ends_with(starts)
                && (after.is_empty() || after.starts_with(['\n', ';', ')', ',', '/', '}']))
        })
    };
    match value.recv {
        None => passes(src, name) || (src.contains("var") && ends_after(&['=', ',', '('], true)),
        Some(recv) => mentions(src, recv) && ends_after(&['.'], false),
    }
}

/// Whether the text seems to have `name` alone as an argument.
fn passes(src: &str, name: &str) -> bool {
    src.match_indices(name).any(|(at, _)| {
        let before = src.get(..at).map(str::trim_end);
        let after = src.get(at + name.len()..).map(str::trim_start);
        before.is_some_and(|s| s.ends_with(['(', ',']))
            && after.is_some_and(|s| s.starts_with([')', ',']))
    })
}

/// One package in the four versions.
struct Merge<'m, 'a> {
    files: &'m [&'m FileAnalysis<'a>],
    pkgs: [&'m Pkg<'a>; 4],
}

impl<'a> Merge<'_, 'a> {
    /// The finding for `used`, one of the merge's, if it broke because `side`
    /// changed the function that is its value.
    fn judge(&self, used: &Use<'a>, side: MergeSide) -> Option<Finding> {
        let [base, _, _, merged] = self.pkgs;
        let changer = self.pkgs[side.version()];
        let user = self.pkgs[side.other().version()];
        let clear = |pkg: &&Pkg| {
            let value = match used.value.recv {
                None => !pkg.rebound.contains(used.value.name),
                Some(recv) => !pkg.locals.contains(recv) && self.defines(pkg, recv),
            };
            let taker = match &used.taker {
                Taker::Param { func, .. } => !pkg.rebound.contains(func),
                // The type of a `var` in a function can name a local type.
                Taker::Var { .. } => !pkg.locals.iter().any(|name| mentions(used.text, name)),
            };
            !pkg.redeclares() && value && taker
        };
        if !self.pkgs.iter().all(clear) {
            return None;
        }
        // The signature of the value, and the one written where it is used.
        let value = |pkg: &Pkg<'a>| -> Option<Sig<'a>> {
            let func = pkg.only_func(used.value)?;
            self.unconstrained(func.file).then_some(())?;
            let mut sig = func.sig.clone()?;
            if used.expr {
                func.by_value.then_some(())?;
                sig.params.insert(0, Ty::Name(used.value.recv?));
            }
            Some(sig)
        };
        let written = |pkg: &Pkg<'a>| -> Option<Sig<'a>> {
            let (func, index, count) = match &used.taker {
                Taker::Var { sig, .. } => return Some(sig.clone()),
                Taker::Param {
                    func, index, count, ..
                } => (func, *index, *count),
            };
            let func = pkg.only_func(Value::func(func))?;
            self.unconstrained(func.file).then_some(())?;
            let params = Some(&func.params).filter(|p| p.len() == count)?;
            params.get(index)?.clone()
        };
        let (old, new, wanted) = (value(base)?, value(merged)?, written(merged)?);
        if value(user)? != old
            || written(user)? != old
            || wanted != old
            || value(changer)? != new
            || !self.unconstrained(used.file)
        {
            return None;
        }
        let known =
            |name: &str| PREDECLARED.split(' ').any(|p| p == name) || self.defines(merged, name);
        if !new.surely_differs(&wanted, &known) || changer.uses.iter().any(|u| u.same_break(used)) {
            return None;
        }
        let count = |pkg: &Pkg| {
            let same = pkg.uses.iter().filter(|u| u.is_like(used));
            same.filter(|u| u.file == used.file).count()
        };
        if count(user) <= count(base) || count(merged) <= count(base) {
            return None;
        }
        let (name, shown) = (used.value, used.shown());
        let (old, new) = (old.to_string(), new.to_string());
        let (changer, user) = (side.name(), side.other().name());
        let message = if fits(&old) && fits(&new) {
            format!(
                "{changer} changed `{name}` from `{old}` to `{new}`, but {user} added \
                 `{shown}`, which takes a `{old}`"
            )
        } else {
            format!(
                "{changer} changed the signature of `{name}`, but {user} added `{shown}`, \
                 which takes a function with the old one"
            )
        };
        Some(Finding {
            path: self.files.get(used.file)?.path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: name.to_string(),
            side: Some(side),
            message,
        })
    }

    /// Whether `name` is a defined type of the package, declared once, in every
    /// build.
    fn defines(&self, pkg: &Pkg, name: &str) -> bool {
        matches!(pkg.types.get(name).map(Vec::as_slice),
            Some(&[(file, true)]) if self.unconstrained(file))
    }

    /// Whether every build has the file.
    fn unconstrained(&self, file: usize) -> bool {
        self.files.get(file).is_some_and(|f| !constrained(f))
    }
}

/// Whether a message shows the text in full.
fn fits(text: &str) -> bool {
    text.len() <= MAX_SHOWN && !text.contains('\n')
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

// ------------------------------------------------------------ Signatures

/// A type, as far as this check understands it.
#[derive(Clone, PartialEq, Eq)]
enum Ty<'a> {
    /// A name without a package, `uint8` for `byte` and `int32` for `rune`.
    Name(&'a str),
    Ptr(Box<Ty<'a>>),
    Slice(Box<Ty<'a>>),
    /// The text of any other type.
    Other(&'a str),
}

impl<'a> Ty<'a> {
    fn new(mut node: Node, src: &'a str, depth: usize) -> Option<Self> {
        while node.kind() == "parenthesized_type" {
            node = only(node)?;
        }
        let whole = text(node, src)?;
        let inner = |node| Some(Box::new(Ty::new(node, src, depth + 1)?));
        Some(match node.kind() {
            "type_identifier" => Ty::Name(match whole {
                "byte" => "uint8",
                "rune" => "int32",
                name => name,
            }),
            "pointer_type" if depth < MAX_DEPTH => Ty::Ptr(inner(only(node)?)?),
            "slice_type" if depth < MAX_DEPTH => {
                Ty::Slice(inner(node.child_by_field_name("element")?)?)
            }
            _ => Ty::Other(whole),
        })
    }

    /// Whether the two are different types for sure. `known`: whether a name is
    /// that of a defined type, not of an alias.
    fn surely_differs(&self, other: &Ty, known: &dyn Fn(&str) -> bool) -> bool {
        // No type is a pointer to itself or a slice of itself.
        let holds = |a: &Ty, b: &Ty| matches!(a, Ty::Ptr(t) | Ty::Slice(t) if **t == *b);
        if holds(self, other) || holds(other, self) {
            return true;
        }
        match (self, other) {
            (Ty::Name(a), Ty::Name(b)) => a != b && known(a) && known(b),
            (Ty::Ptr(_), Ty::Slice(_)) | (Ty::Slice(_), Ty::Ptr(_)) => true,
            (Ty::Name(name), Ty::Ptr(_) | Ty::Slice(_))
            | (Ty::Ptr(_) | Ty::Slice(_), Ty::Name(name)) => known(name),
            (Ty::Ptr(a), Ty::Ptr(b)) | (Ty::Slice(a), Ty::Slice(b)) => a.surely_differs(b, known),
            (Ty::Other(_), _) | (_, Ty::Other(_)) => false,
        }
    }
}

impl fmt::Display for Ty<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Ty::Name(text) | Ty::Other(text) => f.write_str(text),
            Ty::Ptr(ty) => write!(f, "*{ty}"),
            Ty::Slice(ty) => write!(f, "[]{ty}"),
        }
    }
}

/// The type of a function.
#[derive(Clone, PartialEq, Eq)]
struct Sig<'a> {
    params: Vec<Ty<'a>>,
    /// The last parameter is `...T`, and `params` ends in `T`.
    variadic: bool,
    results: Vec<Ty<'a>>,
}

impl<'a> Sig<'a> {
    /// The signature of a `function_declaration`, `method_declaration` (without
    /// its receiver) or `function_type`; `None` for a generic function, or if it
    /// is unclear.
    fn new(func: Node, src: &'a str) -> Option<Self> {
        if func.child_by_field_name("type_parameters").is_some() {
            return None;
        }
        let types = |nodes: Vec<Node>| -> Option<Vec<Ty<'a>>> {
            nodes.into_iter().map(|n| Ty::new(n, src, 0)).collect()
        };
        let (params, variadic) = param_types(func.child_by_field_name("parameters")?)?;
        let results = match func.child_by_field_name("result") {
            None => Vec::new(),
            Some(list) if list.kind() == "parameter_list" => match param_types(list)? {
                (_, true) => return None,
                (results, false) => results,
            },
            Some(ty) => vec![ty],
        };
        Some(Sig {
            params: types(params)?,
            variadic,
            results: types(results)?,
        })
    }

    /// Whether the two are different types for sure (see
    /// [`Ty::surely_differs`]).
    fn surely_differs(&self, other: &Sig, known: &dyn Fn(&str) -> bool) -> bool {
        let differ = |a: &[Ty], b: &[Ty]| {
            a.len() != b.len() || a.iter().zip(b).any(|(a, b)| a.surely_differs(b, known))
        };
        self.variadic != other.variadic
            || differ(&self.params, &other.params)
            || differ(&self.results, &other.results)
    }
}

impl fmt::Display for Sig<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut params: Vec<String> = self.params.iter().map(Ty::to_string).collect();
        if let Some(last) = params.last_mut().filter(|_| self.variadic) {
            last.insert_str(0, "...");
        }
        write!(f, "func({})", params.join(", "))?;
        match self.results.as_slice() {
            [] => Ok(()),
            [only] => write!(f, " {only}"),
            all => {
                let all: Vec<String> = all.iter().map(Ty::to_string).collect();
                write!(f, " ({})", all.join(", "))
            }
        }
    }
}

/// The type of each parameter in a list, and whether the last one is variadic;
/// `None` for a list that Go does not allow.
fn param_types(list: Node) -> Option<(Vec<Node>, bool)> {
    let mut types = Vec::new();
    let (mut named, mut unnamed, mut variadic) = (false, false, false);
    for param in children(list) {
        if variadic {
            return None;
        }
        variadic = match param.kind() {
            "parameter_declaration" => false,
            "variadic_parameter_declaration" => true,
            _ => return None,
        };
        let ty = param.child_by_field_name("type")?;
        let mut c = param.walk();
        // The commas between the names can carry the field too.
        let names = param.children_by_field_name("name", &mut c);
        let names = names.filter(|n| n.is_named()).count();
        named |= names > 0;
        unnamed |= names == 0;
        types.extend(std::iter::repeat(ty).take(names.max(1)));
    }
    (!(named && unnamed)).then_some((types, variadic))
}

// -------------------------------------------------------------- Packages

/// A function `H` of the package, or a method `H` declared on its type `C`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Value<'a> {
    /// The method's type `C`.
    recv: Option<&'a str>,
    name: &'a str,
}

impl<'a> Value<'a> {
    fn func(name: &'a str) -> Self {
        Value { recv: None, name }
    }

    /// The function or method with this entity name: `H` or `C.H`.
    fn of_entity(name: &'a str) -> Self {
        match name.rsplit_once('.') {
            Some((recv, name)) => Value {
                recv: Some(recv),
                name,
            },
            None => Value::func(name),
        }
    }
}

impl fmt::Display for Value<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if let Some(recv) = self.recv {
            write!(f, "{recv}.")?;
        }
        f.write_str(self.name)
    }
}

/// A top-level function or a method.
struct Func<'a> {
    file: usize,
    /// `None` for a generic function, or if it is unclear.
    sig: Option<Sig<'a>>,
    /// For each parameter, the signature its type writes out, if any. Empty for
    /// a method and a generic or variadic function.
    params: Vec<Option<Sig<'a>>>,
    /// A method whose receiver is a `C`, not a `*C`.
    by_value: bool,
}

/// A function or method used as a value.
struct Use<'a> {
    file: usize,
    /// The type of a method is unknown until [`Use::resolve`] finds it.
    value: Value<'a>,
    /// The offset of the value.
    at: usize,
    /// The variable `c` of the method value `c.H`, or the type `C` of the method
    /// expression `C.H`.
    operand: Option<&'a str>,
    /// The value is `C.H` for the type `C`, so it takes the receiver first. Set
    /// by [`Use::resolve`].
    expr: bool,
    taker: Taker<'a>,
    /// The call, or the spec of the `var`.
    text: &'a str,
}

/// What a value is given to.
enum Taker<'a> {
    /// Argument `index` of `count` in the call `func(..)` at the offset `at`.
    Param {
        func: &'a str,
        at: usize,
        index: usize,
        count: usize,
    },
    /// The variable `name`, whose written type is `sig`.
    Var { name: &'a str, sig: Sig<'a> },
}

impl<'a> Use<'a> {
    /// The use of the expression `node`, if it is a plain name, `c.H` or
    /// `C.H`.
    fn new(node: Node, src: &'a str, file: usize, whole: Node, taker: Taker<'a>) -> Option<Self> {
        let node = unwrapped(node);
        let (operand, name) = match node.kind() {
            "identifier" => (None, text(node, src)?),
            "selector_expression" => {
                let operand = node.child_by_field_name("operand")?;
                (operand.kind() == "identifier").then_some(())?;
                (Some(text(operand, src)?), node_field(node, "field", src)?)
            }
            _ => return None,
        };
        Some(Use {
            file,
            value: Value::func(name),
            at: node.start_byte(),
            operand,
            expr: false,
            taker,
            text: text(whole, src)?,
        })
    }

    /// Whether the names mean the package's functions, and for `c.H` a variable
    /// whose type is known, which becomes the method's. An operand that is not
    /// a variable of the file is taken for the type `C` of `C.H`; that it is one
    /// is for [`collect`] and [`Merge::judge`] to check, as another file may
    /// declare it. `scan` is that of the use's file.
    fn resolve(&mut self, scan: &GoUses, vars: &Vars<'a>, locals: &BTreeSet<&str>) -> bool {
        if let Taker::Param { func, at, .. } = self.taker {
            if hidden(scan, at, func) {
                return false;
            }
        }
        let Some(var) = self.operand else {
            return !hidden(scan, self.at, self.value.name);
        };
        if scan.imports.contains_key(var) || locals.contains(var) {
            return false;
        }
        let all = scan.bindings.get(var).into_iter().flatten();
        let mut around = all.filter(|b| b.range.contains(&self.at));
        // With two, `c, err := ..` may have declared a new `c` or not.
        let (binding, None) = (around.next(), around.next()) else {
            return false;
        };
        let ty = binding.and_then(|b| vars.get(&(self.file, b.range.start, var)));
        self.value.recv = match (ty, binding) {
            (Some(ty), _) => Some(ty),
            // A local of unknown type.
            (None, Some(b)) if b.range.start > 0 => return false,
            _ => {
                self.expr = true;
                Some(var)
            }
        };
        true
    }

    /// Whether the other use gives the same value to the same parameter or
    /// variable.
    fn is_like(&self, other: &Use) -> bool {
        let same_name = match (&self.taker, &other.taker) {
            (Taker::Var { name: a, .. }, Taker::Var { name: b, .. }) => a == b,
            _ => true,
        };
        same_name && self.same_break(other)
    }

    /// Whether the other use breaks whenever this one does: [`Use::is_like`],
    /// but a variable may have another name.
    fn same_break(&self, other: &Use) -> bool {
        self.value == other.value
            && self.expr == other.expr
            && match (&self.taker, &other.taker) {
                (
                    Taker::Param { func, index, .. },
                    Taker::Param {
                        func: other_func,
                        index: other_index,
                        ..
                    },
                ) => (func, index) == (other_func, other_index),
                (Taker::Var { sig, .. }, Taker::Var { sig: other, .. }) => sig == other,
                _ => false,
            }
    }

    /// The use in a message.
    fn shown(&self) -> String {
        let value = match self.operand {
            Some(var) => format!("{var}.{}", self.value.name),
            None => self.value.name.to_string(),
        };
        match &self.taker {
            Taker::Param { .. } if fits(self.text) => self.text.to_string(),
            Taker::Param {
                func, index, count, ..
            } => {
                let before = if *index > 0 { "..., " } else { "" };
                let after = if index + 1 < *count { ", ..." } else { "" };
                format!("{func}({before}{value}{after})")
            }
            Taker::Var { name, .. } => {
                let whole = format!("var {}", self.text);
                if fits(&whole) {
                    whole
                } else {
                    format!("var {name} ... = {value}")
                }
            }
        }
    }
}

/// The types `C` of variables declared as a `C` or `*C`, by file, by the offset
/// from which the name is visible (the start of its [`GoUses`] binding) and by
/// name.
type Vars<'a> = HashMap<(usize, usize, &'a str), &'a str>;

/// What one version of the merge's files says in one package. Files are
/// indices.
#[derive(Default)]
struct Pkg<'a> {
    funcs: BTreeMap<Value<'a>, Vec<Func<'a>>>,
    /// The types declared at the top level: the file, and whether it is a
    /// defined type (not an alias or a generic type).
    types: BTreeMap<&'a str, Vec<(usize, bool)>>,
    uses: Vec<Use<'a>>,
    vars: Vars<'a>,
    /// The names of local types and type parameters.
    locals: BTreeSet<&'a str>,
    /// `locals`, and the types that have methods.
    rebound: BTreeSet<&'a str>,
}

impl<'a> Pkg<'a> {
    /// The only declaration of a function or method.
    fn only_func<'s>(&'s self, value: Value<'s>) -> Option<&'s Func<'a>> {
        match self.funcs.get(&value)?.as_slice() {
            [only] => Some(only),
            _ => None,
        }
    }

    /// Whether the package gives one of Go's own types another meaning.
    fn redeclares(&self) -> bool {
        let own = PREDECLARED.split(' ').chain(["byte", "rune"]);
        own.into_iter().any(|name| self.types.contains_key(name))
    }

    /// Add what `node` of file `file` declares or uses.
    fn add(&mut self, node: Node, src: &'a str, file: usize) {
        match node.kind() {
            "type_spec" | "type_alias" => {
                let Some(name) = node_field(node, "name", src) else {
                    return;
                };
                let outer = node.parent().and_then(|n| n.parent());
                if outer.is_some_and(|n| n.kind() == "source_file") {
                    let defined = node.kind() == "type_spec"
                        && node.child_by_field_name("type_parameters").is_none();
                    self.types.entry(name).or_default().push((file, defined));
                } else {
                    self.add_local(name);
                }
            }
            "type_parameter_declaration" => {
                let mut c = node.walk();
                let names = node.children_by_field_name("name", &mut c);
                for name in names.filter_map(|n| text(n, src)) {
                    self.add_local(name);
                }
            }
            "method_declaration" => {
                self.add_method(node, src, file);
                self.add_params(node, src, file);
            }
            "function_declaration" => {
                if let Some(name) = node_field(node, "name", src) {
                    let func = Func {
                        file,
                        sig: Sig::new(node, src),
                        params: func_params(node, src).unwrap_or_default(),
                        by_value: false,
                    };
                    self.funcs.entry(Value::func(name)).or_default().push(func);
                }
                self.add_params(node, src, file);
            }
            "func_literal" => {
                self.add_params(node, src, file);
            }
            "var_spec" => {
                self.add_var(node, src, file);
            }
            "short_var_declaration" => {
                self.add_short_var(node, src, file);
            }
            "call_expression" => {
                self.add_calls(node, src, file);
            }
            _ => {}
        }
    }

    /// Add the name of a local type or a type parameter.
    fn add_local(&mut self, name: &'a str) {
        self.locals.insert(name);
        self.rebound.insert(name);
    }

    /// Add a method and the names in its receiver; `None` if the receiver's type
    /// is generic or unclear.
    fn add_method(&mut self, node: Node, src: &'a str, file: usize) -> Option<()> {
        let list = node.child_by_field_name("receiver")?;
        // The arguments of `func (b *Box[T])` are type parameters; the other
        // names here are types, never functions.
        let mut todo = vec![(list, false)];
        while let Some((n, in_args)) = todo.pop() {
            if n.kind() == "type_identifier" {
                let name = text(n, src)?;
                self.rebound.insert(name);
                if in_args {
                    self.locals.insert(name);
                }
            }
            let in_args = in_args || n.kind() == "type_arguments";
            todo.extend(children(n).into_iter().map(|c| (c, in_args)));
        }
        let recv = only(list)?.child_by_field_name("type")?;
        let value = Value {
            recv: Some(type_name(recv, src)?),
            name: node_field(node, "name", src)?,
        };
        let func = Func {
            file,
            sig: Sig::new(node, src),
            params: Vec::new(),
            by_value: matches!(Ty::new(recv, src, 0), Some(Ty::Name(_))),
        };
        self.funcs.entry(value).or_default().push(func);
        Some(())
    }

    /// Add the types of a function's receiver, parameters and named results;
    /// `None` if it has no body.
    fn add_params(&mut self, func: Node, src: &'a str, file: usize) -> Option<()> {
        let from = func.child_by_field_name("body")?.start_byte();
        for field in ["receiver", "parameters", "result"] {
            let list = func.child_by_field_name(field);
            let Some(list) = list.filter(|l| l.kind() == "parameter_list") else {
                continue;
            };
            for param in children(list) {
                if param.kind() != "parameter_declaration" {
                    continue;
                }
                let ty = param.child_by_field_name("type");
                if let Some(ty) = ty.and_then(|t| type_name(t, src)) {
                    let names = names(param, src);
                    self.vars
                        .extend(names.into_iter().map(|n| ((file, from, n), ty)));
                }
            }
        }
        Some(())
    }

    /// Add the types of the variables of a `var` spec, and its values if its
    /// type is a function type; `None` if it has none of the two.
    fn add_var(&mut self, spec: Node, src: &'a str, file: usize) -> Option<()> {
        let from = if top_level(spec) { 0 } else { spec.end_byte() };
        let names = names(spec, src);
        let values = spec
            .child_by_field_name("value")
            .map(children)
            .unwrap_or_default();
        let Some(ty) = spec.child_by_field_name("type") else {
            self.add_built(&names, &values, src, (file, from));
            return Some(());
        };
        if let Some(ty) = type_name(ty, src) {
            self.vars
                .extend(names.into_iter().map(|n| ((file, from, n), ty)));
            return Some(());
        }
        if ty.kind() != "function_type" || names.len() != values.len() {
            return None;
        }
        let sig = Sig::new(ty, src)?;
        for (name, value) in names.into_iter().zip(values) {
            let sig = sig.clone();
            let taker = Taker::Var { name, sig };
            self.uses.extend(Use::new(value, src, file, spec, taker));
        }
        Some(())
    }

    /// Add the types of the variables in `c := C{}`; `None` for a declaration
    /// that Go does not allow.
    fn add_short_var(&mut self, node: Node, src: &'a str, file: usize) -> Option<()> {
        let left = children(node.child_by_field_name("left")?);
        let names: Option<Vec<&str>> = left.into_iter().map(|n| text(n, src)).collect();
        let values = children(node.child_by_field_name("right")?);
        self.add_built(&names?, &values, src, (file, node.end_byte()));
        Some(())
    }

    /// Add the types of variables, visible in a file from an offset (`at`),
    /// whose values are `C{}` or `&C{}`.
    fn add_built(&mut self, names: &[&'a str], values: &[Node], src: &'a str, at: (usize, usize)) {
        if names.len() != values.len() {
            return; // The results of a call.
        }
        for (name, value) in names.iter().zip(values) {
            if let Some(ty) = built_type(*value, src) {
                self.vars.insert((at.0, at.1, name), ty);
            }
        }
    }

    /// Add the plain names, `c.H` and `C.H` among the arguments of a call; `None`
    /// if it is not a plain call of a plain name.
    fn add_calls(&mut self, call: Node, src: &'a str, file: usize) -> Option<()> {
        let func = call.child_by_field_name("function")?;
        if func.kind() != "identifier" || call.child_by_field_name("type_arguments").is_some() {
            return None;
        }
        let args = children(call.child_by_field_name("arguments")?);
        if args.iter().any(|a| a.kind() == "variadic_argument") {
            return None;
        }
        let count = args.len();
        for (index, arg) in args.into_iter().enumerate() {
            let taker = Taker::Param {
                func: text(func, src)?,
                at: call.start_byte(),
                index,
                count,
            };
            self.uses.extend(Use::new(arg, src, file, call, taker));
        }
        Some(())
    }
}

/// The names that a parameter or a `var` spec declares.
fn names<'a>(node: Node, src: &'a str) -> Vec<&'a str> {
    let mut c = node.walk();
    // The commas between the names can carry the field too.
    let names = node.children_by_field_name("name", &mut c);
    names
        .filter(|n| n.is_named())
        .filter_map(|n| text(n, src))
        .collect()
}

/// `C` for the type `C` or `*C`.
fn type_name<'a>(mut ty: Node, src: &'a str) -> Option<&'a str> {
    let mut pointer = false;
    loop {
        match ty.kind() {
            "type_identifier" => return text(ty, src),
            "pointer_type" if !pointer => pointer = true,
            "parenthesized_type" => {}
            _ => return None,
        }
        ty = only(ty)?;
    }
}

/// `C` for the value `C{..}` or `&C{..}`.
fn built_type<'a>(value: Node, src: &'a str) -> Option<&'a str> {
    let mut value = unwrapped(value);
    if value.kind() == "unary_expression" && node_field(value, "operator", src) == Some("&") {
        value = unwrapped(value.child_by_field_name("operand")?);
    }
    let ty = value.child_by_field_name("type")?;
    (value.kind() == "composite_literal" && ty.kind() == "type_identifier")
        .then(|| text(ty, src))?
}

/// Whether a `var` spec is one of the package.
fn top_level(spec: Node) -> bool {
    let mut outer = spec.parent();
    while let Some(n) = outer.filter(|n| matches!(n.kind(), "var_spec_list" | "var_declaration")) {
        outer = n.parent();
    }
    outer.is_some_and(|n| n.kind() == "source_file")
}

/// For each parameter of a function, the signature its type writes out. `None`
/// if the function is generic or variadic, or its parameters are unclear.
fn func_params<'a>(func: Node, src: &'a str) -> Option<Vec<Option<Sig<'a>>>> {
    if func.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let (types, variadic) = param_types(func.child_by_field_name("parameters")?)?;
    let sig = |ty: Node| (ty.kind() == "function_type").then(|| Sig::new(ty, src))?;
    (!variadic).then(|| types.into_iter().map(sig).collect())
}

/// The packages of one directory in version `v`, by name; `None` if a file
/// can't be read.
fn collect<'a>(files: &[&FileAnalysis<'a>], v: usize) -> Option<BTreeMap<&'a str, Pkg<'a>>> {
    let mut pkgs: BTreeMap<&'a str, Pkg<'a>> = BTreeMap::new();
    for (i, f) in files.iter().enumerate() {
        let tree = f.tree(v)?;
        let src = f.src[v];
        let Some(name) = package_name(tree.root_node(), src) else {
            continue; // No such file in this version.
        };
        let pkg = pkgs.entry(name).or_default();
        let first = pkg.uses.len();
        walk(&tree, |node| pkg.add(node, src, i));
        if pkg.uses.len() > first {
            let scan = GoUses::new(&tree, src, "");
            let Pkg {
                uses, vars, locals, ..
            } = pkg;
            uses.retain_mut(|u| u.file != i || u.resolve(&scan, vars, locals));
        }
    }
    // Only uses of the package's own functions with its own functions matter.
    for pkg in pkgs.values_mut() {
        let Pkg { uses, funcs, .. } = pkg;
        uses.retain(|u| {
            let taken = match u.taker {
                Taker::Param { func, .. } => funcs.contains_key(&Value::func(func)),
                Taker::Var { .. } => true,
            };
            taken && funcs.contains_key(&u.value)
        });
    }
    Some(pkgs)
}

/// Whether a declaration or an import of the file hides the package's `name`
/// at the offset `at`.
fn hidden(scan: &GoUses, at: usize, name: &str) -> bool {
    let bindings = scan.bindings.get(name);
    scan.imports.contains_key(name)
        || bindings.is_some_and(|all| all.iter().any(|b| b.range.contains(&at)))
}

/// The name in the file's `package` clause.
fn package_name<'a>(root: Node, src: &'a str) -> Option<&'a str> {
    let clause = children(root)
        .into_iter()
        .find(|n| n.kind() == "package_clause")?;
    text(only(clause)?, src)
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

    #[test]
    fn the_header_ends_at_the_body() {
        for (text, want) in [
            ("func H(a int) int { return a }", Some("func H(a int) int")),
            ("// func\nfunc H() {}", Some("func H()")),
            (
                "func H(a struct{ b int }) {}",
                Some("func H(a struct{ b int })"),
            ),
            ("func H(\n\ta int,\n) {}", Some("func H(\n\ta int,\n)")),
            ("func H()", Some("func H()")),
            ("func H(", Some("func H(")),
            ("func ) {", Some("func )")),
            ("é\n", None),
            ("", None),
        ] {
            assert_eq!(header(text), want, "{text:?}");
        }
    }

    #[test]
    fn a_name_alone_as_an_argument_is_seen_in_the_text() {
        for (text, want) in [
            ("Use(H)", true),
            ("Use(1, H)", true),
            ("Use(\n\tH,\n)", true),
            ("Use((H))", true),
            ("Use(é, H , é)", true),
            ("H(1)", false),
            ("Use(H(1))", false),
            ("Use(xH)", false),
            ("Use(Hx)", false),
            ("H", false),
        ] {
            assert_eq!(passes(text, "H"), want, "{text:?}");
        }
    }

    #[test]
    fn a_function_as_a_value_is_seen_in_the_text() {
        for (text, func, method) in [
            ("Use(H)", true, false),
            ("var F func(int) int = H", true, false),
            ("var F func(int) int = H\n", true, false),
            ("var F func(int) int = H\r\n", true, false),
            ("var F func(int) int = H // é", true, false),
            ("var F func(int) int = (H)", true, false),
            ("var F func(int) int =\n\tH; f()", true, false),
            ("func U() { var F func(int) int = H }", true, false),
            ("var F, G func(int) int = K, H", true, false),
            ("f = H", false, false),
            ("var _ = H(1)", false, false),
            ("var _ = H + 1", false, false),
            ("var _ = Hx", false, false),
            ("var _ = xH", false, false),
            ("var _ = x.H", false, false),
            ("var c C\nUse(c.H)", false, true),
            ("c := C{}\nvar f func(int) int = c.H", false, true),
            ("c := &C{}; Use(1, c.H, 2)", false, true),
            ("func (c C) f() { Use(c.H /* é */) }", false, true),
            ("Use(C.H)", false, true),
            ("var c C\n_ = c.H(1)", false, false),
            ("var c C\n_ = c.Hx", false, false),
            ("var c Cx\nUse(c.H)", false, false),
            ("é", false, false),
            ("", false, false),
        ] {
            assert_eq!(may_use(text, Value::of_entity("H")), func, "{text:?}");
            assert_eq!(may_use(text, Value::of_entity("C.H")), method, "{text:?}");
        }
    }

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[[&str; 4]]) -> (usize, bool) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .zip(["a/a.go", "a/b.go"])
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
        let peak = reparsed::peak_of(|| run(&files, &[], None, &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_a_signature_changed() {
        const H: &str = "package a\n\nfunc H(a int) int { return a }\n";
        const USE: &str = "package a\n\nfunc Use(f func(int) int) {}\n";
        let wider = H.replace("a int", "a, b int");
        let edited = H.replace("return a", "return a + 1");
        let new = format!("{H}\nfunc G(a int) {{}}\n");
        let used = format!("{USE}\nfunc U() {{ Use(H) }}\n");
        let called = format!("{USE}\nfunc U() {{ _ = H(1) }}\n");
        let changed = [H, &wider, H, &wider];
        let uses = [USE, USE, &used, &used];
        assert_eq!(cost(&[changed, uses]), (1, true));
        for (name, files) in [
            ("an edited body", [[H, &edited, H, &edited], uses]),
            ("a new function", [[H, &new, H, &new], uses]),
            ("no argument added", [changed, [USE, USE, &called, &called]]),
            ("the same side", [changed, [USE, &used, USE, &used]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }
    #[test]
    fn a_var_or_a_method_costs_trees_only_after_a_signature_changed() {
        const H: &str = "package a\n\nfunc H(a int) int { return a }\n";
        const M: &str = "package a\n\ntype C struct{}\n\nfunc (c C) H(a int) int { return a }\n";
        const B: &str = "package a\n\nfunc Z() {}\n";
        let var = format!("{B}\nvar F func(int) int = H\n");
        let method = format!("{B}\nvar c C\n\nvar F func(int) int = c.H\n");
        let called = format!("{B}\nvar c C\n\nvar F int = c.H(1)\n");
        for (name, base, user) in [("a var", H, &var), ("a method", M, &method)] {
            let wider = base.replace("a int", "a, b int");
            let edited = base.replace("return a", "return a + 1");
            let changed = [base, &wider, base, &wider];
            let uses = [B, B, user, user];
            assert_eq!(cost(&[changed, uses]), (1, true), "{name}");
            for (what, files) in [
                ("an edited body", [[base, &edited, base, &edited], uses]),
                ("the same side", [changed, [B, user, B, user]]),
                ("a call", [changed, [B, B, &called, &called]]),
            ] {
                assert_eq!(cost(&files), (0, false), "{name}: {what}");
            }
        }
    }

    #[test]
    fn a_method_expression_costs_trees_only_after_a_signature_changed() {
        const M: &str = "package a\n\ntype C struct{}\n\nfunc (C) H(a int) int { return a }\n";
        const USE: &str = "package a\n\nfunc Use(f func(C, int) int) {}\n";
        let wider = M.replace("a int", "a, b int");
        let edited = M.replace("return a", "return a + 1");
        let used = format!("{USE}\nfunc U() {{ Use(C.H) }}\n");
        let called = format!("{USE}\nfunc U() {{ _ = C{{}}.H(1) }}\n");
        let changed = [M, &wider, M, &wider];
        let uses = [USE, USE, &used, &used];
        assert_eq!(cost(&[changed, uses]), (1, true));
        for (name, files) in [
            ("an edited body", [[M, &edited, M, &edited], uses]),
            ("the same side", [changed, [USE, &used, USE, &used]]),
            ("a call", [changed, [USE, USE, &called, &called]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }
}
