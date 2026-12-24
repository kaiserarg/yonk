//! Part of check 1, [`FindingKind::BrokenReference`]: one side makes a Java
//! class or method `final`, or a class `abstract`, and the other adds an
//! `extends`, an override or a `new` that this forbids. Git merges this
//! cleanly, but the result does not compile (`cannot inherit from final K`,
//! `K is abstract; cannot be instantiated`).
//!
//! # What counts
//!
//! A class or method is followed when every version of the merge declares it
//! once, in the same file and class and, for a method, with the same parameter
//! types, exactly one side added the modifier, and the merge kept it. It is
//! broken by
//!
//! - for a class now `final`: `class B extends K` and `new K() { .. }`;
//! - for a class now `abstract`: `new K(..)` without a body;
//! - for a method now `final`: a method with the same name and parameter types
//!   in a class, named or anonymous, that inherits from `K`.
//!
//! A file is reported when the other side added such a use to one of its types
//! and the merged text has one. The restricting side must have none at all:
//! otherwise it was broken before the merge, or misread here.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a merge with a Java file that can't be parsed (see [`looks_like_java`]);
//! a type name that is declared twice, is a type parameter, or is imported from
//! elsewhere; a type of another source tree (see [`sees`]); a type name used
//! inside a type with a supertype the merge doesn't show, from which it may
//! inherit a member type of that name; cyclic superclasses; a parameter type
//! that may mean different types in the two files (see
//! [`means_same`](Version::means_same)). Static and private methods override
//! nothing, nor does a method in another package when `K`'s is
//! package-private.
//!
//! Known misses: `K::new`, qualified names (`extends p.K`), types imported with
//! `.*`, a method or class that is new or whose parameter types changed too,
//! parameters whose type is a type parameter, a static method that hides a
//! `final` one, and a declaration whose line the restricting side also changed
//! before its name.
//!
//! # Cost
//!
//! A comparison of the changed lines of each Java file a side changed. Only
//! when a declaration there may have gained a modifier: one walk of that file's
//! four versions. Only when one did: one walk of every merged Java file, and
//! then, only if one has a forbidden use, of the other versions that differ
//! from it.

use super::paths_rust::{children, text};
use super::{walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use tree_sitter::{Node, Tree};

/// Words that may stand before a declaration.
const MODIFIERS: &[&str] = &[
    "public",
    "protected",
    "private",
    "static",
    "final",
    "abstract",
    "synchronized",
    "native",
    "strictfp",
    "sealed",
    "non-sealed",
];

/// Common types of `java.lang`, which every file sees without an import.
const JAVA_LANG: &[&str] = &[
    "Object",
    "String",
    "CharSequence",
    "StringBuilder",
    "Number",
    "Integer",
    "Long",
    "Short",
    "Byte",
    "Character",
    "Boolean",
    "Double",
    "Float",
    "Class",
    "Throwable",
    "Exception",
    "RuntimeException",
    "Runnable",
    "Iterable",
    "Comparable",
];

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
            [OURS, THEIRS]
                .iter()
                .any(|&v| may_restrict(f.src[BASE], f.src[v]))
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
        targets.extend(restricted(file, files.get(file)?)?);
    }
    if targets.is_empty() || opaque.iter().any(|text| looks_like_java(text)) {
        return Some(Vec::new());
    }
    let merged = Version::new(files, MERGED, opaque, None)?;
    let mut broken: Vec<(&Target, Uses)> = targets.iter().map(|t| (t, merged.uses(t))).collect();
    broken.retain(|(_, uses)| !uses.is_empty());
    if broken.is_empty() {
        return Some(Vec::new());
    }
    let base = Version::new(files, BASE, opaque, Some(&merged))?;
    let ours = Version::new(files, OURS, opaque, Some(&merged))?;
    let theirs = Version::new(files, THEIRS, opaque, Some(&merged))?;

    let mut out = Vec::new();
    for (t, uses) in broken {
        let (side, other) = match t.side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        if !side.uses(t).is_empty() {
            continue; // Broken before the merge.
        }
        let (before, after) = (base.uses(t), other.uses(t));
        let mut by_file: BTreeMap<usize, BTreeSet<(Form, String)>> = BTreeMap::new();
        for (at, _) in uses {
            let count = |uses: &Uses| uses.get(&at).copied().unwrap_or(0);
            if count(&after) > count(&before) {
                let (file, form, ty) = at;
                by_file.entry(file).or_default().insert((form, ty));
            }
        }
        for (file, added) in by_file {
            out.push(Finding {
                path: files.get(file)?.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: t.method.as_ref().map_or(t.name, |m| m.name).to_string(),
                side: Some(t.side),
                message: t.message(&added),
            });
        }
    }
    Some(out)
}

// ------------------------------------------------------------------- Gate

/// Whether `side` may have made a class or method of `base` `final` or
/// `abstract`: a line of `base` is gone, and a new one that declares the same
/// has more of these words, or a new line has one where that can't be told.
fn may_restrict(base: &str, side: &str) -> bool {
    if base == side || !["final", "abstract"].iter().any(|word| side.contains(word)) {
        return false;
    }
    let mut lines: HashMap<&str, isize> = HashMap::new();
    for line in base.lines() {
        *lines.entry(line.trim()).or_insert(0) += 1;
    }
    for line in side.lines() {
        *lines.entry(line.trim()).or_insert(0) -= 1;
    }
    // The fewest such words among the gone lines with each head.
    let mut gone: HashMap<String, usize> = HashMap::new();
    let mut new: Vec<(String, usize)> = Vec::new();
    for (line, n) in lines {
        if n == 0 {
            continue;
        }
        match head(line) {
            Head::Other => {}
            Head::Open => {
                if n < 0 {
                    return true;
                }
            }
            Head::Declares(head, words) if n > 0 => {
                let fewest = gone.entry(head).or_insert(words);
                *fewest = words.min(*fewest);
            }
            Head::Declares(head, words) => new.push((head, words)),
        }
    }
    new.iter()
        .any(|(head, words)| gone.get(head).is_some_and(|old| words > old))
}

/// What a line says about the modifiers of a class or method.
enum Head {
    /// Nothing.
    Other,
    /// It has `final` or `abstract`, but what that belongs to is not clear: the
    /// line has only modifiers, or starts with an annotation.
    Open,
    /// The start of a declaration, up to its name and without modifiers, and
    /// how many times it says `final` or `abstract`.
    Declares(String, usize),
}

fn head(line: &str) -> Head {
    let restricts = |word: &&str| matches!(*word, "final" | "abstract");
    if line.starts_with('@') {
        // The first `(` may be the annotation's.
        return match line.split_whitespace().any(|word| restricts(&word)) {
            true => Head::Open,
            false => Head::Other,
        };
    }
    // A `=` before the `(` starts the value of a variable.
    let end = line.find(['(', '=', ';']).unwrap_or(line.len());
    let mut is_declaration = line.get(end..).is_some_and(|rest| rest.starts_with('('));
    let (mut head, mut count) = (String::new(), 0);
    let mut words = line.get(..end).unwrap_or(line).split_whitespace();
    while let Some(word) = words.next() {
        if MODIFIERS.contains(&word) {
            count += usize::from(restricts(&word));
            continue;
        }
        head.push_str(word);
        head.push(' ');
        if word == "class" {
            let name = words.next().unwrap_or("");
            let is_name = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
            head.push_str(name.split(|c| !is_name(c)).next().unwrap_or(name));
            is_declaration = true;
            break;
        }
    }
    match (head.is_empty(), count) {
        (true, 0) => Head::Other,
        (true, _) => Head::Open,
        _ if is_declaration => Head::Declares(head, count),
        _ => Head::Other,
    }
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

/// How a use breaks the new modifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Form {
    /// `class B extends K`
    Subclass,
    /// `new K() { .. }`
    Anonymous,
    /// `new K()`
    New,
    Override,
}

/// A class or method that one side made `final` or `abstract`.
struct Target<'a> {
    file: usize,
    /// The class, or that of the method: its name, and `Outer.Inner`.
    name: &'a str,
    path: String,
    /// The method now `final`; `None` for the class itself.
    method: Option<TargetMethod<'a>>,
    /// The class is now `abstract`, not `final`.
    is_abstract: bool,
    side: MergeSide,
}

struct TargetMethod<'a> {
    name: &'a str,
    /// The text of each parameter's type.
    params: Vec<String>,
    /// Who can see it on the side that adds the uses.
    vis: Vis,
    /// It is package-private there or in the merge.
    in_package: bool,
}

impl Target<'_> {
    fn message(&self, added: &BTreeSet<(Form, String)>) -> String {
        let of = |form: Form| -> Vec<&str> {
            let added = added.iter().filter(|(f, _)| *f == form);
            added.map(|(_, ty)| ty.as_str()).collect()
        };
        let places = |types: Vec<&str>| {
            let types: Vec<String> = types.iter().map(|ty| format!("`{ty}`")).collect();
            types.join(", ")
        };
        let mut uses: Vec<String> = of(Form::Subclass)
            .into_iter()
            .map(|ty| {
                let name = ty.rsplit('.').next().unwrap_or(ty);
                format!("`class {name} extends {}`", self.name)
            })
            .collect();
        for (form, what) in [
            (Form::Anonymous, "an anonymous subclass of it".to_string()),
            (Form::New, format!("`new {}()`", self.name)),
            (Form::Override, "an override of it".to_string()),
        ] {
            let types = of(form);
            if !types.is_empty() {
                uses.push(format!("{what} in {}", places(types)));
            }
        }
        let method = self.method.as_ref();
        format!(
            "{} made `{}{}` {}, but {} added {}",
            self.side.name(),
            self.path,
            method.map_or(String::new(), |m| format!(".{}", m.name)),
            if self.is_abstract {
                "abstract"
            } else {
                "final"
            },
            self.side.other().name(),
            uses.join(", "),
        )
    }
}

/// The classes and methods of `f` that exactly one side made `final` or
/// `abstract`. `None` if a version can't be read.
fn restricted<'a>(file: usize, f: &FileAnalysis<'a>) -> Option<Vec<Target<'a>>> {
    let versions = [
        JavaFile::read(f, BASE)?,
        JavaFile::read(f, OURS)?,
        JavaFile::read(f, THEIRS)?,
        JavaFile::read(f, MERGED)?,
    ];
    let mut out = Vec::new();
    for ty in versions[MERGED].types.iter().filter(|ty| ty.is_class) {
        let [Some(b), Some(o), Some(t), Some(m)] = versions.each_ref().map(|v| v.class(&ty.path))
        else {
            continue;
        };
        let all = [b, o, t, m];
        let target = |side, is_abstract, method| Target {
            file,
            name: m.name,
            path: m.path.clone(),
            method,
            is_abstract,
            side,
        };
        if let Some(side) = added_by(all.map(|ty| ty.is_abstract)) {
            out.push(target(side, true, None));
        }
        if let Some(side) = added_by(all.map(|ty| ty.is_final)) {
            out.push(target(side, false, None));
            continue; // Every override needs a subclass.
        }
        for method in m.methods.iter().filter(|m| m.is_final) {
            let Some(params) = &method.params else {
                continue;
            };
            let [Some(b), Some(o), Some(t), Some(m)] =
                all.map(|ty| ty.method(method.name, params.iter().map(|p| p.text.as_str())))
            else {
                continue;
            };
            let all = [b, o, t, m];
            let Some(side) = added_by(all.map(|m| m.is_final)) else {
                continue;
            };
            if all.iter().any(|m| m.is_static || m.vis == Vis::Private) {
                continue;
            }
            let vis = match side {
                MergeSide::Ours => t.vis,
                MergeSide::Theirs => o.vis,
            };
            let method = TargetMethod {
                name: method.name,
                params: params.iter().map(|p| p.text.clone()).collect(),
                vis,
                in_package: vis == Vis::Package || m.vis == Vis::Package,
            };
            out.push(target(side, false, Some(method)));
        }
    }
    Some(out)
}

/// The only side that added a modifier the merge has, given which versions
/// have it.
fn added_by([base, ours, theirs, merged]: [bool; 4]) -> Option<MergeSide> {
    match (base, ours, theirs, merged) {
        (false, true, false, true) => Some(MergeSide::Ours),
        (false, false, true, true) => Some(MergeSide::Theirs),
        _ => None,
    }
}

// --------------------------------------------------------------- One file

/// Who can see a declaration, fewest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Vis {
    Private,
    Package,
    Protected,
    Public,
}

/// The type of a parameter.
struct Param<'a> {
    /// Without whitespace, `[]` after the name included; `T[]` for `T...`.
    text: String,
    /// Every type name in it.
    names: Vec<&'a str>,
}

struct Method<'a> {
    name: &'a str,
    /// `None` if one has a form not read.
    params: Option<Vec<Param<'a>>>,
    vis: Vis,
    is_static: bool,
    is_final: bool,
}

/// A type one version of a file declares.
struct Type<'a> {
    /// Empty for a body without a name.
    name: &'a str,
    /// `Outer.Inner`
    path: String,
    /// Declared with `class`.
    is_class: bool,
    is_final: bool,
    is_abstract: bool,
    top_level: bool,
    /// The type whose body it is in.
    outer: Option<usize>,
    range: Range<usize>,
    /// Where its simple name reaches it.
    scope: Range<usize>,
    /// What a class `extends`, or an anonymous one is made from, if that can be
    /// read.
    superclass: Option<&'a str>,
    /// The simple names of all its supertypes; `None` for a form not read.
    supers: Vec<Option<&'a str>>,
    methods: Vec<Method<'a>>,
}

impl<'a> Type<'a> {
    /// The only method with this name and these parameter types.
    fn method<'p>(
        &self,
        name: &str,
        params: impl Iterator<Item = &'p str> + Clone,
    ) -> Option<&Method<'a>> {
        let mut found = self.methods.iter().filter(|m| {
            let own = m.params.iter().flatten().map(|p| p.text.as_str());
            m.name == name && m.params.is_some() && own.eq(params.clone())
        });
        found.next().filter(|_| found.next().is_none())
    }
}

/// `new K(..)` without a body.
struct New<'a> {
    name: &'a str,
    at: usize,
    within: usize,
}

/// What one version of a file declares and uses.
#[derive(Default)]
struct JavaFile<'a> {
    /// The source tree the file is in; `None` without a path.
    root: Option<&'a str>,
    package: Option<&'a str>,
    /// Single imports, static ones too: the simple name, the full path.
    imports: Vec<(&'a str, &'a str)>,
    /// The `a.b` of each `import a.b.*`.
    wildcards: BTreeSet<&'a str>,
    type_params: HashSet<&'a str>,
    types: Vec<Type<'a>>,
    news: Vec<New<'a>>,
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
                let full = text(path, src)?;
                if children(node).iter().any(|c| c.kind() == "asterisk") {
                    self.wildcards.insert(full);
                } else {
                    let name = path.child_by_field_name("name").unwrap_or(path);
                    self.imports.push((text(name, src)?, full));
                }
            }
            "type_parameter" => {
                let name = children(node)
                    .into_iter()
                    .find(|c| c.kind() == "type_identifier")?;
                self.type_params.insert(text(name, src)?);
            }
            "method_declaration" => {
                let modifiers = modifiers(node);
                let has = |kind: &str| modifiers.iter().any(|m| m.kind() == kind);
                let method = Method {
                    name: text(node.child_by_field_name("name")?, src)?,
                    params: params(node.child_by_field_name("parameters")?, src),
                    vis: match () {
                        () if has("public") => Vis::Public,
                        () if has("protected") => Vis::Protected,
                        () if has("private") => Vis::Private,
                        () => Vis::Package,
                    },
                    is_static: has("static"),
                    is_final: has("final"),
                };
                self.types.get_mut(within?)?.methods.push(method);
            }
            "object_creation_expression" => {
                let parts = children(node);
                // Not `outer.new K()`, which names a member of `outer`'s type.
                let is_plain = parts.first().is_some_and(|c| c.kind() == "new")
                    && !parts.iter().any(|c| c.kind() == "class_body");
                let name = node
                    .child_by_field_name("type")
                    .and_then(|n| simple_type(n, src));
                if let (true, Some(name), Some(within)) = (is_plain, name, within) {
                    self.news.push(New {
                        name,
                        at: node.start_byte(),
                        within,
                    });
                }
            }
            _ => {}
        }
        Some(())
    }

    /// The only type at `path`, if it is a class.
    fn class(&self, path: &str) -> Option<&Type<'a>> {
        let mut found = self
            .types
            .iter()
            .filter(|ty| !ty.name.is_empty() && ty.path == path);
        let only = found.next().filter(|_| found.next().is_none());
        only.filter(|ty| ty.is_class)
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
    let name = match node.kind() {
        "class_body" => "",
        _ => text(node.child_by_field_name("name")?, src)?,
    };
    let path = match outer {
        Some(t) => format!("{}.{name}", types.get(t)?.path),
        None => name.to_string(),
    };
    let mut superclass = None;
    let mut supers = Vec::new();
    // The supertype of an enum constant's body is the enum around it.
    if parent.kind() == "object_creation_expression" {
        let plain = children(parent).first().is_some_and(|c| c.kind() == "new");
        let ty = parent.child_by_field_name("type").filter(|_| plain);
        superclass = ty.and_then(|n| simple_type(n, src));
        supers.push(superclass);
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
            for ty in lists.into_iter().flat_map(children) {
                if ty.is_named() {
                    let ty = simple_type(ty, src);
                    if child.kind() == "superclass" {
                        superclass = ty;
                    }
                    supers.push(ty);
                }
            }
        }
    }
    let modifiers = modifiers(node);
    let has = |kind: &str| modifiers.iter().any(|m| m.kind() == kind);
    Some(Type {
        name,
        path,
        is_class: node.kind() == "class_declaration",
        is_final: has("final"),
        is_abstract: has("abstract"),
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
        superclass,
        supers,
        methods: Vec::new(),
    })
}

/// The modifiers and annotations of a declaration.
fn modifiers(node: Node) -> Vec<Node> {
    children(node)
        .into_iter()
        .filter(|c| c.kind() == "modifiers")
        .flat_map(children)
        .collect()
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

/// The types in a parameter list; `None` if one has a form not read.
fn params<'a>(list: Node, src: &'a str) -> Option<Vec<Param<'a>>> {
    let mut out = Vec::new();
    for p in children(list) {
        let (ty, end) = match p.kind() {
            "formal_parameter" => {
                let end = match p.child_by_field_name("dimensions") {
                    Some(d) => text(d, src)?,
                    None => "",
                };
                (p.child_by_field_name("type")?, end)
            }
            "spread_parameter" => {
                let ty = children(p).into_iter().find(|c| c.kind() != "modifiers")?;
                (ty, "[]")
            }
            "receiver_parameter" => continue,
            _ if p.is_named() => return None,
            _ => continue,
        };
        let mut names = Vec::new();
        type_names(ty, src, &mut names)?;
        let written = text(ty, src)?.chars().chain(end.chars());
        out.push(Param {
            text: written.filter(|c| !c.is_whitespace()).collect(),
            names,
        });
    }
    Some(out)
}

/// Add every type name in the type `node`. `None` for a dotted name, an
/// annotation or a comment, which the text would not compare well.
///
/// Iterative, like [`walk`]: a deeply nested type must not overflow the stack.
fn type_names<'a>(node: Node, src: &'a str, out: &mut Vec<&'a str>) -> Option<()> {
    // The cursor can't leave `node`.
    let mut cursor = node.walk();
    loop {
        let node = cursor.node();
        match node.kind() {
            "type_identifier" => out.push(text(node, src)?),
            "scoped_type_identifier" | "annotation" | "marker_annotation" => return None,
            _ if node.is_extra() => return None,
            _ => {}
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return Some(());
            }
        }
    }
}

// ----------------------------------------------------------------- Syntax

// These have twins in `visibility_java.rs` and `override_java.rs`, which are
// private there.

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

/// How many uses a modifier forbids, by file, form and type path.
type Uses = BTreeMap<(usize, Form, String), usize>;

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
        let mut imports = here.imports.iter().filter(|i| i.0 == name).peekable();
        let found = if imports.peek().is_some() {
            let full = format!("{package}.{name}");
            imports.all(|i| i.1 == full)
        } else {
            from == package
        };
        found.then_some((to, t))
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

    /// The superclass of `t`, if that is certain. What `t` itself inherits is
    /// not in scope there.
    fn superclass(&self, t: At) -> Option<At> {
        let ty = self.get(t)?;
        let found = self.lookup(t.0, ty.superclass?, ty.range.start)?;
        if let Some(outer) = ty.outer {
            self.shows_supers((t.0, outer))?;
        }
        Some(found)
    }

    /// The uses that the new modifier of `t` forbids.
    fn uses(&self, t: &Target) -> Uses {
        let mut out = Uses::new();
        let Some(class) = self.class(t) else {
            return out;
        };
        let mut add = |file: usize, form: Form, within: usize| {
            let label = self.files.get(file).and_then(|f| f.label(within));
            if let Some(label) = label {
                *out.entry((file, form, label.to_string())).or_insert(0) += 1;
            }
        };
        for (file, here) in self.files.iter().enumerate() {
            if t.is_abstract {
                for new in here.news.iter().filter(|new| new.name == t.name) {
                    if self.lookup(file, t.name, new.at) == Some(class)
                        && self.shows_supers((file, new.within)).is_some()
                    {
                        add(file, Form::New, new.within);
                    }
                }
                continue;
            }
            for (i, ty) in here.types.iter().enumerate() {
                if let Some(target) = &t.method {
                    let params = || target.params.iter().map(String::as_str);
                    let overrides = ty
                        .method(target.name, params())
                        .is_some_and(|m| self.overrides((file, i), m, class, target).is_some());
                    if overrides {
                        add(file, Form::Override, i);
                    }
                } else if ty.superclass == Some(t.name) && self.superclass((file, i)) == Some(class)
                {
                    let form = match ty.name {
                        "" => Form::Anonymous,
                        _ => Form::Subclass,
                    };
                    add(file, form, i);
                }
            }
        }
        out
    }

    /// The class of `t` in this version, unless it inherits from itself.
    fn class(&self, t: &Target) -> Option<At> {
        let &[class] = self.by_name.get(t.name)?.as_slice() else {
            return None;
        };
        if class.0 != t.file || self.get(class)?.path != t.path {
            return None;
        }
        let mut seen = HashSet::from([class]);
        let mut at = class;
        while let Some(up) = self.superclass(at) {
            if !seen.insert(up) {
                return None;
            }
            at = up;
        }
        Some(class)
    }

    /// `Some` if `method` of the type `t`, which has the name and the written
    /// parameters of `target`, surely overrides that method of `class`.
    fn overrides(&self, t: At, method: &Method, class: At, target: &TargetMethod) -> Option<()> {
        // One that fewer can see does not compile without the `final` either.
        if method.is_static || method.vis < target.vis {
            return None;
        }
        let package = |file: usize| self.files.get(file)?.package;
        let mut seen = HashSet::from([t]);
        let mut at = t;
        while at != class || seen.len() == 1 {
            let same_package =
                at.0 == class.0 || package(at.0).is_some_and(|here| Some(here) == package(class.0));
            if target.in_package && !same_package {
                return None;
            }
            at = self.superclass(at)?;
            if !seen.insert(at) {
                return None;
            }
        }
        let params = method.params.as_ref()?;
        let mut names = params.iter().flat_map(|p| &p.names).peekable();
        if names.peek().is_some() {
            // Either class may inherit a member type of such a name.
            self.shows_supers(t)?;
            self.shows_supers(class)?;
        }
        names
            .all(|name| self.means_same(name, t.0, class.0) == Some(true))
            .then_some(())
    }

    /// Whether the type `name` surely is the same one in the files `a` and `b`,
    /// if no type there inherits another one.
    fn means_same(&self, name: &str, a: usize, b: usize) -> Option<bool> {
        let (here, there) = (self.files.get(a)?, self.files.get(b)?);
        let declared = self.by_name.get(name);
        let is_top = |t: &At| self.get(*t).is_some_and(|ty| ty.top_level);
        if here.type_params.contains(name)
            || there.type_params.contains(name)
            || declared.is_some_and(|types| !types.iter().all(is_top))
            || self.may_hide(name)
        {
            return Some(false);
        }
        if a == b {
            return Some(true);
        }
        let imports = |f: &JavaFile<'a>| -> BTreeSet<&'a str> {
            let named = f.imports.iter().filter(|i| i.0 == name);
            named.map(|i| i.1).collect()
        };
        let (from, to) = (imports(here), imports(there));
        if !from.is_empty() || !to.is_empty() {
            return Some(from.len() == 1 && from == to);
        }
        let same_scope = here.package.is_some()
            && here.package == there.package
            && here.wildcards == there.wildcards;
        Some(same_scope || (declared.is_none() && JAVA_LANG.contains(&name)))
    }
}

#[cfg(test)]
mod tests {
    use super::may_restrict;

    #[test]
    fn only_a_new_modifier_on_a_declaration_opens_the_gate() {
        let base = "public class K<T> extends L {\n    public void run(int a) {\n        go();\n        Foo x = new Foo();\n    }\n\n    int f = 1;\n    int g;\n    K(int a) {}\n    @A(1) public void g() {}\n    public\n    void h() {}\n    final void i() {}\n}\n";
        for (name, from, to, want) in [
            ("nothing", "go();", "go();", false),
            ("body", "go();", "stop();", false),
            ("final field", "int g;", "final int g;", false),
            (
                "final field with a value",
                "int f = 1",
                "final int f = 1",
                false,
            ),
            ("final local", "Foo x =", "final Foo x =", false),
            ("final parameter", "run(int a)", "run(final int a)", false),
            (
                "new final class",
                "    int g;",
                "    static final class N {}\n    int g;",
                false,
            ),
            (
                "new final method",
                "    int g;",
                "    final void n() {}\n    int g;",
                false,
            ),
            ("public removed", "public void run", "void run", false),
            ("final removed", "final void i", "void i", false),
            ("other word", "go();", "go(); // finally abstracted", false),
            (
                "final class",
                "public class K",
                "public final class K",
                true,
            ),
            (
                "abstract class",
                "public class K",
                "public abstract class K",
                true,
            ),
            (
                "final method",
                "public void run",
                "public final void run",
                true,
            ),
            (
                "and a parameter",
                "public void run(",
                "final void run(int b, ",
                true,
            ),
            (
                "and a supertype",
                "public class K<T> extends L",
                "final class K<T>",
                true,
            ),
            (
                "after an annotation",
                "@A(1) public",
                "@A(1) public final",
                true,
            ),
            (
                "on its own line",
                "    public\n",
                "    public final\n",
                true,
            ),
            ("on a new line", "    void h", "    final\n    void h", true),
        ] {
            let side = base.replacen(from, to, 1);
            assert_eq!(side == base, name == "nothing", "{name}");
            assert_eq!(may_restrict(base, &side), want, "{name}\n{side}");
        }
    }
}
