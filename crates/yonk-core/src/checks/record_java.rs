//! Part of check 1, [`FindingKind::BrokenReference`]: one side renames or
//! removes a component of a Java record, the other adds a call of its accessor.
//! A component `a` declares the method `a()`, so git merges this cleanly, but
//! the result does not compile (`cannot find symbol: method a()`).
//!
//! The same for the number of components: one side changes it, the other adds a
//! `new K(..)` or a record pattern `K(..)`, after `instanceof` or `case`, with
//! the old number.
//!
//! # What counts
//!
//! A component is followed when every version of the merge declares the record
//! once, in the same file and at the same type path, base and one side have the
//! component, and the other side and the merge don't. A use is `k.a()` or
//! `this.k.a()`, where `k` is a parameter, local or field whose written type is
//! the record. A file is reported when the side that kept the component added
//! such a use to one of its types and the merged text has one. The other side
//! must have none at all: otherwise it was broken before the merge, or misread
//! here.
//!
//! The number of components is compared the same way: one side and the merge
//! have the same new number, base and the other side the old one. A use is then
//! a record pattern with the old number of parts, or a `new K(..)` with the old
//! number of arguments. With the simple name, `new` is reported here only when
//! the record is in the default package and the call in another file: `arity.rs`
//! reports the calls in the record's own file and those in a named package. It
//! doesn't read the full name, so a `new p.K(..)` of a top-level record of the
//! package `p` is reported here in every file.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a merge with a Java file that can't be parsed (see [`looks_like_java`]);
//! a record that has a method `a` in any version, whatever its parameters, or
//! implements anything but `Comparable` and `java.io.Serializable`, from which
//! it may inherit a default `a()`; Lombok's `@Delegate` and
//! `@ExtensionMethod`, which add methods; a type name that is declared twice, is
//! a type parameter, or is imported from elsewhere; a type of another source
//! tree (see [`sees`]); a type name used inside a type with a supertype the
//! merge doesn't show, from which it may inherit a member type of that name; a
//! variable declared outside the innermost type around the use, which may
//! inherit another one; and a name that a pattern binds anywhere in the file.
//! For a record in the default package, also a merge with any file that can't be
//! parsed and has the record's name: such a Java file has no `package` to know
//! it by. For `new`, also a record that has another constructor with the old
//! number of parameters or with varargs, a varargs component in any version, or
//! a Lombok `@..ArgsConstructor`.
//!
//! For `new p.K(..)` it doesn't matter what `K` alone means in the file, but `p`
//! must be the package. Left out are a file where the first part of `p` is also a
//! variable, a type parameter or an import; a merge where a part of `p` is also
//! a type, or starts with an uppercase letter; a file with a `.*` import, which
//! may bring a type `p`; and a type with a supertype the merge doesn't show. So
//! are a package that has two types `K`, a record that is not public and used
//! from another package, a merge with any file that can't be parsed and has the
//! record's name, and a changing side that has a `new K(..)` with the old
//! number, by either name.
//!
//! Known misses: a receiver declared with `var` or by a lambda without types;
//! `new K(..).a()` and chained receivers (`x.k().a()`); `K::a`; `a()` and
//! `this.a()` inside the record; the types `p.K` and `Outer.K` of variables and
//! in patterns, and types imported with `.*`; records with other interfaces; uses in a type that
//! extends or implements anything the merge doesn't show, the JDK included; an
//! accessor that some version writes out; and a record that is renamed, moved
//! or turned into a class. For the number of components also `K::new`, a
//! component whose type changes while the number stays, the nested
//! `new Outer.K(..)` and `new p.Outer.K(..)`, and `new p.K(..)` in a file with a
//! `.*` import. A type `p` that the merge doesn't show, in the package of the
//! use, would be misread as the package.
//!
//! # Cost
//!
//! A search for the word `record` in the base of each Java file a side changed.
//! Only when it is there: one walk of that file's four versions. Only when a
//! component is gone, or the number of them changed, and the other side's
//! changed files mention its name or the record's: one walk of every merged Java
//! file, and then, only if one has a use, of the other versions that differ from
//! it.

use super::paths_rust::{children, text};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use tree_sitter::{Node, Tree};

// The helpers under "One file", "Syntax" and "All files" have twins in
// `visibility_java.rs`, which are private there.

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = files.iter().filter(|f| f.lang.name() == "java").collect();
    let changed = |v: usize| files.iter().any(|f| f.src[v] != f.src[BASE]);
    if !changed(OURS) || !changed(THEIRS) {
        return;
    }
    let gated: Vec<usize> = files
        .iter()
        .enumerate()
        .filter(|(_, f)| {
            [OURS, THEIRS].iter().any(|&v| f.src[v] != f.src[BASE])
                && mentions(f.src[BASE], "record")
        })
        .map(|(file, _)| file)
        .collect();
    if gated.is_empty() {
        return;
    }
    // `None`: a version can't be read, so its uses are unknown.
    if let Some(found) = findings(&files, &gated, opaque) {
        out.extend(found);
    }
}

fn findings(files: &[&FileAnalysis], gated: &[usize], opaque: &[&str]) -> Option<Vec<Finding>> {
    let mut targets = Vec::new();
    for &file in gated {
        targets.extend(removed(file, files)?);
    }
    if targets.is_empty() || opaque.iter().any(|text| looks_like_java(text)) {
        return Some(Vec::new());
    }
    // Java without a `package`, which `looks_like_java` can't tell. It can use
    // the full name of a record.
    targets.retain(|t| {
        !(t.default_package || t.package.is_some())
            || !opaque.iter().any(|text| mentions(text, t.record_name()))
    });
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let wanted: HashSet<&str> = targets.iter().map(|t| t.name).collect();
    let merged = Version::new(files, MERGED, &wanted, None)?;
    // Another type of that name may be the interface a record implements.
    if INTERFACES.iter().any(|i| merged.by_name.contains_key(i)) {
        targets.retain(|t| !t.has_interfaces);
    }
    let mut broken: Vec<(&Target, Uses)> =
        targets.iter().map(|t| (t, merged.uses(t, false))).collect();
    broken.retain(|(_, uses)| !uses.is_empty());
    if broken.is_empty() {
        return Some(Vec::new());
    }
    let base = Version::new(files, BASE, &wanted, Some(&merged))?;
    let ours = Version::new(files, OURS, &wanted, Some(&merged))?;
    let theirs = Version::new(files, THEIRS, &wanted, Some(&merged))?;

    let mut out = Vec::new();
    for (t, uses) in broken {
        let (side, other) = match t.side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        if !side.uses(t, true).is_empty() {
            continue; // Broken before the merge.
        }
        let (before, after) = (base.uses(t, false), other.uses(t, false));
        let mut by_file: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        for (at, offsets) in uses {
            let count = |uses: &Uses| uses.get(&at).map_or(0, Vec::len);
            if count(&after) <= count(&before) {
                continue;
            }
            let (file, ty) = at;
            if t.is_new() && t.package.is_none() && file == t.file {
                continue; // `arity.rs` reports it.
            }
            let text = files.get(file)?.src[MERGED];
            // Lombok's, which adds methods to other types.
            if mentions(text, "ExtensionMethod") {
                continue;
            }
            let mut lines = Vec::new();
            for offset in offsets {
                lines.push(text.get(..offset)?.matches('\n').count() + 1);
            }
            lines.sort_unstable();
            lines.dedup();
            let s = if lines.len() == 1 { "" } else { "s" };
            let lines: Vec<String> = lines.iter().map(usize::to_string).collect();
            let place = format!("`{ty}` (line{s} {})", lines.join(", "));
            by_file.entry(file).or_default().push(place);
        }
        for (file, places) in by_file {
            out.push(Finding {
                path: files.get(file)?.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: t.name.to_string(),
                side: Some(t.side),
                message: t.message(&places),
            });
        }
    }
    Some(out)
}

/// Whether `text`, of a file that has no path here because it was not
/// analyzed, is Java: it has a `package a.b;`, which Go and Kotlin write
/// without the `;`, and is no protobuf file, which starts with `syntax = ..;`.
fn looks_like_java(text: &str) -> bool {
    let mut package = false;
    for line in text.lines().map(str::trim_start) {
        if line.starts_with("syntax") {
            return false;
        }
        package |= line
            .strip_prefix("package ")
            .is_some_and(|rest| rest.contains(';'));
    }
    package
}

// ---------------------------------------------------------------- Targets

/// Interfaces without a default method that takes no arguments.
const INTERFACES: &[&str] = &["Comparable", "Serializable"];

/// What one side changed, and so which uses of the other side break.
#[derive(Clone, Copy)]
enum What {
    /// A component is gone: calls of its accessor.
    Accessor,
    /// The number of components changed: record patterns, or else `new`, with
    /// the old number.
    Count {
        is_pattern: bool,
        old: usize,
        new: usize,
    },
}

/// A change of a record by one side.
struct Target<'a> {
    file: usize,
    /// The record, `Outer.K`.
    path: String,
    /// The component that is gone; for [`What::Count`] the record's simple name.
    name: &'a str,
    what: What,
    side: MergeSide,
    /// `p` if the uses are `new p.K(..)`, with the full name of the record.
    package: Option<&'a str>,
    /// Whether some version of the file has no `package`.
    default_package: bool,
    /// Whether the record implements any of [`INTERFACES`] in some version.
    has_interfaces: bool,
}

impl Target<'_> {
    fn record_name(&self) -> &str {
        self.path.rsplit('.').next().unwrap_or(&self.path)
    }

    /// Whether the uses are `new K(..)`.
    fn is_new(&self) -> bool {
        matches!(
            self.what,
            What::Count {
                is_pattern: false,
                ..
            }
        )
    }

    fn message(&self, places: &[String]) -> String {
        if let What::Count {
            is_pattern,
            old,
            new,
        } = self.what
        {
            let s = |n: usize| if n == 1 { "" } else { "s" };
            let name = self.name;
            let used = if is_pattern {
                format!(
                    "a record pattern `{name}(..)` with {old} component{}",
                    s(old)
                )
            } else {
                let package = self.package.map_or(String::new(), |p| format!("{p}."));
                format!(
                    "a call of `new {package}{name}(..)` with {old} argument{}",
                    s(old)
                )
            };
            return format!(
                "{} changed the record `{}` from {old} to {new} component{}, but {} added {used} in {}",
                self.side.name(),
                self.path,
                s(new),
                self.side.other().name(),
                places.join(", "),
            );
        }
        format!(
            "{} renamed or removed the component `{name}` of the record `{}`, but {} added a call of `{name}()` in {}",
            self.side.name(),
            self.path,
            self.side.other().name(),
            places.join(", "),
            name = self.name,
        )
    }
}

/// The components of the records in `file` that one side renamed or removed,
/// and the records whose number of components one side changed, if the other
/// side's changes mention the name. `None` if a version can't be read.
fn removed<'a>(file: usize, files: &[&FileAnalysis<'a>]) -> Option<Vec<Target<'a>>> {
    let f = files.get(file)?;
    // Lombok's, which adds methods.
    if f.src.iter().any(|src| mentions(src, "Delegate")) {
        return Some(Vec::new());
    }
    let none = HashSet::new();
    let read = |v: usize| JavaFile::read(f, v, &none);
    let versions = [read(BASE)?, read(OURS)?, read(THEIRS)?, read(MERGED)?];
    let default_package = versions.iter().any(|v| v.package.is_none());
    let mentioned = |other: usize, name: &str| {
        files
            .iter()
            .any(|f| f.src[other] != f.src[BASE] && mentions(f.src[other], name))
    };
    let mut out = Vec::new();
    for ty in &versions[BASE].types {
        let Some(records) = versions
            .iter()
            .map(|v| v.record(&ty.path))
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        if let Some((side, old, new)) = recount(&records) {
            let other = match side {
                MergeSide::Ours => THEIRS,
                MergeSide::Theirs => OURS,
            };
            // `arity.rs` reports the calls when there is a package, but not
            // those with the full name.
            let package = versions[BASE].package;
            let is_followed = ty.top_level
                && versions.iter().all(|v| v.package == package)
                && only_canonical(&records, old)
                && !f.src.iter().any(|src| src.contains("ArgsConstructor"));
            let kinds: &[bool] = if is_followed { &[true, false] } else { &[true] };
            if mentioned(other, ty.name) {
                out.extend(kinds.iter().map(|&is_pattern| Target {
                    file,
                    path: ty.path.clone(),
                    name: ty.name,
                    what: What::Count {
                        is_pattern,
                        old,
                        new,
                    },
                    side,
                    package: package.filter(|_| !is_pattern),
                    default_package,
                    has_interfaces: false,
                }));
            }
        }
        let implements = || versions.iter().zip(&records).map(|(v, (r, _))| (v, r));
        if !implements().all(|(v, r)| r.supers.iter().all(|s| v.is_plain_interface(*s))) {
            continue;
        }
        let has = |v: usize, name: &str| records.get(v).is_some_and(|(_, c)| c.contains(&name));
        for &name in records.get(BASE).map_or(&[][..], |(_, c)| c) {
            let (side, other) = match (has(OURS, name), has(THEIRS, name)) {
                (false, true) => (MergeSide::Ours, THEIRS),
                (true, false) => (MergeSide::Theirs, OURS),
                _ => continue,
            };
            let is_method = records.iter().any(|(r, _)| r.methods.contains(&name));
            if has(MERGED, name) || is_method || !mentioned(other, name) {
                continue;
            }
            out.push(Target {
                file,
                path: ty.path.clone(),
                name,
                what: What::Accessor,
                side,
                package: None,
                default_package,
                has_interfaces: records.iter().any(|(r, _)| !r.supers.is_empty()),
            });
        }
    }
    Some(out)
}

/// The side that alone changed the number of components of a record, with the
/// old and the new number, if the merge has the new one. `records` are its
/// versions.
fn recount(records: &[(&Type, &[&str])]) -> Option<(MergeSide, usize, usize)> {
    let count = |v: usize| records.get(v).map(|(_, components)| components.len());
    let old = count(BASE)?;
    let (ours, theirs) = (count(OURS)?, count(THEIRS)?);
    let (side, new) = match (ours != old, theirs != old) {
        (true, false) => (MergeSide::Ours, ours),
        (false, true) => (MergeSide::Theirs, theirs),
        _ => return None,
    };
    (count(MERGED)? == new).then_some((side, old, new))
}

/// Whether no constructor of the merged record takes `old` arguments, and its
/// header takes a fixed number in every version.
fn only_canonical(records: &[(&Type, &[&str])], old: usize) -> bool {
    !records.iter().any(|(r, _)| r.varargs)
        && records.get(MERGED).is_some_and(|(r, _)| {
            let mut others = r.constructors.iter();
            !others.any(|&(n, varargs)| varargs || n == old)
        })
}

// --------------------------------------------------------------- One file

/// A type one version of a file declares.
struct Type<'a> {
    /// Empty for a body without a name.
    name: &'a str,
    /// `Outer.Inner`
    path: String,
    is_public: bool,
    top_level: bool,
    outer: Option<usize>,
    range: Range<usize>,
    /// Where its simple name reaches it.
    scope: Range<usize>,
    /// The simple names of its supertypes; `None` for a form not read.
    supers: Vec<Option<&'a str>>,
    /// The names of a record's components; `None` for another type.
    components: Option<Vec<&'a str>>,
    /// Whether a record's last component is varargs.
    varargs: bool,
    /// The constructors with a parameter list, as [`parameters`] reads it.
    constructors: Vec<(usize, bool)>,
    /// The names of the methods it declares.
    methods: Vec<&'a str>,
}

/// A variable.
struct Binding<'a> {
    /// The simple name of its type; `None` if that is not written or not a
    /// plain class.
    ty: Option<&'a str>,
    /// Where the type is written.
    at: usize,
    scope: Range<usize>,
    /// The innermost type around it.
    within: Option<usize>,
    is_field: bool,
}

/// A call `x.name()` or `this.x.name()`.
struct Use<'a> {
    /// `x`
    receiver: &'a str,
    /// Whether `this.` is before it.
    this: bool,
    at: usize,
    within: usize,
}

/// A `new K(..)` or a record pattern `K(..)`.
struct Shape<'a> {
    is_pattern: bool,
    /// The `p` of a `new p.K(..)`, which may also be a type.
    package: Option<&'a str>,
    /// How many arguments or parts it has.
    count: usize,
    at: usize,
    within: usize,
}

/// What one version of a file declares and uses.
#[derive(Default)]
struct JavaFile<'a> {
    /// The source tree the file is in; `None` without a path.
    root: Option<&'a str>,
    package: Option<&'a str>,
    /// Single imports: the simple name, the full path.
    imports: Vec<(&'a str, &'a str)>,
    /// Whether it has another import, `a.*`.
    wildcard: bool,
    type_params: HashSet<&'a str>,
    types: Vec<Type<'a>>,
    bindings: HashMap<&'a str, Vec<Binding<'a>>>,
    /// By the name of the method.
    uses: HashMap<&'a str, Vec<Use<'a>>>,
    /// By the simple name of the type.
    shapes: HashMap<&'a str, Vec<Shape<'a>>>,
}

impl<'a> JavaFile<'a> {
    /// Version `v` of `f`, with its uses of the names in `wanted`. `None`
    /// if it has no tree, a syntax error, or a declaration that can't be read.
    fn read(f: &FileAnalysis<'a>, v: usize, wanted: &HashSet<&str>) -> Option<Self> {
        let src: &'a str = f.src.get(v)?;
        let tree = f.tree(v)?;
        let tree: &Tree = &tree;
        if tree.root_node().has_error() {
            return None;
        }
        let mut out = JavaFile::default();
        // The types around the current node, innermost last.
        let mut around: Vec<usize> = Vec::new();
        let mut readable = true;
        walk(tree, |node| {
            while around
                .last()
                .and_then(|&t| out.types.get(t))
                .is_some_and(|ty| node.start_byte() >= ty.range.end)
            {
                around.pop();
            }
            let within = around.last().copied();
            if is_type(node) {
                let index = out.types.len();
                match declared(node, src, &out.types, within) {
                    Some(ty) => {
                        out.types.push(ty);
                        around.push(index);
                    }
                    None => readable = false,
                }
                return;
            }
            readable &= out.visit(node, src, within, wanted).is_some();
        });
        out.root = f.path.map(|p| source_root(p, out.package));
        readable.then_some(out)
    }

    /// The record at `path` and its components, if that is its only type there.
    fn record(&self, path: &str) -> Option<(&Type<'a>, &[&'a str])> {
        let mut found = self.types.iter().filter(|ty| ty.path == path);
        let ty = found.next().filter(|_| found.next().is_none())?;
        Some((ty, ty.components.as_deref()?))
    }

    /// Whether the imports let the supertype `name` be one of [`INTERFACES`]:
    /// the one of `java.lang`, or `java.io.Serializable`.
    fn is_plain_interface(&self, name: Option<&str>) -> bool {
        let mut imports = self.imports.iter().filter(|i| Some(i.0) == name).peekable();
        match name {
            Some("Comparable") => imports.peek().is_none(),
            Some("Serializable") => {
                imports.peek().is_some() && imports.all(|i| i.1 == "java.io.Serializable")
            }
            _ => false,
        }
    }

    /// Add what `node` itself declares or uses; `None` if it can't be read.
    fn visit(
        &mut self,
        node: Node,
        src: &'a str,
        within: Option<usize>,
        wanted: &HashSet<&str>,
    ) -> Option<()> {
        let field = |name: &str| node.child_by_field_name(name);
        // A variable `x` of the type `ty`, both children of `node`.
        let mut bind = |name: Node, ty: Option<Node>, scope: Range<usize>, is_field: bool| {
            self.bindings
                .entry(text(name, src)?)
                .or_default()
                .push(Binding {
                    ty: ty.and_then(|n| simple_type(n, src)),
                    at: node.start_byte(),
                    scope,
                    within,
                    is_field,
                });
            Some(())
        };
        match node.kind() {
            "package_declaration" => self.package = Some(text(path(node)?, src)?),
            "import_declaration" => match import(node, src) {
                Some(import) => self.imports.push(import),
                None => self.wildcard = true,
            },
            "type_parameter" => {
                let name = children(node)
                    .into_iter()
                    .find(|c| c.kind() == "type_identifier")?;
                self.type_params.insert(text(name, src)?);
            }
            "method_declaration" => {
                let name = text(field("name")?, src)?;
                self.types.get_mut(within?)?.methods.push(name);
            }
            "constructor_declaration" => {
                let list = parameters(field("parameters")?);
                self.types.get_mut(within?)?.constructors.push(list);
            }
            "field_declaration" | "constant_declaration" => {
                let scope = &self.types.get(within?)?.range;
                for d in declarators(node) {
                    let name = d.child_by_field_name("name")?;
                    bind(name, plain_type(node, d), scope.clone(), true)?;
                }
            }
            "enum_constant" => {
                bind(
                    field("name")?,
                    None,
                    self.types.get(within?)?.range.clone(),
                    true,
                )?;
            }
            "local_variable_declaration" => {
                let mut parent = node.parent()?;
                if parent.kind() == "switch_block_statement_group" {
                    parent = parent.parent()?;
                }
                for d in declarators(node) {
                    let scope = node.start_byte()..parent.end_byte();
                    bind(
                        d.child_by_field_name("name")?,
                        plain_type(node, d),
                        scope,
                        false,
                    )?;
                }
            }
            "formal_parameter" | "spread_parameter" => {
                // A method, constructor, lambda or record.
                let owner = node.parent()?.parent()?;
                let is_field = owner.kind() == "record_declaration";
                let (name, ty) = match node.kind() {
                    "formal_parameter" => (field("name")?, plain_type(node, node)),
                    _ => {
                        let declarator = children(node).pop()?;
                        (declarator.child_by_field_name("name")?, None)
                    }
                };
                bind(name, ty, owner.byte_range(), is_field)?;
            }
            "catch_formal_parameter" => {
                bind(field("name")?, None, node.parent()?.byte_range(), false)?;
            }
            "lambda_expression" => {
                let list = field("parameters")?;
                let names = match list.kind() {
                    "identifier" => vec![list],
                    "inferred_parameters" => children(list),
                    _ => return Some(()), // `formal_parameter`s
                };
                for name in names.into_iter().filter(|n| n.kind() == "identifier") {
                    bind(name, None, node.byte_range(), false)?;
                }
            }
            "enhanced_for_statement" => {
                let scope = field("body")?.byte_range();
                bind(field("name")?, plain_type(node, node), scope, false)?;
            }
            "resource" => {
                // Not `try (x)`, which declares nothing.
                if let Some(name) = field("name") {
                    let body = node.parent()?.parent()?.child_by_field_name("body")?;
                    let scope = node.start_byte()..body.end_byte();
                    bind(name, plain_type(node, node), scope, false)?;
                }
            }
            // Where a pattern's variable reaches depends on the control flow.
            "instanceof_expression" => {
                if let Some(name) = field("name") {
                    bind(name, None, 0..usize::MAX, false)?;
                }
            }
            "type_pattern" | "record_pattern_component" => {
                let name = children(node)
                    .into_iter()
                    .rfind(|c| c.kind() == "identifier");
                if let Some(name) = name {
                    bind(name, None, 0..usize::MAX, false)?;
                }
            }
            "method_invocation" => {
                if let (Some(within), Some((name, receiver, this))) = (within, called(node, src)) {
                    if wanted.contains(name) {
                        self.uses.entry(name).or_default().push(Use {
                            receiver,
                            this,
                            at: node.start_byte(),
                            within,
                        });
                    }
                }
            }
            "object_creation_expression" | "record_pattern" => {
                if let (Some(within), Some((package, name, count))) = (within, shape(node, src)) {
                    if wanted.contains(name) {
                        self.shapes.entry(name).or_default().push(Shape {
                            is_pattern: node.kind() == "record_pattern",
                            package,
                            count,
                            at: node.start_byte(),
                            within,
                        });
                    }
                }
            }
            _ => {}
        }
        Some(())
    }

    /// The written type of the receiver of `u`, and where it is written; `None`
    /// if any of this is unclear.
    fn variable(&self, u: &Use) -> Option<(&'a str, usize)> {
        let all = self.bindings.get(u.receiver)?;
        let found = if u.this {
            let mut own = all
                .iter()
                .filter(|b| b.is_field && b.within == Some(u.within));
            own.next().filter(|_| own.next().is_none())?
        } else {
            if all.iter().any(|b| b.scope.end == usize::MAX) {
                return None;
            }
            let around = || all.iter().filter(|b| b.scope.contains(&u.at));
            let nearest = around().min_by_key(|b| b.scope.len())?;
            let ties = around().filter(|b| b.scope.len() == nearest.scope.len());
            if ties.count() > 1 || nearest.within != Some(u.within) {
                return None;
            }
            nearest
        };
        Some((found.ty?, found.at))
    }

    /// The path of the innermost type with a name that type `t` is in.
    fn label(&self, mut t: usize) -> Option<&str> {
        loop {
            let ty = self.types.get(t)?;
            if !ty.name.is_empty() {
                return Some(&ty.path);
            }
            t = ty.outer?;
        }
    }
}

fn is_type(node: Node) -> bool {
    match node.kind() {
        "class_declaration"
        | "record_declaration"
        | "enum_declaration"
        | "interface_declaration"
        | "annotation_type_declaration" => true,
        "class_body" => node
            .parent()
            .is_some_and(|p| matches!(p.kind(), "object_creation_expression" | "enum_constant")),
        _ => false,
    }
}

/// The type `node` declares, or whose body it is when that has no name.
fn declared<'a>(
    node: Node,
    src: &'a str,
    types: &[Type<'a>],
    outer: Option<usize>,
) -> Option<Type<'a>> {
    let parent = node.parent()?;
    let around = match outer {
        Some(t) => Some(types.get(t)?),
        None => None,
    };
    let name = match node.kind() {
        "class_body" => "",
        _ => text(node.child_by_field_name("name")?, src)?,
    };
    let (components, varargs) = match node.kind() {
        "record_declaration" => {
            let list = node.child_by_field_name("parameters")?;
            (Some(components(list, src)?), parameters(list).1)
        }
        _ => (None, false),
    };
    Some(Type {
        name,
        path: around.map_or(name.to_string(), |o| format!("{}.{name}", o.path)),
        is_public: children(node)
            .into_iter()
            .filter(|c| c.kind() == "modifiers")
            .flat_map(children)
            .any(|m| m.kind() == "public"),
        top_level: parent.kind() == "program",
        outer,
        range: node.byte_range(),
        scope: match parent.kind() {
            "program" | "class_body" | "interface_body" | "annotation_type_body" => {
                parent.byte_range()
            }
            "enum_body_declarations" => parent.parent()?.byte_range(),
            // A local type, from its declaration on.
            _ => node.start_byte()..parent.end_byte(),
        },
        supers: supers(node, parent, src),
        components,
        varargs,
        constructors: Vec::new(),
        methods: Vec::new(),
    })
}

/// The names in a record's header; `None` if one can't be read.
fn components<'a>(list: Node, src: &'a str) -> Option<Vec<&'a str>> {
    let mut out = Vec::new();
    for c in children(list) {
        let named = match c.kind() {
            "formal_parameter" => c,
            "spread_parameter" => children(c).pop()?,
            _ => continue,
        };
        out.push(text(named.child_by_field_name("name")?, src)?);
    }
    Some(out)
}

/// How many parameters a list has, the varargs one included, and whether it
/// has one.
fn parameters(list: Node) -> (usize, bool) {
    let (mut count, mut varargs) = (0, false);
    for c in children(list) {
        varargs |= c.kind() == "spread_parameter";
        count += usize::from(matches!(c.kind(), "formal_parameter" | "spread_parameter"));
    }
    (count, varargs)
}

/// The `p` of a `new p.K(..)`, the simple name in that, a `new K(..)` or a
/// record pattern `K(..)`, and how many arguments or parts it has; `None` for a
/// form not followed.
fn shape<'a>(node: Node, src: &'a str) -> Option<(Option<&'a str>, &'a str, usize)> {
    let parts = children(node);
    let first = *parts.first()?;
    if node.kind() == "record_pattern" {
        let name = match first.kind() {
            "identifier" => text(first, src)?,
            "generic_type" => simple_type(first, src)?,
            _ => return None,
        };
        let body = parts.iter().find(|c| c.kind() == "record_pattern_body")?;
        let is_part = |c: &Node| matches!(c.kind(), "record_pattern_component" | "record_pattern");
        let count = children(*body).iter().filter(|c| is_part(c)).count();
        return Some((None, name, count));
    }
    // `o.new K(..)` names a member of the type of `o`, `new K(..) {}` a
    // subclass, which a record can't have.
    if first.kind() != "new" || parts.iter().any(|c| c.kind() == "class_body") {
        return None;
    }
    let (package, name) = created(node.child_by_field_name("type")?, src)?;
    let arguments = children(node.child_by_field_name("arguments")?);
    Some((
        package,
        name,
        arguments.iter().filter(|c| c.is_named()).count(),
    ))
}

/// The `p`, if any, and the `K` of the type in a `new`: `K`, `p.K`, or one of
/// them with `<..>`.
fn created<'a>(node: Node, src: &'a str) -> Option<(Option<&'a str>, &'a str)> {
    let named = match node.kind() {
        "generic_type" => children(node).into_iter().next()?,
        _ => node,
    };
    if named.kind() != "scoped_type_identifier" {
        return Some((None, simple_type(named, src)?));
    }
    let parts = children(named);
    let package = parts
        .first()
        .filter(|c| matches!(c.kind(), "type_identifier" | "scoped_type_identifier"))?;
    let name = parts.last().filter(|c| c.kind() == "type_identifier")?;
    Some((Some(text(*package, src)?), text(*name, src)?))
}

/// The supertypes that `node`, a type below `parent`, names. The body of an
/// enum constant names none: its supertype is the enum around it.
fn supers<'a>(node: Node, parent: Node, src: &'a str) -> Vec<Option<&'a str>> {
    if node.kind() == "class_body" {
        if parent.kind() == "enum_constant" {
            return Vec::new();
        }
        // `outer.new I() {}` names a member of the type of `outer`.
        let plain = children(parent).first().is_some_and(|c| c.kind() == "new");
        let ty = parent.child_by_field_name("type").filter(|_| plain);
        return vec![ty.and_then(|n| simple_type(n, src))];
    }
    let mut out = Vec::new();
    for child in children(node) {
        let lists = match child.kind() {
            "superclass" => vec![child],
            "super_interfaces" | "extends_interfaces" => children(child)
                .into_iter()
                .filter(|c| c.kind() == "type_list")
                .collect(),
            _ => continue,
        };
        for ty in lists.into_iter().flat_map(children) {
            if ty.is_named() {
                out.push(simple_type(ty, src));
            }
        }
    }
    out
}

fn declarators(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.children_by_field_name("declarator", &mut cursor)
        .collect()
}

/// The type of the variable that `name_of` names, unless `[]` follows the name.
fn plain_type<'t>(declaration: Node<'t>, name_of: Node<'t>) -> Option<Node<'t>> {
    match name_of.child_by_field_name("dimensions") {
        Some(_) => None,
        None => declaration.child_by_field_name("type"),
    }
}

/// The simple name of a type written `K` or `K<..>`.
fn simple_type<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let node = match node.kind() {
        "generic_type" => children(node).into_iter().next()?,
        _ => node,
    };
    let name = text(node, src)?;
    (node.kind() == "type_identifier" && name != "var").then_some(name)
}

/// The method that `node` calls without arguments, the variable it calls that
/// on, and whether `this.` is before that; `None` for a form not followed.
fn called<'a>(node: Node, src: &'a str) -> Option<(&'a str, &'a str, bool)> {
    let has_super = |n: Node| children(n).iter().any(|c| c.kind() == "super");
    let arguments = children(node.child_by_field_name("arguments")?);
    if arguments.iter().any(|c| c.is_named()) || has_super(node) {
        return None;
    }
    let name = text(node.child_by_field_name("name")?, src)?;
    let object = node.child_by_field_name("object")?;
    match object.kind() {
        "identifier" => Some((name, text(object, src)?, false)),
        "field_access" => {
            let field = object.child_by_field_name("field")?;
            let of = object.child_by_field_name("object")?;
            let plain = of.kind() == "this" && field.kind() == "identifier" && !has_super(object);
            plain.then_some((name, text(field, src)?, true))
        }
        _ => None,
    }
}

// ----------------------------------------------------------------- Syntax

/// The source tree of the file at `path`: its directory without those of its
/// package, or the whole directory when that doesn't end in them.
fn source_root<'a>(path: &'a str, package: Option<&str>) -> &'a str {
    let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
    let Some(package) = package.map(|p| p.replace('.', "/")) else {
        return dir;
    };
    match dir.strip_suffix(package.as_str()) {
        Some("") => "",
        // `ap` does not end in the directory `p`.
        Some(root) => root.strip_suffix('/').unwrap_or(dir),
        None => dir,
    }
}

/// Whether code in the source tree `from` surely sees the types of the tree
/// `to`: the same tree, or the main tree of the module `from` tests.
fn sees(from: &str, to: &str) -> bool {
    let tests = || {
        let module = to.strip_suffix("src/main/java")?;
        let set = from
            .strip_prefix(module)?
            .strip_prefix("src/")?
            .strip_suffix("/java")?;
        let is_test = set == "test" || (set.ends_with("Test") && !set.contains('/'));
        Some(is_test && (module.is_empty() || module.ends_with('/')))
    };
    from == to || tests() == Some(true)
}

/// The simple name an import binds and its path; `None` for `a.*`.
fn import<'a>(node: Node, src: &'a str) -> Option<(&'a str, &'a str)> {
    if children(node).iter().any(|c| c.kind() == "asterisk") {
        return None;
    }
    let path = path(node)?;
    let name = path.child_by_field_name("name").unwrap_or(path);
    Some((text(name, src)?, text(path, src)?))
}

/// The name in a `package` or `import` declaration.
fn path(node: Node) -> Option<Node> {
    children(node)
        .into_iter()
        .find(|c| matches!(c.kind(), "identifier" | "scoped_identifier"))
}

// -------------------------------------------------------------- All files

/// Where the uses of a target start, by file and type path.
type Uses = BTreeMap<(usize, String), Vec<usize>>;

/// One version of all Java files of the merge.
struct Version<'a> {
    files: Vec<Rc<JavaFile<'a>>>,
    /// Every type with a name: its file, its index there.
    by_name: HashMap<&'a str, Vec<(usize, usize)>>,
}

impl<'a> Version<'a> {
    /// `None` if a file can't be read. A file that is the same in `merged`,
    /// the merged version, is not read again.
    fn new(
        files: &[&FileAnalysis<'a>],
        v: usize,
        wanted: &HashSet<&str>,
        merged: Option<&Self>,
    ) -> Option<Self> {
        let mut out = Version {
            files: Vec::with_capacity(files.len()),
            by_name: HashMap::new(),
        };
        for (i, f) in files.iter().enumerate() {
            let same = merged.filter(|_| f.src.get(v) == f.src.get(MERGED));
            let file = match same.and_then(|m| m.files.get(i)) {
                Some(file) => Rc::clone(file),
                None => Rc::new(JavaFile::read(f, v, wanted)?),
            };
            for (t, ty) in file.types.iter().enumerate() {
                if !ty.name.is_empty() {
                    out.by_name.entry(ty.name).or_default().push((i, t));
                }
            }
            out.files.push(file);
        }
        Some(out)
    }

    /// The type of the merge that `name` means at `at` in `file`, inside its
    /// type `within`, if that is certain.
    fn resolve(&self, file: usize, name: &str, at: usize, within: usize) -> Option<(usize, usize)> {
        let found = self.lookup(file, name, at)?;
        self.shows_supers_around(file, within)?;
        Some(found)
    }

    /// `None` unless the merge shows every supertype of type `within` of `file`
    /// and of the types around it.
    fn shows_supers_around(&self, file: usize, within: usize) -> Option<()> {
        let mut around = Some(within);
        while let Some(t) = around {
            self.shows_supers(file, t)?;
            around = self.files.get(file)?.types.get(t)?.outer;
        }
        Some(())
    }

    /// `None` unless the merge shows every supertype of type `t` of `file`.
    ///
    /// Any member type they have is then in `by_name`, where
    /// [`lookup`](Self::lookup) needs it to be the only one of its name. The types around
    /// each of them must be shown as well: a member type those inherit would
    /// hide the supertype `lookup` finds.
    fn shows_supers(&self, file: usize, t: usize) -> Option<()> {
        if self.files.get(file)?.types.get(t)?.supers.is_empty() {
            return Some(());
        }
        let mut todo = vec![(file, t)];
        let mut seen = HashSet::from([(file, t)]);
        while let Some((file, t)) = todo.pop() {
            let ty = self.files.get(file)?.types.get(t)?;
            let mut next: Vec<(usize, usize)> = ty.outer.map(|o| (file, o)).into_iter().collect();
            for sup in &ty.supers {
                next.push(self.lookup(file, (*sup)?, ty.range.start)?);
            }
            todo.extend(next.into_iter().filter(|n| seen.insert(*n)));
        }
        Some(())
    }

    /// The type of the merge that `name` means at `at` in `file`, if that is
    /// certain once no type around `at` inherits another one.
    fn lookup(&self, file: usize, name: &str, at: usize) -> Option<(usize, usize)> {
        let &[(to, t)] = self.by_name.get(name)?.as_slice() else {
            return None;
        };
        let (here, there) = (self.files.get(file)?, self.files.get(to)?);
        let ty = there.types.get(t)?;
        if here.type_params.contains(name) {
            return None;
        }
        if to == file {
            return ty.scope.contains(&at).then_some((to, t));
        }
        if !ty.top_level || !sees(here.root?, there.root?) {
            return None;
        }
        let mut imports = here.imports.iter().filter(|i| i.0 == name).peekable();
        let found = match (here.package, there.package) {
            (Some(_), Some(package)) if imports.peek().is_some() => {
                let full = format!("{package}.{name}");
                imports.all(|i| i.1 == full)
            }
            (Some(from), Some(package)) => from == package,
            // No import names a type of the default package.
            (None, None) => imports.peek().is_none(),
            _ => false,
        };
        found.then_some((to, t))
    }

    /// The uses that the change `t` breaks. For a target with a full name, with
    /// `any_name` also the same `new` with the simple name.
    fn uses(&self, t: &Target, any_name: bool) -> Uses {
        let mut out = Uses::new();
        for (file, here) in self.files.iter().enumerate() {
            let mut add = |at: usize, within: usize| {
                if let Some(label) = here.label(within) {
                    let place = (file, label.to_string());
                    out.entry(place).or_default().push(at);
                }
            };
            match t.what {
                What::Accessor => {
                    for u in here.uses.get(t.name).into_iter().flatten() {
                        // `None`: its type is unclear.
                        let receiver = here.variable(u);
                        if receiver
                            .is_some_and(|(ty, at)| self.is_record(t, file, ty, at, u.within))
                        {
                            add(u.at, u.within);
                        }
                    }
                }
                What::Count {
                    is_pattern, old, ..
                } => {
                    for s in here.shapes.get(t.name).into_iter().flatten() {
                        if s.is_pattern != is_pattern || s.count != old {
                            continue;
                        }
                        let is_broken = match (t.package, s.package) {
                            (Some(p), Some(package)) => {
                                p == package
                                    && self.is_full_name(t, p, file, s.within) == Some(true)
                            }
                            (None, Some(_)) => false,
                            (package, None) => {
                                (package.is_none() || any_name)
                                    && self.is_record(t, file, t.name, s.at, s.within)
                            }
                        };
                        if is_broken {
                            add(s.at, s.within);
                        }
                    }
                }
            }
        }
        out
    }

    /// Whether the type `name`, written at `at` in `file` inside its type
    /// `within`, is certain to be the record of `t`.
    fn is_record(&self, t: &Target, file: usize, name: &str, at: usize, within: usize) -> bool {
        self.resolve(file, name, at, within)
            .is_some_and(|(to, index)| {
                let ty = self.files.get(to).and_then(|f| f.types.get(index));
                to == t.file && ty.is_some_and(|ty| ty.path == t.path)
            })
    }
    /// Whether `package.K`, written in `file` inside its type `within`, is
    /// certain to be the record `K` of `t`, which is in that package; `None` if
    /// something can't be told.
    fn is_full_name(&self, t: &Target, package: &str, file: usize, within: usize) -> Option<bool> {
        let here = self.files.get(file)?;
        // The only type of that name in the package.
        let mut found = None;
        for &(to, index) in self.by_name.get(t.name)? {
            let there = self.files.get(to)?;
            let ty = there.types.get(index)?;
            if ty.top_level && there.package == Some(package) {
                if found.is_some() {
                    return None;
                }
                found = Some((to, there, ty));
            }
        }
        let (to, there, ty) = found?;
        if to != t.file || ty.path != t.path {
            return Some(false);
        }
        let is_seen = to == file
            || (sees(here.root?, there.root?) && (ty.is_public || here.package == Some(package)));
        if !is_seen || here.wildcard {
            return Some(false);
        }
        // Only the first part can be a name of the file; the others are members
        // of what is before them.
        let first = package.split('.').next()?;
        let is_taken = here.type_params.contains(first)
            || here.bindings.contains_key(first)
            || here.imports.iter().any(|i| i.0 == first);
        let is_package = |part: &str| {
            part.chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
                && !part.starts_with(char::is_uppercase)
                && !self.by_name.contains_key(part)
        };
        if is_taken || !package.split('.').all(is_package) {
            return Some(false);
        }
        self.shows_supers_around(file, within)?;
        Some(true)
    }
}
