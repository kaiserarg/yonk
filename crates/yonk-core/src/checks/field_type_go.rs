//! A Go operator between a struct field and a literal, after the other side
//! changed the field to another basic type: one side turns `N int` of `T` into
//! `N string`, and the other adds `t.N + 1`. Git merges this cleanly, but the
//! result does not compile.
//!
//! # What counts
//!
//! The types fall into three classes: numbers, `string` and `bool`. In one
//! package (a directory and a package name) of the merge's files, the field
//! must be of one class in base and on the side that adds the use, and of
//! another on the other side and in the merge. Its type is a basic one, or a
//! type that the package declares in the merge's files and that leads to a
//! basic one (`type ID string`).
//!
//! A use is a binary expression of any operator whose operands are `t.N` and a
//! literal of the old class, each with or without parentheses. `t` must be a
//! parameter, receiver, named result or local variable whose type `T` or `*T`
//! is written where it is declared. The side that changed the field must have
//! no such use left, or it was broken before the merge.
//!
//! # Missed on purpose
//!
//! - A change between two number types: an untyped constant may still fit.
//! - Uses in other packages, and fields of a value of unknown type: a
//!   package-level variable, a call result (`f().N`), `a.b.N`.
//! - Any other operand (a variable, a constant, a call, `-1`), assignments
//!   (`t.N = 1`, `t.N += 1`), arguments and the cases of a `switch`.
//! - A field whose written type stayed the same while the declaration of that
//!   type changed, and a named type that leads to a basic one through a file
//!   that has neither its name nor the struct's.
//! - Generic structs, structs in a one-line `type (...)` group, embedded
//!   fields, and types that the package declares twice.
//! - Files with build constraints, and packages with files that can't be read.
//!
//! # Cost
//!
//! A look at the text of the types in changed Go files. Trees are read only
//! when one side seems to have changed a field's class and the other side
//! changed a file of the directory that has the names of the field and its
//! struct; then only those of the directory's files that have the name of the
//! struct or of a type of the field, each distinct version once.

use super::{
    count, fields::go_struct_members, go_dir, mentions, node_field, strip_dup_suffix, walk,
    FileAnalysis, Finding, FindingKind, GoUses, MergeSide, RepoFiles, BASE, MERGED, OURS, THEIRS,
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

/// What a literal can be mixed with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Number,
    Text,
    Bool,
}

/// The class of a predeclared type.
fn basic(name: &str) -> Option<Class> {
    match name {
        "int" | "int8" | "int16" | "int32" | "int64" | "uint" | "uint8" | "uint16" | "uint32"
        | "uint64" | "uintptr" | "byte" | "rune" | "float32" | "float64" | "complex64"
        | "complex128" => Some(Class::Number),
        "string" => Some(Class::Text),
        "bool" => Some(Class::Bool),
        _ => None,
    }
}

/// A field that `side` seems to have changed to another class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Candidate<'a> {
    /// The struct.
    ty: &'a str,
    name: &'a str,
    side: MergeSide,
}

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
        if skipped_dir(dir) {
            continue;
        }
        let mut wanted = Wanted::default();
        let candidates = candidates(&files, &mut wanted);
        // A file that can't be read may declare anything.
        if candidates.is_empty() || !files.iter().all(|f| (0..4).all(|v| f.tree_ok(v))) {
            continue;
        }
        let facts: Option<Vec<Versions>> = files.iter().map(|f| read(f, &wanted)).collect();
        let Some(facts) = facts else { continue };
        let package = Package {
            files: &files,
            facts: &facts,
        };
        for c in &candidates {
            for name in package.declaring(c.ty, c.side.version()) {
                // `None` means something is unclear: report nothing.
                let _ = package.judge(c, name, opaque, out);
            }
        }
    }
}

/// The names to read the files for.
#[derive(Default)]
struct Wanted<'a> {
    /// The structs, and the named types of their fields.
    types: BTreeSet<&'a str>,
    fields: BTreeSet<&'a str>,
}

/// The fields of one directory that a side changed, when the other side
/// changed a file that has the names. Reads no tree: the types are the text's.
fn candidates<'f>(files: &[&'f FileAnalysis], wanted: &mut Wanted<'f>) -> BTreeSet<Candidate<'f>> {
    let mut found = BTreeSet::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        let mut fields: [BTreeMap<(&str, &str), BTreeSet<&str>>; 2] = Default::default();
        for f in files.iter().filter(|f| f.src[x] != f.src[BASE]) {
            for (all, v) in fields.iter_mut().zip([BASE, x]) {
                written_fields(f, v, all);
            }
        }
        let [before, after] = &fields;
        let known = |ty: &str| {
            basic(ty).is_some()
                || files
                    .iter()
                    .any(|f| f.defs.iter().any(|d| count(d, ty) > 0))
        };
        for (&(ty, name), old) in before {
            let Some(new) = after.get(&(ty, name)) else {
                continue;
            };
            let changed = old.iter().any(|&old| {
                new.iter().any(|&new| {
                    let same = old == new || (basic(old).is_some() && basic(old) == basic(new));
                    !same && known(old) && known(new)
                })
            });
            let used = || {
                files.iter().any(|f| {
                    f.src[y] != f.src[BASE]
                        && [y, MERGED]
                            .iter()
                            .all(|&v| mentions(f.src[v], name) && mentions(f.src[v], ty))
                })
            };
            if changed && used() {
                found.insert(Candidate { ty, name, side });
                wanted.fields.insert(name);
                wanted.types.insert(ty);
                let types = old.iter().chain(new);
                wanted.types.extend(types.filter(|t| basic(t).is_none()));
            }
        }
    }
    found
}

/// Add the fields that the text of the types in version `v` seems to declare
/// with a plain type, by struct and name.
fn written_fields<'f>(
    f: &'f FileAnalysis,
    v: usize,
    out: &mut BTreeMap<(&'f str, &'f str), BTreeSet<&'f str>>,
) {
    let src = f.src[v];
    for e in f.entities[v].iter().filter(|e| e.kind == EntityKind::Type) {
        // `T`, or `T.N` for a member split from it; not `T }` or `type (`.
        let full = strip_dup_suffix(&e.name);
        let ty = full.split('.').next().unwrap_or(full);
        if full.contains(' ') {
            continue;
        }
        let Some(text) = src.get(e.span.clone()) else {
            continue;
        };
        for piece in text.split(['\n', ';', '{', '}']) {
            let end = ["//", "/*", "`", "\""]
                .iter()
                .filter_map(|m| piece.find(m))
                .min();
            let piece = end
                .map_or(piece, |end| piece.get(..end).unwrap_or(piece))
                .trim();
            let Some((names, kind)) = piece.rsplit_once([' ', '\t']) else {
                continue;
            };
            let names: Vec<&str> = names.split(',').map(str::trim).collect();
            if !is_name(kind) || !names.iter().all(|n| is_name(n)) {
                continue;
            }
            for name in names {
                out.entry((ty, name)).or_default().insert(kind);
            }
        }
    }
}

/// Whether the text is one identifier.
fn is_name(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_alphanumeric() || c == '_')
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

    /// Report the uses that `c` breaks in the package, once per file.
    fn judge(
        &self,
        c: &Candidate,
        package: &str,
        opaque: &[&str],
        out: &mut Vec<Finding>,
    ) -> Option<()> {
        let (x, y) = (c.side.version(), c.side.other().version());
        let field = |v: usize| self.field(c, v, package);
        let ((old, before), (new, after)) = (field(BASE)?, field(x)?);
        if old == new || field(y)?.0 != old || field(MERGED)?.0 != new {
            return None;
        }
        if opaque.iter().any(|t| in_package(t, package)) {
            return None;
        }
        let uses = |f: &Facts<'a>| f.field_uses(c, old);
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
            report(c, f, [before, after], [&base, &user, &merged], out);
        }
        Some(())
    }

    /// The class of the field in version `v`, and its type as written. `None`
    /// if it is unclear.
    fn field(&self, c: &Candidate, v: usize, package: &str) -> Option<(Class, &'a str)> {
        let Decl::Struct(fields) = self.declared(c.ty, v, package)? else {
            return None;
        };
        let written = (*fields.get(c.name)?)?;
        let mut ty = written;
        // A type can't lead to itself, but the text may say so.
        for _ in 0..8 {
            if let Some(class) = basic(ty) {
                return (!self.redeclared(ty)).then_some((class, written));
            }
            let Decl::Named(next) = self.declared(ty, v, package)? else {
                return None;
            };
            ty = next;
        }
        None
    }

    /// What the package declares as the type `ty` in version `v`. `None`
    /// unless it does so once, for every build.
    fn declared(&self, ty: &str, v: usize, package: &str) -> Option<&Decl<'a>> {
        let mut decls = self.files.iter().enumerate().flat_map(|(i, f)| {
            let facts = self.at(i, v, package);
            let decls = facts.and_then(|facts| facts.types.get(ty));
            decls.into_iter().flatten().map(move |d| (f, d))
        });
        match (decls.next(), decls.next()) {
            (Some((f, decl)), None) if !constrained(f) => Some(decl),
            _ => None,
        }
    }

    /// Whether a file of the directory gives the name of a basic type to
    /// something else.
    fn redeclared(&self, basic: &str) -> bool {
        let defined = |f: &&FileAnalysis| f.defs.iter().any(|defs| count(defs, basic) > 0);
        let mut facts = self.facts.iter().flatten().flatten();
        self.files.iter().any(defined) || facts.any(|f| f.types.contains_key(basic))
    }
}

/// Report the first use in `f` that the side which didn't make the change `c`
/// added, given the field's types before and after it, and the uses in base,
/// on that side and in the merge.
fn report(
    c: &Candidate,
    f: &FileAnalysis,
    [before, after]: [&str; 2],
    [base, user, merged]: [&[String]; 3],
    out: &mut Vec<Finding>,
) {
    let Candidate { ty, name, side } = *c;
    let times = |all: &[String], text: &String| all.iter().filter(|u| *u == text).count();
    let added = merged
        .iter()
        .find(|text| times(user, text) > times(base, text));
    let Some(text) = added.filter(|_| user.len() > base.len() && !constrained(f)) else {
        return;
    };
    let reported = out.iter().any(|o| {
        o.kind != FindingKind::BothEdited && o.path.as_deref() == f.path && o.symbol == name
    });
    if reported {
        return;
    }
    out.push(Finding {
        path: f.path.map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: name.to_string(),
        side: Some(side),
        message: format!(
            "{} changed the field `{name}` of `{ty}` from `{before}` to `{after}`, \
             but {} adds `{text}`",
            side.name(),
            side.other().name(),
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

// ----------------------------------------------------------------- Files

/// The facts of a file's four versions; `None` for one whose text has none of
/// the wanted types.
type Versions<'a> = [Option<Rc<Facts<'a>>>; 4];

/// `None` if a version can't be read. Equal versions are read once.
fn read<'a>(f: &FileAnalysis<'a>, wanted: &Wanted) -> Option<Versions<'a>> {
    let mut out: Versions = Default::default();
    for v in [BASE, OURS, THEIRS, MERGED] {
        let src = f.src[v];
        out[v] = if let Some(same) = (0..v).find(|&w| f.src[w] == src) {
            out[same].clone()
        } else if wanted.types.iter().any(|n| mentions(src, n)) {
            Some(Rc::new(Facts::read(f, v, wanted)?))
        } else {
            None
        };
    }
    Some(out)
}

/// `on.name` and a literal, as the operands of a binary expression.
struct Use<'a> {
    on: &'a str,
    name: &'a str,
    /// The class of the literal.
    class: Class,
    at: usize,
    /// The whole expression: `t.N + 1`.
    text: &'a str,
}

/// What a package-level type is declared as.
enum Decl<'a> {
    /// A struct: its fields, each with its type if that is a plain name.
    Struct(HashMap<&'a str, Option<&'a str>>),
    /// Another type of the package, or a basic one.
    Named(&'a str),
    /// Anything else, and every generic type.
    Other,
}

/// What one version of a file says, apart from any tree.
struct Facts<'a> {
    package: &'a str,
    /// What the file binds, and where.
    uses: GoUses<'a>,
    /// The type `T` of the bindings in `uses` that are written as `T` or
    /// `*T`, by name and start of the range.
    typed: HashMap<(&'a str, usize), &'a str>,
    /// The uses of the wanted fields.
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
    fn read(f: &FileAnalysis<'a>, v: usize, wanted: &Wanted) -> Option<Self> {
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
            types: HashMap::new(),
            type_parameters: HashSet::new(),
            receiver_arguments: Vec::new(),
        };
        let types = root.into_iter().filter(|n| n.kind() == "type_declaration");
        for spec in types.flat_map(children) {
            if let Some(name) = node_field(spec, "name", src) {
                let all = facts.types.entry(name).or_default();
                all.push(declaration(spec, src));
            }
        }
        walk(&tree, |node| match node.kind() {
            "binary_expression" => {
                let found = field_and_literal(node, src);
                let found = found.filter(|u| wanted.fields.contains(u.name));
                facts.values.extend(found);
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

    /// The uses of the field with a literal of `class`. `None` if the file
    /// gives the struct's name to something else.
    fn field_uses(&self, c: &Candidate, class: Class) -> Option<Vec<String>> {
        let bound = self.uses.bindings.get(c.ty);
        if bound.is_some_and(|all| all.iter().any(|b| b.range.start != 0))
            || self.uses.imports.contains_key(c.ty)
            || self.binds_type(c.ty)
        {
            return None;
        }
        let uses = self
            .values
            .iter()
            .filter(|u| u.name == c.name && u.class == class && self.type_of(u) == Some(c.ty));
        // Each on one line.
        let line = |u: &Use| u.text.split_whitespace().collect::<Vec<_>>().join(" ");
        Some(uses.map(line).collect())
    }

    /// Whether a type parameter of the file has the name.
    fn binds_type(&self, name: &str) -> bool {
        let mut arguments = self.receiver_arguments.iter();
        self.type_parameters.contains(name) || arguments.any(|args| mentions(args, name))
    }

    /// The type of the variable that `u` reads a field of, if it is written.
    fn type_of(&self, u: &Use<'a>) -> Option<&'a str> {
        let start = self
            .uses
            .bindings
            .get(u.on)?
            .iter()
            .filter(|b| b.range.contains(&u.at))
            .map(|b| b.range.start)
            .max()?;
        self.typed.get(&(u.on, start)).copied()
    }
}

/// The use that a binary expression is, if one operand is `t.N` and the other
/// a literal, in any order and without parentheses.
fn field_and_literal<'a>(node: Node, src: &'a str) -> Option<Use<'a>> {
    let left = unwrapped(node.child_by_field_name("left")?)?;
    let right = unwrapped(node.child_by_field_name("right")?)?;
    let (field, class) = match (literal(left), literal(right)) {
        (None, Some(class)) => (left, class),
        (Some(class), None) => (right, class),
        _ => return None,
    };
    if field.kind() != "selector_expression" {
        return None;
    }
    let on = field.child_by_field_name("operand")?;
    if on.kind() != "identifier" {
        return None;
    }
    Some(Use {
        on: src.get(on.byte_range())?,
        name: node_field(field, "field", src)?,
        class,
        at: field.start_byte(),
        text: src.get(node.byte_range())?,
    })
}

/// The class of a literal.
fn literal(node: Node) -> Option<Class> {
    match node.kind() {
        "int_literal" | "float_literal" | "imaginary_literal" | "rune_literal" => {
            Some(Class::Number)
        }
        "interpreted_string_literal" | "raw_string_literal" => Some(Class::Text),
        "true" | "false" => Some(Class::Bool),
        _ => None,
    }
}

/// The expression inside any parentheses.
fn unwrapped(mut node: Node) -> Option<Node> {
    while node.kind() == "parenthesized_expression" {
        node = *children(node).first()?;
    }
    Some(node)
}

/// The type `T`, also of a pointer to it.
fn type_name<'a>(ty: Node, src: &'a str) -> Option<&'a str> {
    match ty.kind() {
        "pointer_type" => plain_type(*children(ty).first()?, src),
        _ => plain_type(ty, src),
    }
}

/// The type `T`.
fn plain_type<'a>(ty: Node, src: &'a str) -> Option<&'a str> {
    let plain = ty.kind() == "type_identifier";
    plain.then(|| src.get(ty.byte_range())).flatten()
}

/// The name and type `T` of `v := T{..}`, `v := &T{..}` or `v := new(T)`.
fn typed_value<'a>(node: Node, src: &'a str) -> Option<(&'a str, &'a str)> {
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

/// What a `type_spec` or `type_alias` declares.
fn declaration<'a>(spec: Node, src: &'a str) -> Decl<'a> {
    let ty = match spec.child_by_field_name("type") {
        Some(ty) if spec.child_by_field_name("type_parameters").is_none() => ty,
        _ => return Decl::Other,
    };
    if let Some(name) = plain_type(ty, src) {
        return Decl::Named(name);
    }
    if spec.kind() != "type_spec" || ty.kind() != "struct_type" {
        return Decl::Other;
    }
    let members = children(ty)
        .into_iter()
        .flat_map(|list| go_struct_members(list, src));
    let fields = members.filter(|f| !f.embedded).filter_map(|f| {
        let ty = f.node.child_by_field_name("type");
        Some((f.name?, ty.and_then(|ty| plain_type(ty, src))))
    });
    Decl::Struct(fields.collect())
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
        let peak = reparsed::peak_of(|| run(&files, &[], None, &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_a_change_of_class() {
        const INT: &str = "package a\n\ntype T struct {\n\tN int\n\tM int\n}\n";
        const USE: &str = "package a\n\nfunc use(t T) int { return t.N + 1 }\n";
        const NO_FIELD: &str = "package a\n\nfunc use(t T) int { return t.M + 1 }\n";
        const NO_STRUCT: &str = "package a\n\nfunc use(t U) int { return t.N + 1 }\n";
        let text = INT.replace("N int", "N string");
        let wider = INT.replace("N int", "N int64");
        let slice = INT.replace("N int", "N []int");
        let unknown = INT.replace("N int", "N ID");
        let gone = INT.replace("\tN int\n", "");
        let unrelated = INT.replace("M int", "M int\n\tO string");
        for (name, ours, user, want) in [
            ("changed", text.as_str(), USE, (1, true)),
            ("no use", &text, NO_FIELD, (0, false)),
            ("another struct", &text, NO_STRUCT, (0, false)),
            ("a wider number", &wider, USE, (0, false)),
            ("no plain type", &slice, USE, (0, false)),
            ("a type that is not in the merge", &unknown, USE, (0, false)),
            ("deleted", &gone, USE, (0, false)),
            ("an unrelated edit", &unrelated, USE, (0, false)),
            ("no change", INT, USE, (0, false)),
        ] {
            let files = [
                ("a/a.go", [INT, ours, INT, ours]),
                ("a/b.go", ["", "", user, user]),
            ];
            assert_eq!(cost(&files), want, "{name}");
        }
    }
}
