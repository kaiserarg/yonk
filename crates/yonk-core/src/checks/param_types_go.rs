//! Part of check 4, [`FindingKind::ArityMismatch`]: one side changes the type
//! of a Go function's parameter and leaves the number of parameters alone
//! (`func F(n int)` to `func F(n string)`, or `func F(t T)` to
//! `func F(t *T)`), the other adds a call written for the old type (`a.F(1)`,
//! `a.F(a.T{})`). Git merges this cleanly, but it does not compile.
//!
//! # What counts
//!
//! A call `F(..)` in the function's package, or `a.F(..)` through an import of
//! it, whose argument for the changed parameter is an untyped literal (a
//! string, a number with an optional sign, a rune, `true` or `false`), `T{..}`
//! or `&T{..}`, with `T` a type of the function's package. The argument must
//! surely fit the old type, and surely not the new one ([`fits`]): a literal
//! fits no pointer, slice, map, array, function, channel or struct, a string no
//! number, `1.5` no integer, and `T{}` neither `*T` nor another type of the
//! package. A type is looked up in the merge's files of the package first, as
//! Go lets a package declare its own `string`.
//!
//! Or the last parameter changed from `[]E` to `...U`, and the call passes a
//! slice literal without `...`: `a.Sum([]int{1, 2})` compiles for
//! `func Sum(xs []int)`, but not for `func Sum(xs ...int)`, which takes an
//! `[]int` only as `a.Sum([]int{1, 2}...)`, and not at all for
//! `func Sum(xs ...string)`. The literal must be of the type `[]E`, with `E` one
//! of Go's own types, a type of the function's package, or a pointer to one of
//! these. `U` is written like `E`, or is surely another type: not the same one
//! by another name (`byte` and `uint8`, `rune` and `int32`). `U` must surely be
//! no interface, which would take the slice as one value, and no slice, as
//! `type T []T` takes a `[]T`. The message names the line of the call.
//!
//! The function must be declared exactly once in each version, by the merge's
//! files of one package (a directory and a package name), without type
//! parameters. It may be variadic only on the side that made it so, and in the
//! merge. At the changed parameter the base has the type of the side that adds
//! the call, and the merge that of the other.
//!
//! An import must surely lead to the package: the innermost `go.mod` in or
//! above both directories is the same one, and the import path is exactly the
//! module's path and the package's directory. If there is no `go.mod` at all,
//! the path must end in the directory, not start with a host or a directory of
//! the standard library, and fit no other directory of the merge.
//!
//! # What is unclear, and left out
//!
//! - A parameter of an interface type, `any`, `error`, a type parameter, a type
//!   of another package, an alias, a generic type, or a type that the merge's
//!   files don't declare exactly once.
//! - A number that may fit: `1` for a `float64` or a `type ID int`, `1.0` or
//!   `1e3` for an integer, a rune for a small integer, and a number between 32
//!   and 64 bits for an `int`.
//! - A file with a build constraint (also by its name, or for using cgo), and a
//!   package with a file that can't be read.
//! - A call where a local, a parameter or a type parameter has the name of the
//!   function, the import or the type, and a slice literal of a type like `int`
//!   that one of the two packages seems to declare itself.
//! - A function that the side that changed it still calls with such an
//!   argument: that side was broken before the merge.
//!
//! Missed on purpose: methods, function values, generic functions, functions
//! that were variadic before, dot imports, variables, constants, `nil`, calls
//! and conversions as arguments, `func F(n int)` whose `type ID` changed instead
//! of its parameter, functions whose number of parameters changed too (see
//! `arity`), and functions, types and calls in files that the merge did not
//! change. Of several such calls to a function in one file, only the first is
//! reported.
//!
//! A slice literal like `[]int{}` is looked at only for `[]E` to `...U`. Missed
//! there: a type written in two ways (`byte` and `uint8`), `E` a slice (also
//! `type Row []int`), another unnamed type or a type of another package, `U` a
//! slice of another type or a pointer to a type that isn't shown, a variable
//! that holds the slice, and the other parameters that changed with it.
//!
//! # Cost
//!
//! A look at the first lines of the functions in changed Go files. Trees are
//! read only when one side changed the type of a parameter and the other added
//! or edited a line with a call of that name; then the declarations of the
//! package, and the files with such lines. The `go.mod` files are read from the
//! repository at most once, when a call that may be broken goes through an
//! import.

use super::{
    go_dir, mentions, node_field, strip_dup_suffix, unwrapped, walk, FileAnalysis, Finding,
    FindingKind, GoUses, MergeSide, RepoFiles, BASE, MERGED, OURS, THEIRS,
};
use crate::entity::EntityKind;
use crate::Language;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tree_sitter::Node;

/// `GOOS` and `GOARCH` values that constrain a file by its name
/// (`x_linux.go`), from Go's `internal/syslist`.
const PLATFORMS: &str = "aix android darwin dragonfly freebsd hurd illumos ios js linux nacl \
    netbsd openbsd plan9 solaris wasip1 windows zos 386 amd64 amd64p32 arm armbe arm64 arm64be \
    loong64 mips mipsle mips64 mips64le mips64p32 mips64p32le ppc ppc64 ppc64le riscv riscv64 \
    s390 s390x sparc sparc64 wasm";

/// The first elements of the standard library's import paths.
const STANDARD: &str = "C archive bufio builtin bytes cmd cmp compress container context crypto \
    database debug embed encoding errors expvar flag fmt go hash html image index internal io \
    iter log maps math mime net os path plugin reflect regexp runtime slices sort strconv \
    strings structs sync syscall testing text time unicode unique unsafe weak";

/// The longest call a message shows in full, in bytes.
const MAX_SHOWN: usize = 60;

/// How many `type U V` are followed to an underlying type.
const MAX_DEPTH: usize = 8;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let candidates = candidates(files);
    if candidates.is_empty() {
        return;
    }
    let imports = Imports {
        files,
        opaque,
        repo,
        candidates: &candidates,
        modules: OnceCell::new(),
    };
    for (&dir, changed) in &candidates {
        let own: Vec<&FileAnalysis> = go_files(files)
            .filter(|(d, _)| *d == dir)
            .map(|(_, f)| f)
            .collect();
        // A file that can't be read may declare anything.
        if skipped_dir(dir) || !own.iter().all(|f| (0..4).all(|v| f.tree_ok(v))) {
            continue;
        }
        let names: BTreeSet<&str> = changed.iter().map(|c| c.name).collect();
        let packages = |v: usize| packages(&own, v, &names);
        let (Some(base), Some(ours), Some(theirs), Some(merged)) = (
            packages(BASE),
            packages(OURS),
            packages(THEIRS),
            packages(MERGED),
        ) else {
            continue;
        };
        for (&package, merged) in &merged {
            let (Some(base), Some(ours), Some(theirs)) =
                (base.get(package), ours.get(package), theirs.get(package))
            else {
                continue; // The package is not in every version.
            };
            if opaque.iter().any(|t| in_package(t, package)) {
                continue;
            }
            for candidate in changed {
                let change = Change::new(
                    dir,
                    package,
                    candidate,
                    &own,
                    [base, ours, theirs, merged],
                    &imports,
                );
                if let Some(change) = change {
                    change.judge(&candidate.callers, out);
                }
            }
        }
    }
}

/// The Go files with a path, and their directories.
fn go_files<'f, 'a>(
    files: &'f [FileAnalysis<'a>],
) -> impl Iterator<Item = (&'a str, &'f FileAnalysis<'a>)> {
    files
        .iter()
        .filter(|f| f.lang == Language::Go)
        .filter_map(|f| Some((go_dir(f.path?), f)))
}

// ------------------------------------------------------- Candidates, by text

/// A function with a parameter whose type `side` seems to have changed, and
/// the files in which the other side seems to have added a call of it.
struct Candidate<'f, 'a> {
    name: &'f str,
    side: MergeSide,
    callers: Vec<&'f FileAnalysis<'a>>,
}

/// The candidates by the directory of the function. Reads no tree.
fn candidates<'f, 'a>(files: &'f [FileAnalysis<'a>]) -> BTreeMap<&'a str, Vec<Candidate<'f, 'a>>> {
    let mut found: BTreeMap<&str, Vec<Candidate>> = BTreeMap::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (v, user) = (side.version(), side.other().version());
        for (dir, f) in go_files(files).filter(|(_, f)| f.src[v] != f.src[BASE]) {
            let before: HashMap<&str, &str> = functions(f, BASE).collect();
            for (name, params) in functions(f, v) {
                let old = before.get(name).copied().or_else(|| {
                    let mut own = go_files(files).filter(|(d, _)| *d == dir);
                    own.find_map(|(_, f)| functions(f, BASE).find(|(n, _)| *n == name))
                        .map(|(_, params)| params)
                });
                if !old.is_some_and(|old| retyped(old, params)) {
                    continue;
                }
                let callers: Vec<&FileAnalysis> = go_files(files)
                    .filter(|(d, _)| *d == dir || exported(name))
                    .filter(|(d, f)| adds_call(f.src[BASE], f.src[user], name, *d != dir))
                    .map(|(_, f)| f)
                    .collect();
                let all = found.entry(dir).or_default();
                let known = all.iter().any(|c| c.name == name && c.side == side);
                if !callers.is_empty() && !known {
                    all.push(Candidate {
                        name,
                        side,
                        callers,
                    });
                }
            }
        }
    }
    found.retain(|_, all| !all.is_empty());
    found
}

fn exported(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
}

/// The name and the text of the parameters of version `v`'s functions.
fn functions<'f>(f: &'f FileAnalysis, v: usize) -> impl Iterator<Item = (&'f str, &'f str)> {
    let src: &'f str = f.src[v];
    f.entities[v]
        .iter()
        .filter(|e| e.kind == EntityKind::Function)
        .filter_map(move |e| {
            let name = strip_dup_suffix(&e.name);
            Some((name, parameters(src.get(e.span.clone())?, name)?))
        })
}

/// The text between the parentheses after `func name`, in a text that may
/// start with a comment. `None` for a generic function.
fn parameters<'t>(text: &'t str, name: &str) -> Option<&'t str> {
    let mut start = 0;
    let rest = text.split_inclusive('\n').find_map(|line| {
        let rest = text.get(start..)?.trim_start();
        start += line.len();
        let rest = rest.strip_prefix("func")?.trim_start();
        rest.strip_prefix(name)?.trim_start().strip_prefix('(')
    })?;
    let mut depth = 0usize;
    for (at, c) in rest.char_indices() {
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => return rest.get(..at),
            ')' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// Whether two parameter lists have as many parameters, but not the same types.
/// May say yes for a list with comments.
fn retyped(old: &str, new: &str) -> bool {
    if old == new {
        return false;
    }
    let (old, new) = (types_in(old), types_in(new));
    old.len() == new.len() && old != new
}

/// The text of the type of each parameter in a list.
fn types_in(list: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut depth, mut start) = (0usize, 0);
    for (at, c) in list.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.extend(list.get(start..at));
                start = at + 1;
            }
            _ => {}
        }
    }
    parts.extend(list.get(start..));
    let mut parts: Vec<&str> = parts.into_iter().map(str::trim).collect();
    if parts.last() == Some(&"") {
        parts.pop(); // A trailing comma, or no parameters.
    }
    // `n int`, but not `chan int`.
    let named = |part: &str| {
        let (first, rest) = part.split_once(char::is_whitespace)?;
        let plain = first.chars().all(|c| c.is_alphanumeric() || c == '_');
        let keyword = matches!(first, "chan" | "func" | "map" | "struct" | "interface");
        (plain && !keyword).then_some(rest.len())
    };
    if parts.iter().any(|p| named(p).is_some()) {
        // In `a, b int`, `a` has the type of the next one.
        let mut ty = "";
        for part in parts.iter_mut().rev() {
            if let Some(len) = named(part) {
                ty = part.get(part.len() - len..).unwrap_or(part).trim_start();
            }
            *part = ty;
        }
    }
    parts
}

/// Whether `user` has a line with a call of `name` more often than `base`;
/// `selected`: one like `a.name(`.
fn adds_call(base: &str, user: &str, name: &str, selected: bool) -> bool {
    if base == user || !calls_in(user, name, selected) {
        return false;
    }
    let mut count: HashMap<&str, isize> = HashMap::new();
    for (text, by) in [(user, 1), (base, -1)] {
        for line in text.lines().filter(|l| calls_in(l, name, selected)) {
            *count.entry(line.trim()).or_default() += by;
        }
    }
    count.values().any(|n| *n > 0)
}

/// Whether the text seems to call `name`; `selected`: as `a.name(`.
fn calls_in(text: &str, name: &str, selected: bool) -> bool {
    text.match_indices(name).any(|(at, _)| {
        let before = text.get(..at).and_then(|s| s.chars().next_back());
        let after = text.get(at + name.len()..);
        after.is_some_and(|s| s.starts_with('('))
            && match selected {
                true => before == Some('.'),
                false => !before.is_some_and(|c| c.is_alphanumeric() || c == '_'),
            }
    })
}

// -------------------------------------------------------------- Files

/// Whether a line of `text` starts with the clause `package <name>`.
fn in_package(text: &str, name: &str) -> bool {
    text.lines().any(|l| is_clause(l) && mentions(l, name))
}

/// Whether the line starts with a `package` clause.
fn is_clause(line: &str) -> bool {
    line.trim_start()
        .strip_prefix("package")
        .is_some_and(|rest| rest.starts_with([' ', '\t']))
}

/// Whether `./...` leaves the directory out, or it holds others' code.
fn skipped_dir(dir: &str) -> bool {
    dir.split('/')
        .any(|d| matches!(d, "testdata" | "vendor") || d.starts_with(['_', '.']))
}

/// Whether some builds leave the file out, in any version: by a build
/// constraint, by its name (`x_linux.go`, `_x.go`), or for using cgo.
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
            let l = l.trim_start();
            let spec = l.strip_prefix("import").unwrap_or(l);
            spec.trim_start_matches([' ', '\t', '('])
                .starts_with("\"C\"")
                || l.strip_prefix("//").is_some_and(|l| {
                    l.starts_with("go:build") || l.trim_start().starts_with("+build")
                })
        })
}

/// Which package an import path means.
struct Imports<'r, 'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    opaque: &'r [&'r str],
    repo: Option<&'r dyn RepoFiles>,
    candidates: &'r BTreeMap<&'a str, Vec<Candidate<'f, 'a>>>,
    modules: OnceCell<Modules>,
}

/// What is known of the repository's modules.
enum Modules {
    /// The directory and the path of each.
    Known(Vec<(String, String)>),
    /// There is no `go.mod`.
    None,
    Unclear,
}

impl Imports<'_, '_, '_> {
    /// Whether the import path `path` surely means the package in `dir`, in a
    /// file in the directory `from`.
    fn leads(&self, path: &str, dir: &str, from: &str) -> bool {
        match self.modules() {
            Modules::Known(all) => {
                let module = innermost(all, dir);
                module == innermost(all, from)
                    && module.is_some_and(|(at, module)| {
                        let rest = below(dir, at).unwrap_or(dir);
                        match rest {
                            "" => path == module,
                            _ => {
                                path.strip_prefix(module).and_then(|p| p.strip_prefix('/'))
                                    == Some(rest)
                            }
                        }
                    })
            }
            Modules::None => {
                let first = path.split('/').next().unwrap_or(path);
                let mut dirs = go_files(self.files).map(|(d, _)| d);
                !first.contains('.')
                    && !STANDARD.split_whitespace().any(|s| s == first)
                    && ends_in(path, dir)
                    && dirs.all(|d| d == dir || !ends_in(path, d))
            }
            Modules::Unclear => false,
        }
    }

    fn modules(&self) -> &Modules {
        self.modules.get_or_init(|| {
            let mut dirs: BTreeSet<&str> = BTreeSet::new();
            for (dir, changed) in self.candidates {
                let callers = changed.iter().flat_map(|c| &c.callers);
                let callers = callers.filter_map(|f| Some(go_dir(f.path?)));
                for mut at in callers.chain([*dir]) {
                    while dirs.insert(at) && !at.is_empty() {
                        at = go_dir(at);
                    }
                }
            }
            let paths: Vec<String> = dirs
                .iter()
                .map(|d| match *d {
                    "" => "go.mod".to_string(),
                    d => format!("{d}/go.mod"),
                })
                .collect();
            let read = self.repo.map(|r| r.read(&paths)).unwrap_or_default();
            let mut known = Vec::new();
            for (dir, text) in dirs.iter().zip(read) {
                let Some(text) = text else { continue };
                let Some(module) = module_line(&text) else {
                    return Modules::Unclear;
                };
                known.push((dir.to_string(), module.to_string()));
            }
            // A changed `go.mod` is only here, without its path. At the root it
            // is the common one; elsewhere no import path fits it.
            let changed: Vec<&str> = self.opaque.iter().filter_map(|t| module_line(t)).collect();
            match (known.is_empty(), changed.as_slice()) {
                (true, []) => Modules::None,
                (false, []) => Modules::Known(known),
                (true, [module]) => Modules::Known(vec![(String::new(), module.to_string())]),
                _ => Modules::Unclear,
            }
        })
    }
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
fn innermost<'m>(modules: &'m [(String, String)], dir: &str) -> Option<(&'m str, &'m str)> {
    modules
        .iter()
        .filter(|(at, _)| below(dir, at).is_some())
        .max_by_key(|(at, _)| at.len())
        .map(|(at, module)| (at.as_str(), module.as_str()))
}

/// Whether the import path is `dir`, or ends in `/` and `dir`.
fn ends_in(path: &str, dir: &str) -> bool {
    !dir.is_empty()
        && path
            .strip_suffix(dir)
            .is_some_and(|head| head.is_empty() || head.ends_with('/'))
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

// -------------------------------------------------------------- Types

/// A type as it is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ty<'a> {
    /// A plain name.
    Named(&'a str),
    /// A pointer, to a plain name or to something else.
    Pointer(Option<&'a str>),
    /// An unnamed slice.
    Slice,
    /// An unnamed map, array, function, channel or struct.
    Composite,
    /// Anything else: an interface, `b.T`, `T[int]`, an alias.
    Unclear,
}

/// The types that a package declares at the top level.
type Types<'a> = BTreeMap<&'a str, Ty<'a>>;

/// What a type is in the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Under {
    Bool,
    Str,
    /// Its bits; `None` for 32 or 64, as the platform has it.
    Int {
        signed: bool,
        bits: Option<u32>,
    },
    Float,
    Complex,
    Pointer,
    Slice,
    Composite,
}

fn ty<'a>(mut node: Node, src: &'a str) -> Ty<'a> {
    let mut pointer = false;
    loop {
        let inner = match node.kind() {
            "type_identifier" => {
                return match (text(node, src), pointer) {
                    (Some(name), false) => Ty::Named(name),
                    (name, true) => Ty::Pointer(name),
                    (None, false) => Ty::Unclear,
                }
            }
            "parenthesized_type" => only(node),
            "pointer_type" if !pointer => {
                pointer = true;
                only(node)
            }
            _ if pointer => return Ty::Pointer(None),
            "slice_type" => return Ty::Slice,
            "map_type" | "array_type" | "function_type" | "channel_type" | "struct_type" => {
                return Ty::Composite
            }
            _ => return Ty::Unclear,
        };
        let Some(inner) = inner else {
            return Ty::Unclear;
        };
        node = inner;
    }
}

/// What `ty` is in the end; `None` if that is unclear or an interface.
fn under<'a>(mut ty: Ty<'a>, types: &Types<'a>) -> Option<Under> {
    for _ in 0..MAX_DEPTH {
        let name = match ty {
            Ty::Named(name) => name,
            Ty::Pointer(_) => return Some(Under::Pointer),
            Ty::Slice => return Some(Under::Slice),
            Ty::Composite => return Some(Under::Composite),
            Ty::Unclear => return None,
        };
        match types.get(name) {
            Some(next) => ty = *next,
            None => return predeclared(name),
        }
    }
    None
}

/// Go's own types, without the interfaces.
fn predeclared(name: &str) -> Option<Under> {
    let int = |signed, bits| Under::Int { signed, bits };
    Some(match name {
        "bool" => Under::Bool,
        "string" => Under::Str,
        "int" => int(true, None),
        "int8" => int(true, Some(8)),
        "int16" => int(true, Some(16)),
        "int32" | "rune" => int(true, Some(32)),
        "int64" => int(true, Some(64)),
        "uint" | "uintptr" => int(false, None),
        "uint8" | "byte" => int(false, Some(8)),
        "uint16" => int(false, Some(16)),
        "uint32" => int(false, Some(32)),
        "uint64" => int(false, Some(64)),
        "float32" | "float64" => Under::Float,
        "complex64" | "complex128" => Under::Complex,
        _ => return None,
    })
}

/// `E` in the text `[]E` of a slice type, if that is a plain name or a pointer
/// to one.
fn element(slice: &str) -> Option<Ty<'_>> {
    let text = slice.strip_prefix("[]")?.trim();
    let pointee = text.strip_prefix('*').map(str::trim);
    let name = pointee.unwrap_or(text);
    let plain = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_');
    plain.then_some(match pointee {
        Some(name) => Ty::Pointer(Some(name)),
        None => Ty::Named(name),
    })
}

/// Whether `new` is surely another type than `old`, the element type of a slice,
/// where `user` and `merged` are the package's types on the side that adds
/// calls and in the merge.
fn surely_other<'a>(old: Ty<'a>, new: Ty<'a>, user: &Types<'a>, merged: &Types<'a>) -> bool {
    // Go's own aliases.
    let real = |name| match name {
        "byte" => "uint8",
        "rune" => "int32",
        _ => name,
    };
    let same = match (old, new) {
        (Ty::Named(a), Ty::Named(b)) | (Ty::Pointer(Some(a)), Ty::Pointer(Some(b))) => {
            real(a) == real(b)
        }
        _ => false,
    };
    // Whether the type is shown, also behind a pointer, and is no interface.
    let clear = |ty, types: &Types<'a>| match ty {
        Ty::Pointer(name) => name.is_some_and(|n| under(Ty::Named(n), types).is_some()),
        _ => under(ty, types).is_some(),
    };
    !same && clear(new, merged) && clear(old, user) && clear(old, merged)
}

/// An argument, as far as its text says what it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arg<'a> {
    Str,
    Bool,
    /// Its value, if it could be read.
    Int(Option<i128>),
    /// Whether it has a nonzero fraction, if it is plain (`1.5`, not `1e3`).
    Float(Option<bool>),
    Rune,
    Imaginary,
    /// `T{..}`, with `T` a type of the function's package.
    Literal(&'a str),
    /// `&T{..}`.
    Address(&'a str),
    /// `[]T{..}` or `[]*T{..}`: the type of its elements, with `T` a type of the
    /// function's package or one of Go's own.
    Slice(Ty<'a>),
    Unclear,
}

impl<'a> Arg<'a> {
    /// The name of the type in a composite literal.
    fn type_name(&self) -> Option<&'a str> {
        match *self {
            Arg::Literal(t) | Arg::Address(t) | Arg::Slice(Ty::Named(t)) => Some(t),
            Arg::Slice(Ty::Pointer(t)) => t,
            _ => None,
        }
    }
}

/// Whether a parameter of type `param` takes the argument, where `types` are
/// those of the function's package. `None` if that is unclear.
fn fits<'a>(arg: Arg<'a>, param: Ty<'a>, types: &Types<'a>) -> Option<bool> {
    // Whether the package's type `name` is shown, and is no interface.
    let shown = |name: &str| types.contains_key(name) && under(Ty::Named(name), types).is_some();
    match arg {
        // For a slice, see `Change::refuses`.
        Arg::Unclear | Arg::Slice(_) => None,
        Arg::Literal(t) => match param {
            Ty::Named(u) if u == t => Some(true),
            Ty::Named(u) if types.contains_key(u) => (shown(t) && shown(u)).then_some(false),
            Ty::Named(u) => predeclared(u).map(|_| false),
            Ty::Pointer(_) => Some(false),
            // `type T []int` fits `[]int`.
            Ty::Slice | Ty::Composite | Ty::Unclear => None,
        },
        Arg::Address(t) => match param {
            Ty::Pointer(Some(u)) if u == t => Some(true),
            Ty::Pointer(Some(u)) => (shown(t) && shown(u)).then_some(false),
            // `type U *T` takes `&T{}`.
            Ty::Named(_) | Ty::Slice | Ty::Composite => match under(param, types)? {
                Under::Pointer => None,
                _ => Some(false),
            },
            Ty::Pointer(None) | Ty::Unclear => None,
        },
        _ => constant_fits(arg, under(param, types)?),
    }
}

/// [`fits`] for an untyped literal.
fn constant_fits(arg: Arg, under: Under) -> Option<bool> {
    let (signed, bits) = match under {
        Under::Pointer | Under::Slice | Under::Composite => return Some(false),
        Under::Bool => return Some(arg == Arg::Bool),
        Under::Str => return Some(arg == Arg::Str),
        _ if matches!(arg, Arg::Bool | Arg::Str) => return Some(false),
        Under::Complex if arg == Arg::Imaginary => return Some(true),
        _ if arg == Arg::Imaginary => return None, // `0i` is a number too.
        Under::Float | Under::Complex => {
            return match arg {
                Arg::Int(value) => value.map(|_| true),
                Arg::Float(plain) => plain.map(|_| true),
                Arg::Rune => Some(true),
                _ => None,
            }
        }
        Under::Int { signed, bits } => (signed, bits),
    };
    let value = match arg {
        Arg::Int(value) => value?,
        Arg::Float(fraction) => return fraction?.then_some(false),
        Arg::Rune => return (bits.unwrap_or(32) >= 32).then_some(true),
        _ => return None,
    };
    let holds = |bits: u32| match signed {
        true => (-(1i128 << (bits - 1))..1i128 << (bits - 1)).contains(&value),
        false => (0..1i128 << bits).contains(&value),
    };
    match bits {
        Some(bits) => Some(holds(bits)),
        None if holds(32) => Some(true),
        None if holds(64) => None,
        None => Some(false),
    }
}

/// The value of an integer literal; `None` if it does not fit or is malformed.
fn integer(text: &str) -> Option<i128> {
    let digits = text.replace('_', "").to_ascii_lowercase();
    let (radix, digits) = match digits.strip_prefix('0') {
        None | Some("") => (10, digits.as_str()),
        Some(rest) => match rest.chars().next() {
            Some('x') => (16, rest.get(1..)?),
            Some('o') => (8, rest.get(1..)?),
            Some('b') => (2, rest.get(1..)?),
            _ => (8, rest),
        },
    };
    // `from_str_radix` takes a sign.
    if !digits.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        return None;
    }
    i128::from_str_radix(digits, radix).ok()
}

/// Whether a plain decimal like `1.5` has a nonzero fraction; `None` for one
/// with an exponent, in hexadecimal, or too long to surely fit a `float32`.
fn fraction(text: &str) -> Option<bool> {
    let (whole, rest) = text.split_once('.')?;
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit() || b == b'_');
    (digits(whole) && digits(rest) && whole.len() <= 30)
        .then(|| rest.bytes().any(|b| matches!(b, b'1'..=b'9')))
}

/// What an argument is, where the types of the function's package are written
/// `T`, or `a.T` with `a` the `package`.
fn arg<'a>(node: Node, src: &'a str, package: Option<&str>) -> Arg<'a> {
    let node = unwrapped(node);
    // The name of a type of the function's package.
    let named = |ty: Node| match package {
        None if ty.kind() == "type_identifier" => text(ty, src),
        Some(_) if ty.kind() == "qualified_type" => {
            let name = node_field(ty, "name", src)?;
            (node_field(ty, "package", src) == package).then_some(name)
        }
        _ => None,
    };
    let literal = |node: Node| {
        let ty = node.child_by_field_name("type");
        ty.filter(|_| node.kind() == "composite_literal")
            .and_then(named)
    };
    // The type of the elements of `[]T{..}` or `[]*T{..}`.
    let element = |node: Node| {
        let ty = node.child_by_field_name("type")?;
        let element = ty
            .child_by_field_name("element")
            .filter(|_| ty.kind() == "slice_type")?;
        let pointer = element.kind() == "pointer_type";
        let element = if pointer { only(element)? } else { element };
        // Go's own types have the same name in every package.
        let own = || {
            text(element, src)
                .filter(|n| element.kind() == "type_identifier" && predeclared(n).is_some())
        };
        let name = named(element).or_else(own)?;
        Some(match pointer {
            true => Ty::Pointer(Some(name)),
            false => Ty::Named(name),
        })
    };
    let number = |node: Node, minus: bool| {
        let text = text(node, src).unwrap_or_default();
        match node.kind() {
            "int_literal" => Arg::Int(integer(text).map(|n| if minus { -n } else { n })),
            "float_literal" => Arg::Float(fraction(text)),
            _ => Arg::Unclear,
        }
    };
    match node.kind() {
        "interpreted_string_literal" | "raw_string_literal" => Arg::Str,
        "true" | "false" => Arg::Bool,
        "rune_literal" => Arg::Rune,
        "imaginary_literal" => Arg::Imaginary,
        "unary_expression" => {
            let Some(operand) = node.child_by_field_name("operand").map(unwrapped) else {
                return Arg::Unclear;
            };
            match node_field(node, "operator", src) {
                Some("&") => literal(operand).map_or(Arg::Unclear, Arg::Address),
                Some("-") => number(operand, true),
                Some("+") => number(operand, false),
                _ => Arg::Unclear,
            }
        }
        "composite_literal" => literal(node)
            .map(Arg::Literal)
            .or_else(|| element(node).map(Arg::Slice))
            .unwrap_or(Arg::Unclear),
        _ => number(node, false),
    }
}

// -------------------------------------------------------------- Packages

/// A top-level function: its file, an index, and its parameters; `None` if it
/// is generic, or they are unclear.
struct Func<'a> {
    file: usize,
    params: Option<Params<'a>>,
}

/// The parameters of a function.
struct Params<'a> {
    /// The text and the type of each. For a variadic one the text is `...T`,
    /// and the type is `T`.
    types: Vec<(&'a str, Ty<'a>)>,
    /// Whether the last one is variadic.
    variadic: bool,
}

/// What one version of the merge's files declares in one package.
#[derive(Default)]
struct Pkg<'a> {
    types: Types<'a>,
    funcs: BTreeMap<&'a str, Vec<Func<'a>>>,
}

/// The packages of one directory in version `v`, by name, with only those
/// functions that have one of the `names`. `None` if a file can't be read.
fn packages<'a>(
    files: &[&FileAnalysis<'a>],
    v: usize,
    names: &BTreeSet<&str>,
) -> Option<BTreeMap<&'a str, Pkg<'a>>> {
    let mut pkgs: BTreeMap<&'a str, Pkg<'a>> = BTreeMap::new();
    for (file, f) in files.iter().enumerate() {
        let src = f.src[v];
        let tree = f.tree(v)?;
        let root = tree.root_node();
        let Some(package) = package_name(root, src) else {
            continue; // No such file in this version.
        };
        let pkg = pkgs.entry(package).or_default();
        let clear = !constrained(f);
        for node in children(root) {
            match node.kind() {
                "function_declaration" => {
                    let name = node_field(node, "name", src)?;
                    if names.contains(name) {
                        let params = params(node, src);
                        let all = pkg.funcs.entry(name).or_default();
                        all.push(Func { file, params });
                    }
                }
                "type_declaration" => {
                    for spec in children(node) {
                        let name = node_field(spec, "name", src)?;
                        let plain = spec.kind() == "type_spec"
                            && spec.child_by_field_name("type_parameters").is_none();
                        let is = spec.child_by_field_name("type").filter(|_| plain && clear);
                        let is = is.map_or(Ty::Unclear, |t| ty(t, src));
                        // Declared twice.
                        let twice = |t: &mut Ty| *t = Ty::Unclear;
                        pkg.types.entry(name).and_modify(twice).or_insert(is);
                    }
                }
                _ => {}
            }
        }
    }
    Some(pkgs)
}

/// The parameters of a function. `None` if it is generic, or they are unclear.
fn params<'a>(func: Node, src: &'a str) -> Option<Params<'a>> {
    if func.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let mut types = Vec::new();
    let (mut named, mut unnamed, mut variadic) = (false, false, false);
    for param in children(func.child_by_field_name("parameters")?) {
        if variadic {
            return None; // Only the last one can be.
        }
        let node = param.child_by_field_name("type")?;
        let mut c = param.walk();
        let start = match param.kind() {
            "parameter_declaration" => node.start_byte(),
            "variadic_parameter_declaration" => {
                variadic = true;
                let dots = param.children(&mut c).find(|n| n.kind() == "...")?;
                dots.start_byte()
            }
            _ => return None,
        };
        let is = (src.get(start..node.end_byte())?, ty(node, src));
        let names = param.children_by_field_name("name", &mut c);
        let names = names.filter(|n| n.is_named()).count();
        named |= names > 0;
        unnamed |= names == 0;
        types.extend(std::iter::repeat(is).take(names.max(1)));
    }
    (!(named && unnamed)).then_some(Params { types, variadic })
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

// -------------------------------------------------------------- Calls

/// A call of a function.
struct Call<'a> {
    text: &'a str,
    /// Where it starts, in bytes.
    at: usize,
    /// The name of the import it goes through, and the paths of the imports
    /// that may bind it: several without an alias, as the names of other
    /// packages are not known.
    import: Option<(&'a str, Vec<&'a str>)>,
    args: Vec<Arg<'a>>,
}

/// A parameter whose type one side changed.
struct Param<'p, 'a> {
    index: usize,
    /// The text and the type before, and after.
    old: &'p (&'a str, Ty<'a>),
    new: &'p (&'a str, Ty<'a>),
    /// Whether it changed from `[]T` to `...U`.
    variadic: bool,
    /// `T` for such a change.
    element: Option<Ty<'a>>,
}

/// A function of which one side changed the types of some parameters.
struct Change<'p, 'r, 'f, 'a> {
    dir: &'p str,
    package: &'p str,
    name: &'f str,
    side: MergeSide,
    /// How many parameters it has, and those with another type.
    count: usize,
    params: Vec<Param<'p, 'a>>,
    /// The package's types on the side that adds calls, on the side that
    /// changed the function, and in the merge.
    user: &'p Types<'a>,
    changer: &'p Types<'a>,
    merged: &'p Types<'a>,
    /// Whether another package can call it.
    importable: bool,
    imports: &'p Imports<'r, 'f, 'a>,
}

impl<'p, 'r, 'f, 'a> Change<'p, 'r, 'f, 'a> {
    /// What `candidate` changed in the package `package`; `None` if that is
    /// nothing, or unclear. `own` are the files of the directory, `pkgs` the
    /// four versions of the package.
    fn new(
        dir: &'p str,
        package: &'p str,
        candidate: &Candidate<'f, 'a>,
        own: &[&FileAnalysis<'a>],
        pkgs: [&'p Pkg<'a>; 4],
        imports: &'p Imports<'r, 'f, 'a>,
    ) -> Option<Self> {
        let &Candidate { name, side, .. } = candidate;
        let mut importable = exported(name) && package != "main" && !package.ends_with("_test");
        let mut decl = |pkg: &'p Pkg<'a>| {
            let [func] = pkg.funcs.get(name)?.as_slice() else {
                return None;
            };
            let file = own.get(func.file).filter(|f| !constrained(f))?;
            importable &= !file.path?.ends_with("_test.go");
            func.params.as_ref()
        };
        let base = decl(pkgs[BASE])?;
        let changer = decl(pkgs[side.version()])?;
        let user = decl(pkgs[side.other().version()])?;
        let merged = decl(pkgs[MERGED])?;
        let variadic = merged.variadic;
        if base.variadic || user.variadic || changer.variadic != variadic {
            return None;
        }
        let [base, changer, user, merged] = [base, changer, user, merged].map(|p| &p.types);
        let count = base.len();
        if [changer, user, merged].iter().any(|p| p.len() != count) {
            return None;
        }
        let user_types = &pkgs[side.other().version()].types;
        let merged_types = &pkgs[MERGED].types;
        // `T`, if the change is one from `[]T` to `...T`, or to `...U` with `U`
        // surely another type.
        let spread = |old: &(&'a str, Ty<'a>), new: &(&'a str, Ty<'a>)| {
            let before = old.0.strip_prefix("[]")?.trim();
            if before == new.0.strip_prefix("...")?.trim() {
                return Some(new.1);
            }
            element(old.0).filter(|e| surely_other(*e, new.1, user_types, merged_types))
        };
        let types = base.iter().zip(changer).zip(user.iter().zip(merged));
        let params: Vec<Param> = types
            .enumerate()
            .filter(|(_, ((base, changer), (user, merged)))| {
                base.0 == user.0 && changer.0 == merged.0 && base.0 != changer.0
            })
            .filter_map(|(index, (_, (old, new)))| {
                let element = match variadic {
                    true if index + 1 == count => Some(spread(old, new)?),
                    true => return None,
                    false => None,
                };
                Some(Param {
                    index,
                    old,
                    new,
                    variadic,
                    element,
                })
            })
            .collect();
        (!params.is_empty()).then_some(Change {
            dir,
            package,
            name,
            side,
            count,
            params,
            user: user_types,
            changer: &pkgs[side.version()].types,
            merged: merged_types,
            importable,
            imports,
        })
    }

    /// Report the calls that the other side added to the files `callers`.
    fn judge(&self, callers: &[&FileAnalysis<'a>], out: &mut Vec<Finding>) {
        let found: Vec<Finding> = callers.iter().filter_map(|f| self.judge_file(f)).collect();
        if !found.is_empty() && !self.already_broken() {
            out.extend(found);
        }
    }

    fn judge_file(&self, f: &FileAnalysis<'a>) -> Option<Finding> {
        let from = go_dir(f.path?);
        if skipped_dir(from) || constrained(f) || !(0..4).all(|v| f.tree_ok(v)) {
            return None;
        }
        let bad = |v: usize| -> Option<Vec<(Call<'a>, &Param<'p, 'a>)>> {
            let calls = self.calls(f, v)?.into_iter();
            let bad = calls.filter_map(|c| self.rejected(&c).map(|p| (c, p)));
            // Only now, as this may read files.
            Some(bad.filter(|(c, _)| self.reached_by(c, from)).collect())
        };
        let merged = bad(MERGED)?;
        if merged.is_empty() {
            return None;
        }
        let (base, user) = (bad(BASE)?, bad(self.side.other().version())?);
        if user.len() <= base.len() {
            return None;
        }
        let count = |all: &[(Call, _)], text: &str| all.iter().filter(|c| c.0.text == text).count();
        let (call, param) = merged
            .iter()
            .find(|(c, _)| count(&user, c.text) > count(&base, c.text))?;
        let name = self.name;
        let shown = match (
            call.text.len() > MAX_SHOWN || call.text.contains('\n'),
            &call.import,
        ) {
            (false, _) => call.text.to_string(),
            (true, None) => format!("{name}(...)"),
            (true, Some((package, _))) => format!("{package}.{name}(...)"),
        };
        // The name may be mentioned before the call.
        let line = match param.variadic {
            true => {
                let before = f.src[MERGED].get(..call.at)?;
                format!(" at line {}", before.matches('\n').count() + 1)
            }
            false => String::new(),
        };
        Some(Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::ArityMismatch,
            symbol: name.to_string(),
            side: Some(self.side),
            message: format!(
                "{} changed parameter {} of `{name}` from `{}` to `{}`, but {} added the call \
                 `{shown}`{line}",
                self.side.name(),
                param.index + 1,
                one_line(param.old.0),
                one_line(param.new.0),
                self.side.other().name(),
            ),
        })
    }

    /// The first parameter whose old type takes the call's argument, and whose
    /// new one does not.
    fn rejected(&self, call: &Call<'a>) -> Option<&Param<'p, 'a>> {
        self.params.iter().find(|p| {
            call.args.get(p.index).is_some_and(|&arg| {
                let fitted = match arg {
                    Arg::Slice(e) if p.variadic => {
                        Some(e) == p.element && under(e, self.user).is_some()
                    }
                    _ => fits(arg, p.old.1, self.user) == Some(true),
                };
                fitted && Self::refuses(p, arg, self.merged)
            })
        })
    }

    /// Whether the new type of the parameter surely does not take the argument,
    /// where `types` are those of the function's package.
    fn refuses(p: &Param<'p, 'a>, arg: Arg<'a>, types: &Types<'a>) -> bool {
        match arg {
            // An interface takes any slice as one value, and a slice type like
            // `type T []T` may. Nothing else takes one, whatever its elements.
            Arg::Slice(_) if p.variadic => under(p.new.1, types).is_some_and(|u| u != Under::Slice),
            _ => fits(arg, p.new.1, types) == Some(false),
        }
    }

    /// Whether the side that changed the function has a call that its own type
    /// rejects, or a file that may have one and can't be read.
    fn already_broken(&self) -> bool {
        let v = self.side.version();
        // A Go file that could not be analyzed; one of the package itself was
        // ruled out before.
        let unread = |t: &&str| calls_in(t, self.name, true) && t.lines().any(is_clause);
        if self.importable && self.imports.opaque.iter().any(unread) {
            return true;
        }
        go_files(self.imports.files).any(|(from, f)| {
            if skipped_dir(from)
                || !calls_in(f.src[v], self.name, from != self.dir)
                || (from != self.dir && !self.importable)
            {
                return false;
            }
            let Some(calls) = self.calls(f, v).filter(|_| f.tree_ok(v)) else {
                return true;
            };
            calls.iter().any(|call| {
                self.params.iter().any(|p| {
                    let arg = call.args.get(p.index);
                    arg.is_some_and(|&arg| Self::refuses(p, arg, self.changer))
                }) && self.reached_by(call, from)
            })
        })
    }

    /// Whether the call, in a file in the directory `from`, is in the
    /// function's package or goes through an import that surely leads there.
    fn reached_by(&self, call: &Call, from: &str) -> bool {
        call.import.as_ref().map_or(true, |(_, paths)| {
            let mut paths = paths.iter();
            paths.any(|path| self.imports.leads(path, self.dir, from))
        })
    }

    /// The calls of the function in version `v` of a file that have an argument
    /// for each parameter. Where an import leads is not looked at yet. `None`
    /// without a tree.
    fn calls(&self, f: &FileAnalysis<'a>, v: usize) -> Option<Vec<Call<'a>>> {
        let src = f.src[v];
        if !src.contains(self.name) {
            return Some(Vec::new());
        }
        let tree = f.tree(v)?;
        let Some(package) = package_name(tree.root_node(), src) else {
            return Some(Vec::new()); // No such file in this version.
        };
        let own = package == self.package && f.path.map(go_dir) == Some(self.dir);
        if !own && !self.importable {
            return Some(Vec::new());
        }
        // The local name, if it is written, and the path.
        let mut imports: Vec<(Option<&str>, &str)> = Vec::new();
        // The names of type parameters, which `GoUses` leaves out.
        let mut type_params: BTreeSet<&str> = BTreeSet::new();
        let mut found: Vec<Call> = Vec::new();
        walk(&tree, |node| match node.kind() {
            "import_spec" if !own => {
                if let Some(path) = node_field(node, "path", src) {
                    let path = path.trim_matches(['"', '`']);
                    imports.push((node_field(node, "name", src), path));
                }
            }
            "type_parameter_declaration" => {
                let mut c = node.walk();
                let names = node.children_by_field_name("name", &mut c);
                type_params.extend(names.filter_map(|n| text(n, src)));
            }
            // The arguments of `func (b *Box[T])` are type parameters.
            "type_arguments" if in_receiver(node) => {
                let mut todo = children(node);
                while let Some(n) = todo.pop() {
                    if n.kind() == "type_identifier" {
                        type_params.extend(text(n, src));
                    }
                    todo.extend(children(n));
                }
            }
            "call_expression" => {
                let call = self.call(node, src, own);
                found.extend(call);
            }
            _ => {}
        });
        if found.is_empty() {
            return Some(Vec::new());
        }
        let scan = GoUses::new(&tree, src, "");
        let hidden = |at: usize, name: &str| {
            let bindings = scan.bindings.get(name).into_iter().flatten();
            let mut local = bindings.filter(|b| b.range != (0..src.len()));
            type_params.contains(name) || local.any(|b| b.range.contains(&at))
        };
        let clear = |mut call: Call<'a>| {
            let at = call.at;
            match &mut call.import {
                None => {
                    if hidden(at, self.name) {
                        return None;
                    }
                    for arg in &mut call.args {
                        if arg.type_name().is_some_and(|t| hidden(at, t)) {
                            *arg = Arg::Unclear;
                        }
                    }
                }
                Some((package, paths)) => {
                    if hidden(at, package) {
                        return None;
                    }
                    // Whether `int` may not be Go's own here, or in the package.
                    let other = |t: &str| {
                        let declared = [self.user, self.changer, self.merged];
                        !exported(t)
                            && (hidden(at, t)
                                || scan.bindings.contains_key(t)
                                || declared.iter().any(|types| types.contains_key(t)))
                    };
                    for arg in &mut call.args {
                        if matches!(arg, Arg::Slice(_)) && arg.type_name().is_some_and(other) {
                            *arg = Arg::Unclear;
                        }
                    }
                    let named = |name| imports.iter().filter(move |i| i.0 == name).map(|i| i.1);
                    paths.extend(named(Some(*package)));
                    if paths.is_empty() && *package == self.package {
                        paths.extend(named(None));
                    }
                }
            }
            Some(call)
        };
        Some(found.into_iter().filter_map(clear).collect())
    }

    /// The call `F(..)`, or `a.F(..)` unless the file is in the function's `own`
    /// package, still without the paths of the import.
    fn call(&self, node: Node, src: &'a str, own: bool) -> Option<Call<'a>> {
        let func = node.child_by_field_name("function")?;
        if node.child_by_field_name("type_arguments").is_some() {
            return None;
        }
        let (name, package) = match func.kind() {
            "identifier" if own => (text(func, src)?, None),
            "selector_expression" if !own => {
                let operand = func.child_by_field_name("operand")?;
                if operand.kind() != "identifier" {
                    return None;
                }
                (node_field(func, "field", src)?, Some(text(operand, src)?))
            }
            _ => return None,
        };
        let args = children(node.child_by_field_name("arguments")?);
        if name != self.name
            || args.len() != self.count
            || args.iter().any(|a| a.kind() == "variadic_argument")
        {
            return None;
        }
        Some(Call {
            text: text(node, src)?,
            at: node.start_byte(),
            import: package.map(|p| (p, Vec::new())),
            args: args.into_iter().map(|a| arg(a, src, package)).collect(),
        })
    }
}

/// The text of a type on one line.
fn one_line(ty: &str) -> String {
    ty.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether the node is in the receiver of a method.
fn in_receiver(node: Node) -> bool {
    let mut at = node;
    while let Some(parent) = at.parent() {
        if parent.kind() == "method_declaration" {
            return parent.child_by_field_name("receiver") == Some(at);
        }
        if parent.kind() == "block" {
            return false;
        }
        at = parent;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    #[test]
    fn the_types_of_parameters_are_seen_in_the_text() {
        for (list, want) in [
            ("", &[][..]),
            ("n int", &["int"]),
            ("a, b int", &["int", "int"]),
            ("a int, b *T,\n", &["int", "*T"]),
            ("int, string", &["int", "string"]),
            ("chan int, map[a]b", &["chan int", "map[a]b"]),
            ("f func(a, b int) int, é T", &["func(a, b int) int", "T"]),
            ("s struct{ a, b int }", &["struct{ a, b int }"]),
            ("n ...int", &["...int"]),
            (")]}", &[")]}"]),
        ] {
            assert_eq!(types_in(list), want, "{list:?}");
        }
        for (text, name, want) in [
            ("func F(n int) {}", "F", Some("n int")),
            (
                "// func G() F(\nfunc F(f func(int)) {}",
                "F",
                Some("f func(int)"),
            ),
            ("func F[T any](t T) {}", "F", None),
            ("func FF(n int) {}", "F", None),
            ("func F(n", "F", None),
            ("é", "F", None),
            ("", "F", None),
        ] {
            assert_eq!(parameters(text, name), want, "{text:?}");
        }
    }

    #[test]
    fn numbers_are_read() {
        for (text, want) in [
            ("0", Some(0)),
            ("1_000", Some(1000)),
            ("0x_fF", Some(255)),
            ("0B11", Some(3)),
            ("0o17", Some(15)),
            ("017", Some(15)),
            ("08", None),
            ("0x", None),
            ("0x-1", None),
            ("", None),
            ("é", None),
            ("0é", None),
            ("999999999999999999999999999999999999999999", None),
        ] {
            assert_eq!(integer(text), want, "{text:?}");
        }
        for (text, want) in [
            ("1.5", Some(true)),
            (".5", Some(true)),
            ("1.", Some(false)),
            ("1.0_0", Some(false)),
            ("1e3", None),
            ("1.5e1", None),
            ("0x1.8p1", None),
            ("1234567890123456789012345678901.5", None),
            ("", None),
            ("é.é", None),
        ] {
            assert_eq!(fraction(text), want, "{text:?}");
        }
    }

    /// Only `Change::refuses` judges a slice literal.
    #[test]
    fn a_slice_literal_is_unclear_for_every_parameter() {
        let types: Types = [
            ("T", Ty::Slice),
            ("S", Ty::Composite),
            ("Row", Ty::Named("T")),
        ]
        .into_iter()
        .collect();
        for name in ["T", "Row"] {
            assert_eq!(under(Ty::Named(name), &types), Some(Under::Slice), "{name}");
        }
        assert_eq!(under(Ty::Slice, &types), Some(Under::Slice));
        for element in [Ty::Named("int"), Ty::Named("T"), Ty::Pointer(Some("S"))] {
            for param in [
                Ty::Named("int"),
                Ty::Named("string"),
                Ty::Named("T"),
                Ty::Named("S"),
                Ty::Named("Lost"),
                Ty::Pointer(Some("S")),
                Ty::Pointer(None),
                Ty::Slice,
                Ty::Composite,
                Ty::Unclear,
            ] {
                let fit = fits(Arg::Slice(element), param, &types);
                assert_eq!(fit, None, "{element:?} {param:?}");
            }
        }
    }

    /// Go's compiler agrees with every `Some` here.
    #[test]
    fn an_argument_fits_a_type_or_not() {
        use Ty::{Composite, Named, Pointer, Unclear};
        let types: Types = [
            ("T", Composite),
            ("U", Composite),
            ("ID", Named("int")),
            ("Deep", Named("ID")),
            ("P", Pointer(Some("T"))),
            ("I", Unclear),
            ("Loop", Named("Loop")),
            ("Lost", Named("Elsewhere")),
        ]
        .into_iter()
        .collect();
        let int = |n| Arg::Int(Some(n));
        const FITS: Option<bool> = Some(true);
        const NOT: Option<bool> = Some(false);
        let i32_max = i128::from(i32::MAX);
        for (arg, param, want) in [
            (Arg::Str, Named("string"), FITS),
            (Arg::Str, Named("int"), NOT),
            (Arg::Str, Named("bool"), NOT),
            (Arg::Str, Named("complex64"), NOT),
            (Arg::Str, Composite, NOT),
            (Arg::Str, Named("any"), None),
            (Arg::Str, Named("I"), None),
            (Arg::Str, Named("Lost"), None),
            (Arg::Str, Named("Loop"), None),
            (Arg::Bool, Named("bool"), FITS),
            (Arg::Bool, Named("string"), NOT),
            (Arg::Bool, Named("float32"), NOT),
            (int(1), Named("Deep"), FITS),
            (int(1), Named("string"), NOT),
            (int(1), Named("P"), NOT),
            (int(1), Pointer(None), NOT),
            (int(127), Named("int8"), FITS),
            (int(128), Named("int8"), NOT),
            (int(-128), Named("int8"), FITS),
            (int(-129), Named("int8"), NOT),
            (int(256), Named("byte"), NOT),
            (int(-1), Named("uint64"), NOT),
            (int(1 << 63), Named("uint64"), FITS),
            (int(1 << 63), Named("int64"), NOT),
            (int(i32_max), Named("int"), FITS),
            (int(i32_max + 1), Named("int"), None),
            (int(1 << 64), Named("int"), NOT),
            (int(-1), Named("uint"), NOT),
            (int(1 << 32), Named("uintptr"), None),
            (int(1), Named("float32"), FITS),
            (int(1), Named("complex128"), FITS),
            (Arg::Int(None), Named("int"), None),
            (Arg::Int(None), Named("string"), NOT),
            (Arg::Float(Some(true)), Named("float64"), FITS),
            (Arg::Float(Some(true)), Named("int"), NOT),
            (Arg::Float(Some(false)), Named("int"), None),
            (Arg::Float(None), Named("float32"), None),
            (Arg::Float(None), Named("int"), None),
            (Arg::Float(None), Named("string"), NOT),
            (Arg::Rune, Named("rune"), FITS),
            (Arg::Rune, Named("int"), FITS),
            (Arg::Rune, Named("byte"), None),
            (Arg::Rune, Named("string"), NOT),
            (Arg::Imaginary, Named("complex64"), FITS),
            (Arg::Imaginary, Named("int"), None),
            (Arg::Imaginary, Named("bool"), NOT),
            (Arg::Literal("T"), Named("T"), FITS),
            (Arg::Literal("T"), Pointer(Some("T")), NOT),
            (Arg::Literal("T"), Named("U"), NOT),
            (Arg::Literal("T"), Named("P"), NOT),
            (Arg::Literal("T"), Named("int"), NOT),
            (Arg::Literal("T"), Named("any"), None),
            (Arg::Literal("T"), Named("I"), None),
            (Arg::Literal("X"), Named("X"), FITS),
            (Arg::Literal("X"), Named("U"), None),
            (Arg::Literal("T"), Composite, None),
            (Arg::Address("T"), Pointer(Some("T")), FITS),
            (Arg::Address("T"), Pointer(Some("U")), NOT),
            (Arg::Address("X"), Pointer(Some("U")), None),
            (Arg::Address("T"), Named("T"), NOT),
            (Arg::Address("T"), Named("string"), NOT),
            (Arg::Address("T"), Composite, NOT),
            (Arg::Address("T"), Named("P"), None),
            (Arg::Address("T"), Named("X"), None),
            (Arg::Address("T"), Named("I"), None),
            (Arg::Address("T"), Pointer(None), None),
            (Arg::Unclear, Named("int"), None),
        ] {
            assert_eq!(fits(arg, param, &types), want, "{arg:?} as {param:?}");
        }
        // A package may have a `string` of its own.
        let own: Types = [("string", Named("int"))].into_iter().collect();
        assert_eq!(fits(Arg::Str, Named("string"), &own), NOT);
    }

    #[test]
    fn the_module_line_of_a_go_mod_is_read() {
        for (text, want) in [
            ("module t\n\ngo 1.21\n", Some("t")),
            ("// A comment.\n\nmodule \"t/x\" // it\n", Some("t/x")),
            ("go 1.21\nmodule t\n", None),
            ("module \"x\" {\n}\n", None),
            ("modules t\n", None),
            ("module", None),
            ("é", None),
            ("", None),
        ] {
            assert_eq!(module_line(text), want, "{text:?}");
        }
    }

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(paths: [&str; 2], files: [[&str; 4]; 2]) -> (usize, bool) {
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
        let peak = reparsed::peak_of(|| run(&files, &[], None, &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_a_parameter_got_another_type() {
        const INT: &str = "package a\n\n// F does it.\nfunc F(n int) {}\n";
        let string = INT.replace("n int", "n string");
        let body = INT.replace("{}", "{ _ = n }");
        let renamed = INT.replace("n int", "m int");
        let more = INT.replace("n int", "n string, m int");
        let changed = [INT, &string, INT, &string];
        for (path, call, other) in [
            (
                "a/b.go",
                "package a\n\nfunc g() { F(1) }\n",
                "package a\n\nfunc g() { G(1); xF(1); _ = F }\n",
            ),
            (
                "b/b.go",
                "package b\n\nimport \"t/a\"\n\nfunc g() { a.F(1) }\n",
                "package b\n\nimport \"t/a\"\n\nfunc g() { a.G(1); F(1); _ = a.F }\n",
            ),
        ] {
            let cost = |files| cost(["a/a.go", path], files);
            let used = ["", "", call, call];
            assert_eq!(cost([changed, used]), (1, true), "{path}");
            for (name, files) in [
                ("an edited body", [[INT, &body, INT, &body], used]),
                ("another name", [[INT, &renamed, INT, &renamed], used]),
                ("another parameter", [[INT, &more, INT, &more], used]),
                ("a new function", [["", INT, "", INT], used]),
                ("no call added", [changed, ["", "", other, other]]),
                ("a call in base", [changed, [call; 4]]),
                ("a call on the same side", [changed, ["", call, "", call]]),
            ] {
                assert_eq!(cost(files), (0, false), "{path}: {name}");
            }
        }
    }
}
