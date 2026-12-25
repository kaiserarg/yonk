//! Part of check 1, [`FindingKind::BrokenReference`]: one side turns a Go
//! function into a method (`func Load(c C)` to `func (c C) Load()`) or a
//! method into a function, and the other adds a call written for the old
//! form. Git merges this cleanly, but the result does not compile.
//!
//! # What counts
//!
//! In one package (a directory and a package name) of the merge's files, the
//! old form must be declared once in base and on the side that adds the call,
//! the new form once on the other side and in the merge, and neither anywhere
//! else. The function must take the method's type, `C` or `*C`, and nothing
//! else in the merged package may have the function's name. The side that
//! made the change must have no call of the old form left, or it was broken
//! before the merge.
//!
//! - *Function to method*: a call `Load(..)` counts unless the file gives
//!   `Load` to something else where the call is.
//! - *Method to function*: a call `v.Load(..)` counts if `v` is a parameter,
//!   receiver, named result or local variable whose type `C` or `*C` is
//!   written where it is declared. `C` must be declared in the merge's files,
//!   without embedded fields (one could promote another `Load`).
//!
//! Missed on purpose: calls from other packages (`a.Load(c)`), functions used
//! as values, method expressions (`C.Load`), receivers of unknown type (a
//! field, a call result, a package-level variable), functions named like a
//! builtin, and packages with build constraints or files that can't be read
//! where they matter.
//!
//! # Cost
//!
//! A look at the names that changed Go files define. Trees are read only when
//! one side converted a function or method and the other side changed a file
//! that has its name; then only those of the files in that directory that have
//! the names involved, each distinct version once.

use super::{
    arity::GoModules, count, fields::go_struct_members, go_dir, mentions, node_field,
    strip_dup_suffix, walk, FileAnalysis, Finding, FindingKind, GoUses, MergeSide, BASE, MERGED,
    OURS, THEIRS,
};
use crate::entity::EntityKind;
use crate::Language;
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

/// What a side did to a definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Change {
    ToMethod,
    ToFunc,
}

/// A name whose definition `side` seems to have converted, and the types that
/// have the method before or after.
struct Candidate<'a> {
    name: &'a str,
    side: MergeSide,
    change: Change,
    types: BTreeSet<&'a str>,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    _modules: &GoModules,
    out: &mut Vec<Finding>,
) {
    let mut dirs: BTreeMap<&str, Vec<&FileAnalysis>> = BTreeMap::new();
    for f in files.iter().filter(|f| f.lang == Language::Go) {
        if let Some(path) = f.path {
            dirs.entry(go_dir(path)).or_default().push(f);
        }
    }
    for (dir, files) in dirs {
        let candidates = candidates(&files);
        // A file that can't be read may declare anything.
        if candidates.is_empty()
            || skipped_dir(dir)
            || !files.iter().all(|f| (0..4).all(|v| f.tree_ok(v)))
        {
            continue;
        }
        let mut names: BTreeSet<&str> = BTreeSet::new();
        for c in &candidates {
            names.insert(c.name);
            if c.change == Change::ToFunc {
                names.extend(&c.types);
            }
        }
        let facts: Option<Vec<Versions>> = files.iter().map(|f| read(f, &names)).collect();
        let Some(facts) = facts else { continue };
        let package = Package {
            files: &files,
            facts: &facts,
        };
        for c in &candidates {
            // `None` means something is unclear: report nothing.
            let _ = package.judge(c, opaque, out);
        }
    }
}

/// The conversions in one directory, when the other side changed a file that
/// has the name. Reads no tree.
fn candidates<'f>(files: &[&'f FileAnalysis]) -> Vec<Candidate<'f>> {
    let mut found: BTreeMap<(&str, MergeSide, Change), BTreeSet<&str>> = BTreeMap::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        let total = |v: usize, name: &str| files.iter().map(|f| count(&f.defs[v], name)).sum();
        // How often the name is defined in base, on both sides and in the merge.
        let totals = |name: &str| -> [usize; 4] {
            [
                total(BASE, name),
                total(y, name),
                total(x, name),
                total(MERGED, name),
            ]
        };
        let gone = |name: &str| totals(name) == [1, 1, 0, 0];
        let came = |name: &str| totals(name) == [0, 0, 1, 1];
        let changed = || files.iter().filter(|f| f.src[x] != f.src[BASE]);
        for f in changed() {
            for (kind, full) in definitions(f, x) {
                if count(&f.defs[BASE], full) > 0 {
                    continue;
                }
                let method = (kind == EntityKind::Method)
                    .then(|| full.split_once('.'))
                    .flatten();
                if let Some((ty, name)) = method {
                    if gone(name) && came(full) {
                        let types = found.entry((name, side, Change::ToMethod)).or_default();
                        types.insert(ty);
                    }
                } else if kind == EntityKind::Function && came(full) {
                    for (kind, old) in changed().flat_map(|f| definitions(f, BASE)) {
                        let Some((ty, name)) = old.split_once('.') else {
                            continue;
                        };
                        if kind == EntityKind::Method && name == full && gone(old) {
                            let types = found.entry((name, side, Change::ToFunc)).or_default();
                            types.insert(ty);
                        }
                    }
                }
            }
        }
    }
    found
        .into_iter()
        .filter(|((name, side, _), _)| {
            let y = side.other().version();
            !SKIPPED.split(' ').any(|s| s == *name)
                && files.iter().any(|f| {
                    f.src[y] != f.src[BASE]
                        && mentions(f.src[y], name)
                        && mentions(f.src[MERGED], name)
                })
        })
        .map(|((name, side, change), types)| Candidate {
            name,
            side,
            change,
            types,
        })
        .collect()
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

    /// The one file that defines the entity in version `v`: its index and
    /// facts. `None` if some builds leave it out.
    fn defined(&self, v: usize, name: &str) -> Option<(usize, &Facts<'a>)> {
        let i = self
            .files
            .iter()
            .position(|f| count(&f.defs[v], name) > 0)?;
        if constrained(self.files.get(i)?) {
            return None;
        }
        Some((i, self.facts.get(i)?[v].as_deref()?))
    }

    /// Report the calls that `c` breaks, once per file.
    fn judge(&self, c: &Candidate, opaque: &[&str], out: &mut Vec<Finding>) -> Option<()> {
        let (x, y) = (c.side.version(), c.side.other().version());
        let name = c.name;
        let func_in = match c.change {
            Change::ToMethod => BASE,
            Change::ToFunc => x,
        };
        // The one type that the function takes and that has the method.
        let (_, facts) = self.defined(func_in, name)?;
        let package = facts.package;
        let takes = facts.takes.get(name)?;
        let mut types = c.types.iter().filter(|t| takes.contains(*t));
        let (Some(&ty), None) = (types.next(), types.next()) else {
            return None;
        };
        let method = format!("{ty}.{name}");
        let (old, new) = match c.change {
            Change::ToMethod => (name, method.as_str()),
            Change::ToFunc => (method.as_str(), name),
        };
        for (v, entity) in [(BASE, old), (y, old), (x, new), (MERGED, new)] {
            if self.defined(v, entity)?.1.package != package {
                return None;
            }
        }
        let of = |v: usize| (0..self.files.len()).filter_map(move |i| self.at(i, v, package));
        let declared_again = of(MERGED).any(|f| {
            let bound = f.uses.bindings.get(name);
            bound.is_some_and(|all| all.iter().any(|b| b.range.start == 0))
        });
        if declared_again
            || opaque.iter().any(|t| in_package(t, package))
            || (c.change == Change::ToFunc
                && !(0..4).all(|v| self.known_type(ty, name, v, package)))
        {
            return None;
        }
        let calls = |f: &Facts<'a>| match c.change {
            Change::ToMethod => f.function_calls(name),
            Change::ToFunc => f.method_calls(name, ty),
        };
        for f in of(x) {
            if !calls(f)?.is_empty() {
                return None;
            }
        }
        for (i, f) in self.files.iter().enumerate() {
            let (Some(merged), Some(user)) = (self.at(i, MERGED, package), self.at(i, y, package))
            else {
                continue;
            };
            let base = match self.facts.get(i)?[BASE].as_deref() {
                Some(base) => calls(base),
                None => Some(Vec::new()),
            };
            let (Some(merged), Some(user), Some(base)) = (calls(merged), calls(user), base) else {
                continue;
            };
            let times = |all: &[String], call: &String| all.iter().filter(|c| *c == call).count();
            let added = merged
                .iter()
                .find(|call| times(&user, call) > times(&base, call));
            let Some(call) = added.filter(|_| user.len() > base.len() && !constrained(f)) else {
                continue;
            };
            let reported = out.iter().any(|o| {
                o.kind != FindingKind::BothEdited && o.path.as_deref() == f.path && o.symbol == name
            });
            if reported {
                continue;
            }
            let did = match c.change {
                Change::ToMethod => format!("made `{name}` a method of `{ty}`"),
                Change::ToFunc => format!("made the method `{method}` a function"),
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: name.to_string(),
                side: Some(c.side),
                message: format!(
                    "{} {did}, but {} added a call `{call}`",
                    c.side.name(),
                    c.side.other().name(),
                ),
            });
        }
        Some(())
    }

    /// Whether version `v` of the package declares the type `ty` once, for
    /// every build, and it can have no member `name` but a method of its own.
    fn known_type(&self, ty: &str, name: &str, v: usize, package: &str) -> bool {
        let mut decls = self.files.iter().enumerate().flat_map(|(i, f)| {
            let facts = self.at(i, v, package);
            let decls = facts.and_then(|facts| facts.types.get(ty));
            decls.into_iter().flatten().map(move |d| (f, d))
        });
        match (decls.next(), decls.next()) {
            (Some((f, Some(fields))), None) => !fields.contains(&name) && !constrained(f),
            _ => false,
        }
    }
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

/// A call `name(..)`, or `on.name(..)` on a plain identifier.
struct Call<'a> {
    on: Option<&'a str>,
    name: &'a str,
    at: usize,
    text: &'a str,
}

/// What one version of a file says, apart from any tree.
struct Facts<'a> {
    package: &'a str,
    /// What the file binds, and where.
    uses: GoUses<'a>,
    /// The type `T` of the bindings in `uses` that are written as a `T` or
    /// `*T`, by name and start of the range.
    typed: HashMap<(&'a str, usize), &'a str>,
    /// The calls of the wanted names.
    calls: Vec<Call<'a>>,
    /// The functions with a wanted name: the types `T` of their parameters
    /// that are a `T` or `*T`.
    takes: HashMap<&'a str, Vec<&'a str>>,
    /// The package-level types: their field names, or `None` for one that may
    /// have members of another type, or is generic.
    types: HashMap<&'a str, Vec<Option<Vec<&'a str>>>>,
    type_identifiers: HashSet<&'a str>,
    type_parameters: HashSet<&'a str>,
    /// The type arguments of the methods' receivers, which bind names too:
    /// `[K, V]` of `func (m *Map[K, V])`.
    receiver_arguments: Vec<&'a str>,
    dot_import: bool,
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
            calls: Vec::new(),
            takes: HashMap::new(),
            types: HashMap::new(),
            type_identifiers: HashSet::new(),
            type_parameters: HashSet::new(),
            receiver_arguments: Vec::new(),
            dot_import: false,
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
                "function_declaration" => {
                    if let Some(name) = node_field(decl, "name", src).filter(|n| names.contains(n))
                    {
                        facts.takes.insert(name, parameter_types(decl, src));
                    }
                }
                _ => {}
            }
        }
        walk(&tree, |node| match node.kind() {
            "call_expression" => {
                let call = called(node, src).filter(|c| names.contains(c.name));
                facts.calls.extend(call);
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
                    facts.typed.insert((name, node.end_byte()), ty);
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

    /// The calls of the package's function `name`. `None` if the file may
    /// give the name to something else.
    fn function_calls(&self, name: &str) -> Option<Vec<String>> {
        if self.dot_import
            || self.uses.imports.contains_key(name)
            || self.type_identifiers.contains(name)
            || self.type_parameters.contains(name)
        {
            return None;
        }
        let bound = self.uses.bindings.get(name).map_or(&[][..], Vec::as_slice);
        Some(self.texts(|c| {
            c.on.is_none() && c.name == name && !bound.iter().any(|b| b.range.contains(&c.at))
        }))
    }

    /// The calls of the method `name` on variables of the package's type
    /// `ty`. `None` if the file gives `ty` to something else.
    fn method_calls(&self, name: &str, ty: &str) -> Option<Vec<String>> {
        let bound = self.uses.bindings.get(ty);
        if bound.is_some_and(|all| all.iter().any(|b| b.range.start != 0))
            || self.uses.imports.contains_key(ty)
            || self.type_parameters.contains(ty)
            || self
                .receiver_arguments
                .iter()
                .any(|args| mentions(args, ty))
        {
            return None;
        }
        Some(self.texts(|c| c.name == name && self.type_of(c) == Some(ty)))
    }

    /// The type of the variable that `call` is on, if it is written.
    fn type_of(&self, call: &Call<'a>) -> Option<&'a str> {
        let on = call.on?;
        let start = self
            .uses
            .bindings
            .get(on)?
            .iter()
            .filter(|b| b.range.contains(&call.at))
            .map(|b| b.range.start)
            .max()?;
        self.typed.get(&(on, start)).copied()
    }

    /// The texts of the calls that `keep` picks, each on one line.
    fn texts(&self, keep: impl Fn(&Call<'a>) -> bool) -> Vec<String> {
        self.calls
            .iter()
            .filter(|c| keep(c))
            .map(|c| c.text.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect()
    }
}

/// The call of a plain name, or of a member of one.
fn called<'a>(node: Node, src: &'a str) -> Option<Call<'a>> {
    let function = node.child_by_field_name("function")?;
    let (on, name) = match function.kind() {
        "identifier" => (None, src.get(function.byte_range())?),
        "selector_expression" => {
            let on = function.child_by_field_name("operand")?;
            if on.kind() != "identifier" {
                return None;
            }
            let name = node_field(function, "field", src)?;
            (Some(src.get(on.byte_range())?), name)
        }
        _ => return None,
    };
    Some(Call {
        on,
        name,
        at: node.start_byte(),
        text: src.get(node.byte_range())?,
    })
}

/// `T` for the type `T` or `*T`, where `T` is a plain name.
fn type_name<'a>(ty: Node, src: &'a str) -> Option<&'a str> {
    let ty = match ty.kind() {
        "pointer_type" => *children(ty).first()?,
        _ => ty,
    };
    (ty.kind() == "type_identifier")
        .then(|| src.get(ty.byte_range()))
        .flatten()
}

/// The types `T` of a function's parameters that are a `T` or `*T`, without
/// its type parameters.
fn parameter_types<'a>(function: Node, src: &'a str) -> Vec<&'a str> {
    let mut own = Vec::new();
    let list = function.child_by_field_name("type_parameters");
    for p in list.map(children).unwrap_or_default() {
        let mut c = p.walk();
        let names = p.children_by_field_name("name", &mut c);
        own.extend(names.filter_map(|n| src.get(n.byte_range())));
    }
    let list = function.child_by_field_name("parameters");
    list.map(children)
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.kind() == "parameter_declaration")
        .filter_map(|p| type_name(p.child_by_field_name("type")?, src))
        .filter(|t| !own.contains(t))
        .collect()
}

/// The name and type `T` of `v := T{..}`, `v := &T{..}` or `v := new(T)`.
fn typed_value<'a>(node: Node, src: &'a str) -> Option<(&'a str, &'a str)> {
    let only = |field: &str| match children(node.child_by_field_name(field)?).as_slice() {
        [one] => Some(*one),
        _ => None,
    };
    let (name, mut value) = (only("left")?, only("right")?);
    if value.kind() == "call_expression" {
        if node_field(value, "function", src) != Some("new") {
            return None;
        }
        let args = children(value.child_by_field_name("arguments")?);
        let ty = args.first().filter(|t| t.kind() == "type_identifier")?;
        return Some((src.get(name.byte_range())?, src.get(ty.byte_range())?));
    }
    if value.kind() == "unary_expression" && node_field(value, "operator", src) == Some("&") {
        value = value.child_by_field_name("operand")?;
    }
    if value.kind() != "composite_literal" {
        return None;
    }
    let ty = value.child_by_field_name("type")?;
    (ty.kind() == "type_identifier")
        .then(|| Some((src.get(name.byte_range())?, src.get(ty.byte_range())?)))
        .flatten()
}

/// The field names of a type that is written out, none for one that is no
/// struct. `None` for an alias, a generic type, a struct that embeds another
/// type, and anything that may get its members elsewhere.
fn field_names<'a>(spec: Node, src: &'a str) -> Option<Vec<&'a str>> {
    if spec.kind() != "type_spec" || spec.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let ty = spec.child_by_field_name("type")?;
    match ty.kind() {
        "struct_type" => children(ty)
            .into_iter()
            .flat_map(|list| go_struct_members(list, src))
            .map(|f| f.name.filter(|_| !f.embedded))
            .collect(),
        "map_type" | "slice_type" | "array_type" | "function_type" | "channel_type" => {
            Some(Vec::new())
        }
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
        let peak = reparsed::peak_of(|| run(&files, &[], &Default::default(), &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_a_conversion() {
        const FUNC: &str = "package a\n\ntype C struct{}\n\nfunc Load(c C) int { return 1 }\n";
        const METHOD: &str = "package a\n\ntype C struct{}\n\nfunc (c C) Load() int { return 1 }\n";
        const EDITED: &str = "package a\n\ntype C struct{}\n\nfunc Load(c C) int { return 2 }\n";
        const BOTH: &str = "package a\n\ntype C struct{}\n\nfunc Load(c C) int { return 1 }\n\n\
             func (c C) Load() int { return 1 }\n";
        const NEITHER: &str = "package a\n\ntype C struct{}\n";
        const CALL: &str = "package a\n\nfunc use(c C) int { return Load(c) }\n";
        const METHOD_CALL: &str = "package a\n\nfunc use(c C) int { return c.Load() }\n";
        const OTHER: &str = "package a\n\nfunc use(c C) int { return 1 }\n";
        let ours = |base, ours| [base, ours, base, ours];
        let added = |text| ["", "", text, text];
        for (name, files, want) in [
            ("to method", [ours(FUNC, METHOD), added(CALL)], (1, true)),
            (
                "to function",
                [ours(METHOD, FUNC), added(METHOD_CALL)],
                (1, true),
            ),
            ("a body edit", [ours(FUNC, EDITED), added(CALL)], (0, false)),
            ("a new method", [ours(FUNC, BOTH), added(CALL)], (0, false)),
            (
                "a deleted function",
                [ours(FUNC, NEITHER), added(CALL)],
                (0, false),
            ),
            (
                "no use of the name",
                [ours(FUNC, METHOD), added(OTHER)],
                (0, false),
            ),
            (
                "no use of the method's name",
                [ours(METHOD, FUNC), added(OTHER)],
                (0, false),
            ),
        ] {
            assert_eq!(cost(&files), want, "{name}");
        }
    }
}
