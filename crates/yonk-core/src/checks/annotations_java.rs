//! Part of check 5, [`FindingKind::MissingField`]: one side adds an element
//! without a `default` to a Java `@interface`, or drops the default of one, and
//! the other adds a use of the annotation that does not set it. Git merges this
//! cleanly, but the result does not compile (`annotation @A is missing a
//! default value for the element 'max'`).
//!
//! # What counts
//!
//! An annotation is followed when every version of the merge declares its name
//! once, in the same file and class, with elements that can be read. An element
//! is followed when one side and the merge require it, and base and the other
//! side don't: they lack it, or give it a default. It is missed by an `@A`,
//! `@A("x")` or `@A(name = "x")` without it, wherever an annotation can stand,
//! also inside another one. The full name of a top-level annotation type
//! (`@p.A`) is read like `@A`, and so is `@O.A` for an `A` declared directly in
//! the type `O` of the same file or package.
//!
//! A file is reported, once for each element, when the other side added such a
//! use to it and the merged text has one. The use must fit the annotation as
//! the other side has it: it sets all that is required there, and nothing that
//! does not exist. The side that changed the annotation must have no use at all
//! without the element, not even one that may mean another annotation:
//! otherwise it was broken before the merge, or misread here.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a merge with a Java file that can't be parsed (see [`looks_like_java`]);
//! an annotation or a use that names an element twice; a name that is declared
//! twice, is a type parameter, or is imported from elsewhere; an annotation of
//! another source tree (see [`sees`]), or of another package without `public`;
//! and a use inside a type with a supertype the merge doesn't show, from which
//! it may inherit a member type of that name. A use on such a type itself is
//! not inside it, so it is reported.
//!
//! The `p` of `@p.A` may also be a type, which wins over the package. So a use
//! by full name is left out if a part of the package's name is also a type of
//! the merge, a type parameter or an import, and in a file with a `.*` import
//! from outside `java.`.
//!
//! The `O` of `@O.A` must surely be the type around `A`. So such a use is left
//! out if `O` is declared twice, is a type parameter, is imported from
//! elsewhere, or is also a part of the name of a package of the merge; and if
//! `A` is `private`. When `A` is nested, an `@X.A` with any `X` on the side that
//! changed it counts as a use that may mean it: `X` may inherit `A` from `O`.
//!
//! A type `p` in a file that is not part of the merge is not seen, so a use
//! that means a member of it is taken for one of the package's annotation.
//!
//! Known misses: `@Outer.A` in another package than `Outer`; `@p.Outer.A` and
//! `@X.Outer.A`; `@P.A` where `P` inherits `A`; `@p . A` and `@ A`; annotations
//! imported from another package with `.*`; an annotation that moved to another
//! file; an element that moved between two annotations of one file; an element
//! with a comment inside its `max( )` or before the `;`; an element written
//! `int max()[]`; members of types with unseen supertypes; and a use that takes
//! the place of another without the element in the same file. An element that
//! was renamed or removed is not looked for here, but the new name of a renamed
//! one counts as an added element.
//!
//! # Cost
//!
//! A text scan for elements without a default in each Java file a side changed
//! that has an `@interface`. Only when there are more of one name than in base,
//! and a file the other side changed has an `@A`, `@p.A` or `@O.A` for an
//! annotation declared there: one walk of every merged Java file, and then,
//! only if one has a use without a required element, of the other versions that
//! differ from it.

use super::paths_rust::{children, text};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use tree_sitter::{Node, Tree};

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = files.iter().filter(|f| f.lang.name() == "java").collect();
    let names = candidates(&files);
    if names.is_empty() || opaque.iter().any(|text| looks_like_java(text)) {
        return;
    }
    // `None`: a version can't be read, so its uses are unknown.
    if let Some(found) = findings(&files, &names, opaque) {
        out.extend(found);
    }
}

fn findings(
    files: &[&FileAnalysis],
    names: &BTreeSet<&str>,
    opaque: &[&str],
) -> Option<Vec<Finding>> {
    let merged = Version::new(files, MERGED, opaque, None)?;
    let mut names: Vec<&str> = names.iter().copied().collect();
    names.retain(|name| merged.has_short_use(name));
    if names.is_empty() {
        return Some(Vec::new());
    }
    let base = Version::new(files, BASE, opaque, Some(&merged))?;
    let ours = Version::new(files, OURS, opaque, Some(&merged))?;
    let theirs = Version::new(files, THEIRS, opaque, Some(&merged))?;

    let mut out = Vec::new();
    for t in names
        .into_iter()
        .flat_map(|name| targets(name, [&base, &ours, &theirs, &merged]))
    {
        let (side, other) = match t.side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        if (0..files.len()).any(|file| side.lacking(file, &t).next().is_some()) {
            continue; // Broken before the merge, or the name is unclear.
        }
        for (file, f) in files.iter().enumerate() {
            let before = base.lacking(file, &t).count();
            if other.broken(file, &t).count() <= before {
                continue;
            }
            let line = |at: usize| Some(f.src[MERGED].get(..at)?.matches('\n').count() + 1);
            let lines: BTreeSet<usize> = merged
                .broken(file, &t)
                .map(|u| line(u.at))
                .collect::<Option<_>>()?;
            if !lines.is_empty() {
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::MissingField,
                    symbol: t.name.to_string(),
                    side: Some(t.side),
                    message: t.message(&lines),
                });
            }
        }
    }
    Some(out)
}

// ------------------------------------------------------------------- Gate

/// The names of the annotations that one side may have given a new required
/// element and the other may have added a use of.
fn candidates<'a>(files: &[&FileAnalysis<'a>]) -> BTreeSet<&'a str> {
    let mut out = BTreeSet::new();
    for (side, other) in [(OURS, THEIRS), (THEIRS, OURS)] {
        let used = |name: &str| {
            let short = format!("@{name}");
            files.iter().any(|f| {
                let src = f.src[other];
                src != f.src[BASE] && (mentions(src, &short) || qualified_use(src, name))
            })
        };
        for f in files.iter().filter(|f| f.src[side] != f.src[BASE]) {
            let (old, new) = (f.src[BASE], f.src[side]);
            if [old, new].iter().any(|src| !src.contains("@interface")) {
                continue;
            }
            let before = required(old);
            let more = |(name, n): (&str, usize)| n > before.get(name).copied().unwrap_or(0);
            if required(new).into_iter().any(more) {
                out.extend(annotations(new).filter(|name| used(name)));
            }
        }
    }
    out
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Whether `src` has an `@p.A`, for the name `A` and any `p`.
fn qualified_use(src: &str, name: &str) -> bool {
    src.split('@').skip(1).any(|rest| {
        let path = rest.split(|c| !is_word(c) && c != '.').next().unwrap_or("");
        path.strip_suffix(name).is_some_and(|p| p.ends_with('.'))
    })
}

/// How often `src` has a `name();`, by name: an element without a default, or
/// a method or call without arguments. Comments and strings are read too: this
/// only says where to look.
fn required(src: &str) -> HashMap<&str, usize> {
    let mut out = HashMap::new();
    for (at, _) in src.match_indices('(') {
        let rest = src.get(at..).and_then(|s| s.strip_prefix('('));
        let rest = rest.and_then(|s| s.trim_start().strip_prefix(')'));
        if !rest.is_some_and(|s| s.trim_start().starts_with(';')) {
            continue;
        }
        let before = src.get(..at).unwrap_or("").trim_end();
        let name = before.rsplit(|c| !is_word(c)).next().unwrap_or("");
        if !name.is_empty() {
            *out.entry(name).or_default() += 1;
        }
    }
    out
}

/// The name after each `@interface` in `src`.
fn annotations(src: &str) -> impl Iterator<Item = &str> {
    src.split("@interface").skip(1).filter_map(|rest| {
        let name = rest.trim_start().split(|c| !is_word(c)).next()?;
        (rest.starts_with(char::is_whitespace) && !name.is_empty()).then_some(name)
    })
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

// ----------------------------------------------------------------- Target

/// An annotation element that only one side, and the merge, require.
struct Target<'v> {
    /// The annotation.
    name: &'v str,
    /// Its package in the merge; `None` if it has none or is nested.
    package: Option<&'v str>,
    /// Whether it is declared in another type.
    nested: bool,
    element: &'v str,
    /// Whether base has the element, with a default.
    dropped: bool,
    side: MergeSide,
    /// The elements the annotation has on the other side.
    others: &'v [Element<'v>],
}

/// The new required elements of the annotation `name`, given base, ours, theirs
/// and the merge. None if they don't all declare it once, in the same place and
/// readably.
fn targets<'v>(name: &'v str, versions: [&'v Version; 4]) -> Vec<Target<'v>> {
    let [.., merged] = versions;
    let [Some(b), Some(o), Some(t), Some(m)] = versions.map(|v| v.only(name)) else {
        return Vec::new();
    };
    let ((file, _), ty) = m;
    let nested = !ty.top_level;
    let file = merged.files.get(file).filter(|_| !nested);
    let package = file.and_then(|f| f.package);
    let place = |((file, _), ty): (At, &'v Type)| (file, ty.path.as_str());
    if [b, o, t].iter().any(|ty| place(*ty) != place(m)) {
        return Vec::new();
    }
    let [Some(b), Some(o), Some(t), Some(m)] = [b, o, t, m].map(|(_, ty)| ty.elements.as_deref())
    else {
        return Vec::new();
    };
    let requires = |all: &[Element], name: &str| all.iter().any(|e| e.required && e.name == name);
    let mut out = Vec::new();
    for (side, own, others) in [(MergeSide::Ours, o, t), (MergeSide::Theirs, t, o)] {
        for e in own.iter().filter(|e| e.required) {
            if requires(m, e.name) && !requires(b, e.name) && !requires(others, e.name) {
                out.push(Target {
                    name,
                    package,
                    nested,
                    element: e.name,
                    dropped: b.iter().any(|old| old.name == e.name),
                    side,
                    others,
                });
            }
        }
    }
    out
}

impl Target<'_> {
    /// Whether `u` may be a use of the annotation: not if that is top-level and
    /// `u` names another package. A nested one may be a member of any type that
    /// `u` names, as types inherit it.
    fn may_mean(&self, u: &Use) -> bool {
        let same = |package: &str| {
            // `p . A` is not read further, so it may be any package.
            self.package == Some(package) || package.contains(|c| !is_word(c) && c != '.')
        };
        u.name == self.name && (self.nested || u.package.map_or(true, same))
    }

    /// Whether `u` lacks the element, but was right on the other side.
    fn breaks(&self, u: &Use) -> bool {
        let Some(keys) = &u.keys else {
            return false;
        };
        let mut required = self.others.iter().filter(|e| e.required);
        u.lacks(self.element)
            && required.all(|e| keys.contains(&e.name))
            && keys
                .iter()
                .all(|k| self.others.iter().any(|e| e.name == *k))
    }

    /// `lines`: where the uses are in the merged text.
    fn message(&self, lines: &BTreeSet<usize>) -> String {
        let (side, other) = (self.side.name(), self.side.other().name());
        let (name, element) = (self.name, self.element);
        let changed = if self.dropped {
            format!("dropped the default of the element `{element}` of `@{name}`")
        } else {
            format!("added the element `{element}` without a default to `@{name}`")
        };
        let (uses, s) = match lines.len() {
            1 => ("a use", ""),
            _ => ("uses", "s"),
        };
        let at: Vec<String> = lines.iter().map(usize::to_string).collect();
        let at = at.join(", ");
        format!(
            "{side} {changed}, but {other} added {uses} of `@{name}` without it at line{s} {at}"
        )
    }
}

// --------------------------------------------------------------- One file

/// An element of an annotation.
struct Element<'a> {
    name: &'a str,
    /// It has no default.
    required: bool,
}

/// A type one version of a file declares.
struct Type<'a> {
    /// Empty for a body without a name.
    name: &'a str,
    /// `Outer.Inner`
    path: String,
    /// Those of an annotation; `None` for another type, or if one is repeated.
    elements: Option<Vec<Element<'a>>>,
    is_public: bool,
    is_private: bool,
    top_level: bool,
    /// The type whose body it is in.
    outer: Option<usize>,
    range: Range<usize>,
    /// Where the types it inherits come into scope: at its body, or at the
    /// components of a record.
    body_start: usize,
    /// Where its simple name reaches it.
    scope: Range<usize>,
    /// The simple names of all its supertypes; `None` for a form not read.
    supers: Vec<Option<&'a str>>,
}

/// `@A`, `@A(..)`, `@p.A`, `@O.A`
struct Use<'a> {
    name: &'a str,
    /// What is before the last dot, as written: a package or a type.
    package: Option<&'a str>,
    /// The elements it sets; `None` if they can't be read.
    keys: Option<Vec<&'a str>>,
    at: usize,
    /// The type it is in, or in whose header.
    within: Option<usize>,
}

impl Use<'_> {
    fn lacks(&self, element: &str) -> bool {
        self.keys.as_ref().is_some_and(|k| !k.contains(&element))
    }
}

/// What one version of a file declares and uses.
#[derive(Default)]
struct JavaFile<'a> {
    /// The source tree the file is in; `None` without a path.
    root: Option<&'a str>,
    package: Option<&'a str>,
    /// Single imports, static ones too: the simple name, the full path.
    imports: Vec<(&'a str, &'a str)>,
    /// Whether it has a `.*` import, static ones too, from outside `java.`: it
    /// may bring in any name.
    star: bool,
    type_params: HashSet<&'a str>,
    types: Vec<Type<'a>>,
    uses: Vec<Use<'a>>,
}

impl<'a> JavaFile<'a> {
    /// Version `v` of `f`. `None` if it has no tree, a syntax error, or a
    /// declaration that can't be read.
    fn read(f: &FileAnalysis<'a>, v: usize) -> Option<Self> {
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
                match declared(node, src, &out.types, within) {
                    Some(ty) => {
                        around.push(out.types.len());
                        out.types.push(ty);
                    }
                    None => readable = false,
                }
                return;
            }
            readable &= out.visit(node, src, within).is_some();
        });
        out.root = f.path.map(|p| source_root(p, out.package));
        readable.then_some(out)
    }

    /// Add what `node` itself declares or uses; `None` if it can't be read.
    fn visit(&mut self, node: Node, src: &'a str, within: Option<usize>) -> Option<()> {
        match node.kind() {
            "package_declaration" => self.package = Some(text(path(node)?, src)?),
            "import_declaration" => {
                let path = path(node)?;
                if children(node).iter().any(|c| c.kind() == "asterisk") {
                    self.star |= !text(path, src)?.starts_with("java.");
                } else {
                    let name = path.child_by_field_name("name").unwrap_or(path);
                    self.imports.push((text(name, src)?, text(path, src)?));
                }
            }
            "type_parameter" => {
                let name = children(node)
                    .into_iter()
                    .find(|c| c.kind() == "type_identifier")?;
                self.type_params.insert(text(name, src)?);
            }
            "marker_annotation" | "annotation" => {
                let name = node.child_by_field_name("name")?;
                let (name, package) = match name.kind() {
                    "identifier" => (name, None),
                    "scoped_identifier" => (
                        name.child_by_field_name("name")?,
                        Some(text(name.child_by_field_name("scope")?, src)?),
                    ),
                    _ => return Some(()),
                };
                self.uses.push(Use {
                    name: text(name, src)?,
                    package,
                    keys: keys(node, src),
                    at: node.start_byte(),
                    within,
                });
            }
            _ => {}
        }
        Some(())
    }
}

/// The elements the annotation `node` sets.
fn keys<'a>(node: Node, src: &'a str) -> Option<Vec<&'a str>> {
    let Some(list) = node.child_by_field_name("arguments") else {
        return Some(Vec::new());
    };
    let mut values = children(list);
    values.retain(Node::is_named);
    if let [value] = values.as_slice() {
        match value.kind() {
            "element_value_pair" => {}
            "assignment_expression" => return None,
            _ => return Some(vec!["value"]),
        }
    }
    let mut out = Vec::with_capacity(values.len());
    for pair in values {
        // A value among others has no key.
        let key = text(pair.child_by_field_name("key")?, src)?;
        if out.contains(&key) {
            return None;
        }
        out.push(key);
    }
    Some(out)
}

/// The elements the annotation type `node` declares.
fn elements<'a>(node: Node, src: &'a str) -> Option<Vec<Element<'a>>> {
    if node.kind() != "annotation_type_declaration" {
        return None;
    }
    let mut out: Vec<Element> = Vec::new();
    for child in children(node.child_by_field_name("body")?) {
        if child.kind() != "annotation_type_element_declaration" {
            continue;
        }
        let name = text(child.child_by_field_name("name")?, src)?;
        if out.iter().any(|e| e.name == name) {
            return None;
        }
        out.push(Element {
            name,
            required: child.child_by_field_name("value").is_none(),
        });
    }
    Some(out)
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

// From here on, most of this has twins in `generics_java.rs`, which are private
// there.

/// The type `node` declares, or whose body it is when that has no name.
fn declared<'a>(
    node: Node,
    src: &'a str,
    types: &[Type<'a>],
    outer: Option<usize>,
) -> Option<Type<'a>> {
    let parent = node.parent()?;
    let name = match node.kind() {
        "class_body" => "",
        _ => text(node.child_by_field_name("name")?, src)?,
    };
    let path = match outer {
        Some(t) => format!("{}.{name}", types.get(t)?.path),
        None => name.to_string(),
    };
    let mut supers = Vec::new();
    // The supertype of an enum constant's body is the enum around it.
    if parent.kind() == "object_creation_expression" {
        let plain = children(parent).first().is_some_and(|c| c.kind() == "new");
        let ty = parent.child_by_field_name("type").filter(|_| plain);
        supers.push(ty.and_then(|n| simple_type(n, src)));
    } else if node.kind() != "class_body" {
        for child in children(node) {
            let lists = match child.kind() {
                "superclass" => vec![child],
                "super_interfaces" | "extends_interfaces" => children(child)
                    .into_iter()
                    .filter(|c| c.kind() == "type_list")
                    .collect(),
                _ => continue,
            };
            let types = lists.into_iter().flat_map(children);
            supers.extend(types.filter(Node::is_named).map(|ty| simple_type(ty, src)));
        }
    }
    // The components of a record also see the types it inherits.
    let body = match node.kind() {
        "class_body" => node,
        "record_declaration" => node.child_by_field_name("parameters")?,
        _ => node.child_by_field_name("body")?,
    };
    let has = |modifier: &str| {
        children(node)
            .into_iter()
            .filter(|c| c.kind() == "modifiers")
            .flat_map(children)
            .any(|m| m.kind() == modifier)
    };
    Some(Type {
        name,
        path,
        elements: elements(node, src),
        is_public: has("public"),
        is_private: has("private"),
        top_level: parent.kind() == "program",
        outer,
        range: node.byte_range(),
        body_start: body.start_byte(),
        scope: match parent.kind() {
            "program" | "class_body" | "interface_body" | "annotation_type_body" => {
                parent.byte_range()
            }
            "enum_body_declarations" => parent.parent()?.byte_range(),
            // A local type, from its declaration on.
            _ => node.start_byte()..parent.end_byte(),
        },
        supers,
    })
}

/// The simple name of a type written `K` or `K<..>`.
fn simple_type<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let node = match node.kind() {
        "generic_type" => children(node).into_iter().next()?,
        _ => node,
    };
    (node.kind() == "type_identifier")
        .then(|| text(node, src))
        .flatten()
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

/// The name in a `package` or `import` declaration.
fn path(node: Node) -> Option<Node> {
    children(node)
        .into_iter()
        .find(|c| matches!(c.kind(), "identifier" | "scoped_identifier"))
}

// -------------------------------------------------------------- All files

/// A type: its file, its index there.
type At = (usize, usize);

/// One version of all Java files of the merge.
struct Version<'a, 'o> {
    files: Vec<Rc<JavaFile<'a>>>,
    /// Every type with a name.
    by_name: HashMap<&'a str, Vec<At>>,
    /// The texts that can't be read.
    opaque: &'o [&'o str],
}

impl<'a, 'o> Version<'a, 'o> {
    /// `None` if a file can't be read. A file that is the same in `merged`,
    /// the merged version, is not read again.
    fn new(
        files: &[&FileAnalysis<'a>],
        v: usize,
        opaque: &'o [&'o str],
        merged: Option<&Self>,
    ) -> Option<Self> {
        let mut out = Version {
            files: Vec::with_capacity(files.len()),
            by_name: HashMap::new(),
            opaque,
        };
        for (i, f) in files.iter().enumerate() {
            let same = merged.filter(|_| f.src.get(v) == f.src.get(MERGED));
            let file = match same.and_then(|m| m.files.get(i)) {
                Some(file) => Rc::clone(file),
                None => Rc::new(JavaFile::read(f, v)?),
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

    fn get(&self, (file, t): At) -> Option<&Type<'a>> {
        self.files.get(file)?.types.get(t)
    }

    /// Whether a text that can't be read may declare the type `name`.
    fn may_hide(&self, name: &str) -> bool {
        !self.opaque.is_empty()
            && ["class", "interface", "enum", "record"].iter().any(|word| {
                let text = format!("{word} {name}");
                self.opaque.iter().any(|o| o.contains(&text))
            })
    }

    /// The type of the merge that `name` means at `at` in `file`, if that is
    /// certain once no type around `at` inherits another one.
    fn lookup(&self, file: usize, name: &str, at: usize) -> Option<At> {
        let &[(to, t)] = self.by_name.get(name)?.as_slice() else {
            return None;
        };
        let (here, there) = (self.files.get(file)?, self.files.get(to)?);
        let ty = there.types.get(t)?;
        if here.type_params.contains(name) || self.may_hide(name) {
            return None;
        }
        if to == file {
            return ty.scope.contains(&at).then_some((to, t));
        }
        let (from, package) = (here.package?, there.package?);
        if !ty.top_level || !sees(here.root?, there.root?) {
            return None;
        }
        if from != package && !ty.is_public {
            return None;
        }
        let mut imports = here.imports.iter().filter(|i| i.0 == name).peekable();
        let found = if imports.peek().is_some() {
            let full = format!("{package}.{name}");
            imports.all(|i| i.1 == full)
        } else {
            from == package
        };
        found.then_some((to, t))
    }

    /// The top-level type of the merge that `package.name` means in `file`, if
    /// that is certain once no type around the use inherits another one.
    fn lookup_full(&self, file: usize, package: &str, name: &str) -> Option<At> {
        let ((to, t), ty) = self.only(name)?;
        let (here, there) = (self.files.get(file)?, self.files.get(to)?);
        if !ty.top_level || there.package != Some(package) || here.star || self.may_hide(name) {
            return None;
        }
        // A type in scope wins over a package of the same name.
        let may_be_type = |part: &str| {
            self.by_name.contains_key(part)
                || here.type_params.contains(part)
                || here.imports.iter().any(|i| i.0 == part)
                || self.may_hide(part)
        };
        if package.split('.').any(may_be_type) {
            return None;
        }
        let visible = to == file
            || (sees(here.root?, there.root?) && (ty.is_public || here.package == there.package));
        visible.then_some((to, t))
    }

    /// The member type of the merge that `outer.name` means at `at` in `file`, if
    /// that is certain once no type around `at` inherits another `outer`: one
    /// declared directly in the type `outer` of the same file or package.
    fn lookup_member(&self, file: usize, outer: &str, name: &str, at: usize) -> Option<At> {
        let ((to, t), ty) = self.only(name)?;
        if ty.is_private || self.lookup(file, outer, at)? != (to, ty.outer?) {
            return None;
        }
        let (here, there) = (self.files.get(file)?, self.files.get(to)?);
        if to != file && here.package != there.package {
            return None;
        }
        let mut packages = self.files.iter().filter_map(|f| f.package);
        let is_package = packages.any(|p| p.split('.').any(|part| part == outer));
        (!is_package).then_some((to, t))
    }

    /// Whether the merge shows every supertype of the type `t` and of those
    /// around it, and in turn of each of these.
    ///
    /// Any member type they have is then in `by_name`, where
    /// [`lookup`](Self::lookup) needs a name to be the only one.
    fn shows_supers(&self, t: At) -> Option<()> {
        let mut todo = vec![t];
        let mut seen = HashSet::from([t]);
        while let Some((file, t)) = todo.pop() {
            let ty = self.get((file, t))?;
            let mut next: Vec<At> = ty.outer.map(|o| (file, o)).into_iter().collect();
            for sup in &ty.supers {
                next.push(self.lookup(file, (*sup)?, ty.range.start)?);
            }
            todo.extend(next.into_iter().filter(|n| seen.insert(*n)));
        }
        Some(())
    }

    /// The only type with this name.
    fn only(&self, name: &str) -> Option<(At, &Type<'a>)> {
        let &[at] = self.by_name.get(name)?.as_slice() else {
            return None;
        };
        Some((at, self.get(at)?))
    }

    /// The uses in `file` that may mean the annotation and lack the element.
    fn lacking<'s>(&'s self, file: usize, t: &'s Target) -> impl Iterator<Item = &'s Use<'a>> {
        let uses = self.files.get(file).into_iter().flat_map(|f| &f.uses);
        uses.filter(|u| t.may_mean(u) && u.lacks(t.element))
    }

    /// Those that surely mean the only annotation of the merge with that name,
    /// and were right before the element was required.
    fn broken<'s>(&'s self, file: usize, t: &'s Target) -> impl Iterator<Item = &'s Use<'a>> {
        self.lacking(file, t)
            .filter(move |u| t.breaks(u) && self.is_sure(file, u).is_some())
    }

    fn is_sure(&self, file: usize, u: &Use) -> Option<()> {
        match u.package {
            Some(q) => self
                .lookup_full(file, q, u.name)
                .or_else(|| self.lookup_member(file, q, u.name, u.at))?,
            None => self.lookup(file, u.name, u.at)?,
        };
        let mut around = u.within;
        if let Some(t) = around {
            let ty = self.get((file, t))?;
            if u.at < ty.body_start {
                // What a type inherits is not in scope in its header.
                around = ty.outer;
            }
        }
        match around {
            Some(t) => self.shows_supers((file, t)),
            None => Some(()),
        }
    }

    /// Whether some use surely lacks an element the annotation `name` requires.
    fn has_short_use(&self, name: &str) -> bool {
        let elements = self.only(name).and_then(|(_, ty)| ty.elements.as_ref());
        let required: Vec<&str> = elements
            .into_iter()
            .flatten()
            .filter(|e| e.required)
            .map(|e| e.name)
            .collect();
        self.files.iter().enumerate().any(|(file, f)| {
            let mut short = f
                .uses
                .iter()
                .filter(|u| u.name == name && required.iter().any(|e| u.lacks(e)));
            short.any(|u| self.is_sure(file, u).is_some())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    #[test]
    fn a_use_by_full_name_is_seen_in_the_text() {
        for (text, want) in [
            ("@p.A", true),
            ("@a.b.A(", true),
            ("@é.A", true),
            ("@B @p.A class é", true),
            ("@p.Ab", false),
            ("@p.bA", false),
            ("@p.éA", false),
            ("@p.A.B", false),
            ("@A", false),
            ("p.A", false),
            ("@p A", false),
            ("@", false),
            ("", false),
        ] {
            assert_eq!(qualified_use(text, "A"), want, "{text:?}");
        }
    }

    #[test]
    fn elements_without_a_default_are_seen_in_the_text() {
        for (text, want) in [
            ("@interface A { int max(); }", &[("max", 1)][..]),
            ("int max ( ) ;", &[("max", 1)]),
            ("int max\n(\n)\n;", &[("max", 1)]),
            ("int max(); int max(); int b();", &[("max", 2), ("b", 1)]),
            ("int max() default 0;", &[]),
            ("int größe(); // é", &[("größe", 1)]),
            ("é();é", &[("é", 1)]),
            ("f(g());", &[]),
            ("int max(int é);", &[]),
            ("();", &[]),
            ("max()", &[]),
            ("max(é", &[]),
            ("max(", &[]),
            ("(", &[]),
            ("é", &[]),
            ("", &[]),
        ] {
            let want: HashMap<&str, usize> = want.iter().copied().collect();
            assert_eq!(required(text), want, "{text:?}");
        }
    }

    #[test]
    fn annotation_names_are_seen_in_the_text() {
        for (text, want) in [
            ("public @interface A {}", &["A"][..]),
            ("@interface\n  A{} @interface B {}", &["A", "B"]),
            ("é @interface Größe {} é", &["Größe"]),
            ("interface A {}", &[]),
            ("@interfaces A {}", &[]),
            ("@interface {", &[]),
            ("@interface é", &["é"]),
            ("@interface ", &[]),
            ("@interface", &[]),
            ("", &[]),
        ] {
            assert_eq!(annotations(text).collect::<Vec<_>>(), want, "{text:?}");
        }
    }

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[[&str; 4]]) -> (usize, bool) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .zip(["p/A.java", "p/U.java"])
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
        let peak = reparsed::peak_of(|| run(&files, &[], &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_an_element_became_required() {
        const ONE: &str = "package p;\n\n@interface A {\n    String name();\n}\n";
        const TWO: &str = "package p;\n\n@interface A {\n    String name();\n    int max();\n}\n";
        const DEFAULTED: &str =
            "package p;\n\n@interface A {\n    String name();\n    int max() default 0;\n}\n";
        const EDITED: &str =
            "package p;\n\n@interface A {\n    String name();\n    int N = 1;\n}\n";
        const USE: &str = "package p;\n\n@A(name = \"x\")\nclass U {\n}\n";
        const OTHER: &str = "package p;\n\n@Ab\nclass U {\n    A a;\n}\n";
        const FULL: &str = "package r;\n\n@p.A(name = \"x\")\nclass U {\n}\n";
        const FULL_OTHER: &str = "package r;\n\n@p.Ab\nclass U {\n    p.A a;\n}\n";
        const NESTED: &str =
            "package p;\n\nclass O {\n    @interface A {\n        String name();\n    }\n}\n";
        const NESTED_USE: &str = "package p;\n\n@O.A(name = \"x\")\nclass U {\n}\n";
        let nested = |element: &str| {
            let to = format!("name();\n        {element}\n");
            NESTED.replace("name();\n", &to)
        };
        let (wide, wide_defaulted) = (nested("int max();"), nested("int max() default 0;"));
        let nested_used = ["", "", NESTED_USE, NESTED_USE];
        let used = ["", "", USE, USE];
        let a = [ONE, TWO, ONE, TWO];
        assert_eq!(cost(&[a, used]), (1, true));
        assert_eq!(cost(&[[DEFAULTED, TWO, DEFAULTED, TWO], used]), (1, true));
        assert_eq!(
            cost(&[[NESTED, &wide, NESTED, &wide], nested_used]),
            (1, true)
        );
        for (name, files) in [
            (
                "a default, nested",
                [
                    [NESTED, &wide_defaulted, NESTED, &wide_defaulted],
                    nested_used,
                ],
            ),
            ("a default", [[ONE, DEFAULTED, ONE, DEFAULTED], used]),
            ("a constant", [[ONE, EDITED, ONE, EDITED], used]),
            ("a new annotation", [["", TWO, "", TWO], used]),
            ("no use of the name", [a, ["", "", OTHER, OTHER]]),
            (
                "a default, and a full name",
                [[ONE, DEFAULTED, ONE, DEFAULTED], ["", "", FULL, FULL]],
            ),
            (
                "no use of the full name",
                [a, ["", "", FULL_OTHER, FULL_OTHER]],
            ),
            ("a use on the same side", [a, ["", USE, "", USE]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }
}
