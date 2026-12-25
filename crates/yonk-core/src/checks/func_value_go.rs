//! Part of check 5, [`FindingKind::MissingField`]: one side changes the
//! signature of a Go function (`func H(a, b int) int`), the other passes the
//! function as a value (`Use(H)`) to a parameter whose function type is written
//! out (`func Use(f func(int) int)`). Git merges this cleanly, but the types are
//! no longer the same, so the result does not compile.
//!
//! # What counts
//!
//! A call of a plain name with a plain name as an argument, where both are
//! functions of the call's package, declared exactly once by the merge's files.
//! The parameter's type must be a function type. Its signature must be that of
//! the argument in base and on the side that adds the call, and must surely
//! differ from that of the argument in the merge.
//!
//! Two signatures surely differ if they have another number of parameters or
//! results, if only one is variadic, or if a pair of their types surely
//! differs. Two types do if both are names that Go or the merge's files of the
//! package define and the names differ, if one of them is a pointer or a slice
//! and the other such a name or the other of the two, or if one is a pointer to
//! or a slice of the other. The names of parameters mean nothing, and `byte` is
//! `uint8`.
//!
//! Anything unclear is left out: generic functions, a call without an argument
//! for each parameter, a name that a local, a parameter, an import or a type
//! parameter hides, a package that declares a type like `int` itself, build
//! constraints (another file may declare the function again), and files that
//! can't be read. So is a side that changed the function and has such a call
//! itself: it was broken before the merge.
//!
//! Missed on purpose: a function that takes the value in a file that the merge
//! did not change, or in another package; methods, as the function called
//! (`s.Use(H)`) and as the value (`Use(c.H)`); a parameter with a named function
//! type; a variadic function called; other uses of the value (`var f func(int)
//! int = H`, a `return`, a field); a change to the parameter instead of to the
//! value; and types that may be the same under two names (aliases, types of
//! other packages) or that are neither names, pointers nor slices.
//!
//! # Cost
//!
//! A look at the headers of the functions in changed Go files, if both sides
//! changed files of one directory. Trees are read only when a side changed the
//! header of a function of base and the other side changed a file of the
//! directory that has the function's name alone between `(` or `,` and `)` or
//! `,`; then only those of the files in the directory, the merged ones first.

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
        let passed = |name: &str| {
            let mut calls = merged.values().flat_map(|p| &p.calls);
            calls.any(|c| c.value == name)
        };
        if !changed.iter().any(|(name, _)| passed(name)) {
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
            for &(name, side) in &changed {
                let mut reported = BTreeSet::new();
                for call in merged.calls.iter().filter(|c| c.value == name) {
                    let key = (call.file, call.func, call.index);
                    if reported.contains(&key) {
                        continue;
                    }
                    if let Some(finding) = merge.judge(call, side) {
                        reported.insert(key);
                        out.push(finding);
                    }
                }
            }
        }
    }
}

/// The functions of base whose header a side changed, with that side, when the
/// other side changed one of the `files` that [`passes`] the function. Reads no
/// tree. `files` are those of one directory.
fn candidates<'f>(files: &[&'f FileAnalysis]) -> BTreeSet<(&'f str, MergeSide)> {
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
            if base.get(name).is_some_and(|old| *old != header)
                && (0..4).all(once)
                && changed(user).any(|f| passes(f.src[user], name))
            {
                found.insert((name, side));
            }
        }
    }
    found
}

/// The names and headers of version `v`'s functions.
fn functions<'f>(f: &'f FileAnalysis, v: usize) -> impl Iterator<Item = (&'f str, &'f str)> {
    let src: &'f str = f.src[v];
    f.entities[v]
        .iter()
        .filter(|e| e.kind == EntityKind::Function)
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
    /// The finding for `call`, one of the merge's, if it broke because `side`
    /// changed the function that is its argument.
    fn judge(&self, call: &Call, side: MergeSide) -> Option<Finding> {
        let [base, _, _, merged] = self.pkgs;
        let changer = self.pkgs[side.version()];
        let user = self.pkgs[side.other().version()];
        let clear = |pkg: &&Pkg| {
            !pkg.redeclares()
                && !pkg.rebound.contains(call.value)
                && !pkg.rebound.contains(call.func)
        };
        if !self.pkgs.iter().all(clear) {
            return None;
        }
        // The signature of the value, and that of the parameter.
        let value = |pkg: &Pkg<'a>| -> Option<Sig<'a>> {
            let func = pkg.only_func(call.value)?;
            self.unconstrained(func.file).then_some(())?;
            func.sig.clone()
        };
        let param = |pkg: &Pkg<'a>| -> Option<Sig<'a>> {
            let func = pkg.only_func(call.func)?;
            self.unconstrained(func.file).then_some(())?;
            let params = Some(&func.params).filter(|p| p.len() == call.count)?;
            params.get(call.index)?.clone()
        };
        let (old, new, wanted) = (value(base)?, value(merged)?, param(merged)?);
        if value(user)? != old
            || param(user)? != old
            || wanted != old
            || value(changer)? != new
            || !self.unconstrained(call.file)
        {
            return None;
        }
        let known = |name: &str| {
            PREDECLARED.split(' ').any(|p| p == name)
                || matches!(merged.types.get(name).map(Vec::as_slice),
                    Some(&[(file, true)]) if self.unconstrained(file))
        };
        if !new.surely_differs(&wanted, &known) || changer.calls.iter().any(|c| c.is_like(call)) {
            return None;
        }
        let count = |pkg: &Pkg| {
            let same = pkg.calls.iter().filter(|c| c.is_like(call));
            same.filter(|c| c.file == call.file).count()
        };
        if count(user) <= count(base) || count(merged) <= count(base) {
            return None;
        }
        let (name, shown) = (call.value, call.shown());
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
            path: self.files.get(call.file)?.path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: name.to_string(),
            side: Some(side),
            message,
        })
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
    /// The signature of a `function_declaration` or a `function_type`; `None`
    /// for a generic function, or if it is unclear.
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

/// A top-level function.
struct Func<'a> {
    file: usize,
    /// `None` for a generic function, or if it is unclear.
    sig: Option<Sig<'a>>,
    /// For each parameter, the signature its type writes out, if any. Empty for
    /// a generic or variadic function.
    params: Vec<Option<Sig<'a>>>,
}

/// The plain name `value` as argument `index` of `count` in the call
/// `func(..)`.
struct Call<'a> {
    file: usize,
    /// The offsets of the call and of the argument.
    at: [usize; 2],
    func: &'a str,
    value: &'a str,
    index: usize,
    count: usize,
    text: &'a str,
}

impl Call<'_> {
    /// Whether the other call passes the same name to the same parameter.
    fn is_like(&self, other: &Call) -> bool {
        (self.func, self.value, self.index) == (other.func, other.value, other.index)
    }

    /// The call in a message.
    fn shown(&self) -> String {
        if fits(self.text) {
            return self.text.to_string();
        }
        let before = if self.index > 0 { "..., " } else { "" };
        let after = if self.index + 1 < self.count {
            ", ..."
        } else {
            ""
        };
        format!("{}({before}{}{after})", self.func, self.value)
    }
}

/// What one version of the merge's files says in one package. Files are
/// indices.
#[derive(Default)]
struct Pkg<'a> {
    funcs: BTreeMap<&'a str, Vec<Func<'a>>>,
    /// The types declared at the top level: the file, and whether it is a
    /// defined type (not an alias or a generic type).
    types: BTreeMap<&'a str, Vec<(usize, bool)>>,
    calls: Vec<Call<'a>>,
    /// The names of local types and type parameters.
    rebound: BTreeSet<&'a str>,
}

impl<'a> Pkg<'a> {
    /// The only declaration of a function.
    fn only_func(&self, name: &str) -> Option<&Func<'a>> {
        match self.funcs.get(name)?.as_slice() {
            [only] => Some(only),
            _ => None,
        }
    }

    /// Whether the package gives one of Go's own types another meaning.
    fn redeclares(&self) -> bool {
        let own = PREDECLARED.split(' ').chain(["byte", "rune"]);
        own.into_iter().any(|name| self.types.contains_key(name))
    }

    /// Add what `node` of file `file` declares or calls.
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
                    self.rebound.insert(name);
                }
            }
            "type_parameter_declaration" => {
                let mut c = node.walk();
                let names = node.children_by_field_name("name", &mut c);
                self.rebound.extend(names.filter_map(|n| text(n, src)));
            }
            "method_declaration" => {
                // The arguments of `func (b *Box[T])` are type parameters; the
                // other names here are types, never functions.
                let mut todo: Vec<Node> =
                    node.child_by_field_name("receiver").into_iter().collect();
                while let Some(n) = todo.pop() {
                    if n.kind() == "type_identifier" {
                        self.rebound.extend(text(n, src));
                    }
                    todo.extend(children(n));
                }
            }
            "function_declaration" => {
                if let Some(name) = node_field(node, "name", src) {
                    let func = Func {
                        file,
                        sig: Sig::new(node, src),
                        params: func_params(node, src).unwrap_or_default(),
                    };
                    self.funcs.entry(name).or_default().push(func);
                }
            }
            "call_expression" => {
                self.add_calls(node, src, file);
            }
            _ => {}
        }
    }

    /// Add the plain names among the arguments of a call; `None` if it is not a
    /// plain call of a plain name.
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
            let value = unwrapped(arg);
            if value.kind() == "identifier" {
                self.calls.push(Call {
                    file,
                    at: [call.start_byte(), value.start_byte()],
                    func: text(func, src)?,
                    value: text(value, src)?,
                    index,
                    count,
                    text: text(call, src)?,
                });
            }
        }
        Some(())
    }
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
        let first = pkg.calls.len();
        walk(&tree, |node| pkg.add(node, src, i));
        if pkg.calls.len() > first {
            let scan = GoUses::new(&tree, src, "");
            pkg.calls.retain(|c| {
                let [call, value] = c.at;
                c.file != i || !(hidden(&scan, call, c.func) || hidden(&scan, value, c.value))
            });
        }
    }
    // Only calls of the package's own functions with its own functions matter.
    for pkg in pkgs.values_mut() {
        let Pkg { calls, funcs, .. } = pkg;
        calls.retain(|c| funcs.contains_key(c.func) && funcs.contains_key(c.value));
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
}
