//! Part of check 1, [`FindingKind::BrokenReference`]: one side makes a Java
//! method, field or constructor private or package-private, the other adds a
//! use of it from outside. Git merges this cleanly, but the result does not
//! compile (`run() has private access in K`).
//!
//! # What counts
//!
//! A member is followed when every version of the merge declares it once, in
//! the same file and type and with the same parameter types, one side narrowed
//! who can see it, the other side left that alone, and the merge kept the
//! narrower form. A use is `k.run(..)`, `k.f`, the same on `this.k`, `K.run(..)`,
//! `new K(..)`, `new K(..).run(..)`, or a method reference `k::run`,
//! `this.k::run` or `K::run`, where `k` is a variable with a written type. It
//! is *out of reach* when the old visibility allowed it, the new one does not,
//! and no overload it can see takes as many arguments. How many a method reference passes depends on where
//! it is used, so any overload it can see will do. A file is reported when the
//! other side added such a use to one of its types and the merged text has one.
//!
//! Files without a `package` share one when they are in the same source tree.
//!
//! A single static import, `import static p.K.run`, is a use too, called or not.
//! It brings every static member of that name, so it is out of reach only when
//! no method, field, enum constant or type `run` of `K` is left that its file
//! may see. An instance member or a `protected` one counts as seen, and so do
//! the `values()` and `valueOf(String)` that every enum has.
//!
//! The narrowing side must have none at all: otherwise it was broken before the
//! merge, or misread here.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a merge with a Java file that can't be parsed (see [`looks_like_java`]),
//! or, as Java without a `package` can't be told from other text, a member of
//! such a file when any file that can't be parsed mentions its type;
//! a type name that is declared twice, is a type parameter, or is
//! imported from elsewhere; a type of another source tree (see
//! [`sees`]); a type name used inside a type with a supertype the merge doesn't
//! show, from which it may inherit a member type of that name; a variable
//! declared outside the innermost type around the use, which may inherit another
//! one; a name that a pattern binds anywhere in the file; the methods of
//! `Object` and of enums; and what Lombok may generate.
//!
//! Known misses: `K::new`, method references on anything but a plain name or
//! `this.k` (`p.K::run`, `K<T>::run`, `a.b()::run`), `import static p.K.*`, a
//! static import through a subtype (`p.Sub.run`), of a member that only Lombok
//! makes static, from a type for which Lombok may generate a factory, or where
//! only an instance member of that name is still visible, inherited calls,
//! implicit constructors, chained receivers (`a.b().run()`), other uses on a
//! new object (`new K().f`, `new K()::run`, `(new K()).run()`,
//! `new p.K().run()`, `outer.new K().run()`, `new K() { .. }.run()`), methods and
//! fields of types with supertypes (which may inherit a visible one), types
//! imported with `.*`, uses in a type that extends or implements anything the
//! merge doesn't show, the JDK included, static calls (`K.run()`) in a file
//! with an `import static a.B.*`, a member whose parameter types changed too,
//! and a declaration whose line the narrowing side also changed before its
//! name.
//!
//! # Cost
//!
//! A comparison of the changed lines of each Java file a side changed. Only
//! when a declaration there may have been narrowed: one walk of that file's
//! four versions. Only when a member was: one walk of every merged Java file,
//! and then, only if one has a use out of reach, of the other versions that
//! differ from it.

use super::paths_rust::{children, text};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use tree_sitter::{Node, Tree};

// The lists and the helpers under "Syntax" have twins in `arity.rs` and
// `impls_java.rs`, which are private there.

/// Lombok annotations that generate constructors.
const LOMBOK_CONSTRUCTORS: &[&str] = &[
    "Data",
    "Value",
    "Builder",
    "SuperBuilder",
    "AllArgsConstructor",
    "RequiredArgsConstructor",
    "NoArgsConstructor",
    "StandardException",
];

/// Methods every class has from `Object`.
const OBJECT_METHODS: &[&str] = &[
    "equals",
    "hashCode",
    "toString",
    "getClass",
    "notify",
    "notifyAll",
    "wait",
    "clone",
    "finalize",
];

/// The public static methods every enum has.
const ENUM_STATIC_METHODS: &[&str] = &["valueOf", "values"];

/// Methods every enum has besides those of `Object`.
const ENUM_METHODS: &[&str] = &[
    "name",
    "ordinal",
    "compareTo",
    "valueOf",
    "values",
    "getDeclaringClass",
    "describeConstable",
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
                .any(|&v| may_narrow(f.src[BASE], f.src[v]))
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

/// What one finding is about: the file of the uses, the member's type path, kind
/// and name, and the side that narrowed it.
type Group<'t> = (usize, &'t str, Kind, &'t str, MergeSide);

fn findings(files: &[&FileAnalysis], gated: &[usize], opaque: &[&str]) -> Option<Vec<Finding>> {
    let mut targets = Vec::new();
    for &file in gated {
        targets.extend(narrowed(file, files.get(file)?, opaque)?);
    }
    if targets.is_empty() || opaque.iter().any(|text| looks_like_java(text)) {
        return Some(Vec::new());
    }
    let wanted: HashSet<&str> = targets.iter().map(|t| t.name).collect();
    let merged = Version::new(files, MERGED, &wanted, None)?;
    targets.retain(|t| !merged.out_of_reach(t).is_empty());
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let base = Version::new(files, BASE, &wanted, Some(&merged))?;
    let ours = Version::new(files, OURS, &wanted, Some(&merged))?;
    let theirs = Version::new(files, THEIRS, &wanted, Some(&merged))?;

    // The types with a broken use, by file, member and side; overloads that
    // one call may mean are one member.
    let mut broken: BTreeMap<Group, (&Target, Forms, BTreeSet<String>)> = BTreeMap::new();
    for t in &targets {
        let (side, other) = match t.side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        if !side.out_of_reach(t).is_empty() {
            continue; // Broken before the merge.
        }
        let (before, after) = (base.out_of_reach(t), other.out_of_reach(t));
        for (at, _) in merged.out_of_reach(t) {
            let count = |uses: &Uses| uses.get(&at).copied().unwrap_or(0);
            if count(&after) > count(&before) {
                let (file, label, form) = at;
                let (_, forms, types) = broken
                    .entry((file, &t.path, t.kind, t.name, t.side))
                    .or_insert_with(|| (t, Forms::default(), BTreeSet::new()));
                match form {
                    Form::Call => forms.others = true,
                    Form::Reference => forms.references = true,
                    Form::Import => {
                        forms.import = Some(label);
                        continue;
                    }
                }
                types.insert(label);
            }
        }
    }
    let found = broken
        .into_iter()
        .map(|((file, ..), (t, forms, types))| Finding {
            path: files.get(file).and_then(|f| f.path).map(str::to_string),
            kind: FindingKind::BrokenReference,
            symbol: t.name.to_string(),
            side: Some(t.side),
            message: t.message(&forms, &types),
        });
    Some(found.collect())
}

// ------------------------------------------------------------------- Gate

/// Whether `side` may have narrowed the visibility of a declaration: a line of
/// `base` is gone, and a new one differs from it, up to the parameters or the
/// value, by lower visibility.
fn may_narrow(base: &str, side: &str) -> bool {
    if base == side {
        return false;
    }
    let mut lines: HashMap<&str, isize> = HashMap::new();
    for line in base.lines() {
        *lines.entry(line).or_insert(0) += 1;
    }
    for line in side.lines() {
        *lines.entry(line).or_insert(0) -= 1;
    }
    let mut gone: HashMap<String, i32> = HashMap::new();
    let mut new: Vec<(String, i32)> = Vec::new();
    for (line, n) in lines {
        if n == 0 || line.trim().is_empty() {
            continue;
        }
        let (head, rank) = head(line);
        // A line with nothing but modifiers of this kind.
        if head.is_empty() && ((n > 0 && rank > 0) || (n < 0 && rank < 0)) {
            return true;
        }
        if n > 0 {
            let most = gone.entry(head).or_insert(rank);
            *most = rank.max(*most);
        } else {
            new.push((head, rank));
        }
    }
    new.iter()
        .any(|(head, rank)| gone.get(head).is_some_and(|old| rank < old))
}

/// The start of a declaration on `line` without its visibility, and a number
/// that is lower the fewer can see it.
fn head(line: &str) -> (String, i32) {
    let line = line.trim();
    let end = match line.starts_with('@') {
        true => line.len(), // The first `(` may be an annotation's.
        false => line.find(['(', '=', ';']).unwrap_or(line.len()),
    };
    let (mut head, mut rank) = (String::new(), 0);
    for word in line.get(..end).unwrap_or(line).split_whitespace() {
        match word {
            "public" => rank += 2,
            "protected" => rank += 1,
            "private" => rank -= 1,
            _ => {
                head.push_str(word);
                head.push(' ');
            }
        }
    }
    (head, rank)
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

/// Who can see a declaration, fewest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Vis {
    Private,
    Package,
    Protected,
    Public,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Kind {
    Method,
    Constructor,
    Field,
}

/// A member that one side narrowed.
struct Target<'a> {
    file: usize,
    /// The type that declares it, `Outer.Inner`.
    path: String,
    kind: Kind,
    /// The type's own name for a constructor.
    name: &'a str,
    /// Its parameter count, and whether the last is `T...`.
    params: (usize, bool),
    side: MergeSide,
    /// Who could see it, the type included, and who can now.
    old: Vis,
    new: Vis,
    /// Every merged member of the same kind and name.
    overloads: Vec<(Vis, (usize, bool))>,
    /// For a static import of it: who could write one, the types around it
    /// included, and the most that can see any merged member of that name.
    /// `None` if it can't be imported or that is unclear.
    imported: Option<(Vis, Vis)>,
}

/// How the uses of one finding are written.
#[derive(Default)]
struct Forms {
    /// `K::run`
    references: bool,
    /// Anything else in a type
    others: bool,
    /// The path in `import static p.K.run`
    import: Option<String>,
}

impl Target<'_> {
    fn message(&self, forms: &Forms, types: &BTreeSet<String>) -> String {
        let vis = match self.new {
            Vis::Private => "private",
            _ => "package-private",
        };
        let (what, usage) = match self.kind {
            Kind::Method => (
                format!("`{}.{}`", self.path, self.name),
                match (forms.references, forms.others) {
                    (true, true) => "use of it",
                    (true, false) => "method reference to it",
                    (false, _) => "call of it",
                }
                .into(),
            ),
            Kind::Field => (format!("`{}.{}`", self.path, self.name), "use of it".into()),
            Kind::Constructor => (
                format!("the constructor of `{}`", self.path),
                format!("`new {}(..)`", self.name),
            ),
        };
        let mut added = Vec::new();
        if let Some(path) = &forms.import {
            added.push(format!("`import static {path}`"));
        }
        if !types.is_empty() {
            let types: Vec<String> = types.iter().map(|t| format!("`{t}`")).collect();
            added.push(format!("a {usage} in {}", types.join(", ")));
        }
        format!(
            "{} made {what} {vis}, but {} added {}",
            self.side.name(),
            self.side.other().name(),
            added.join(" and "),
        )
    }
}

/// The members of `f` that exactly one side narrowed. `None` if a version
/// can't be read.
fn narrowed<'a>(file: usize, f: &FileAnalysis<'a>, opaque: &[&str]) -> Option<Vec<Target<'a>>> {
    let none = HashSet::new();
    let read = |v: usize| JavaFile::read(f, v, &none);
    let versions = [read(BASE)?, read(OURS)?, read(THEIRS)?, read(MERGED)?];
    let [base, ours, theirs, merged] = versions.each_ref().map(JavaFile::members);
    let [_, in_ours, in_theirs, in_merged] = &versions;
    let no_package = versions.iter().any(|v| v.package.is_none());
    let mut out = Vec::new();
    for (key, b) in &base {
        let (Some(b), Some(Some(o)), Some(Some(t)), Some(Some(m))) =
            (b, ours.get(key), theirs.get(key), merged.get(key))
        else {
            continue;
        };
        let (side, narrow, other) = match (o.1.vis < b.1.vis, t.1.vis < b.1.vis) {
            (true, false) => (MergeSide::Ours, o, t),
            (false, true) => (MergeSide::Theirs, t, o),
            _ => continue,
        };
        let new = narrow.1.vis;
        if other.1.vis != b.1.vis || m.1.vis != new || new > Vis::Package {
            continue;
        }
        let (kind, name) = (b.1.kind, b.1.name);
        let unclear = match kind {
            Kind::Constructor => [b, o, t, m].iter().any(|(ty, _)| ty.generates_constructors),
            Kind::Method | Kind::Field => [b, o, t, m]
                .iter()
                .any(|(ty, _)| ty.has_supers || (kind == Kind::Field && ty.sets_fields)),
        };
        let inherited = kind == Kind::Method
            && (OBJECT_METHODS.contains(&name)
                || (b.0.is_special && ENUM_METHODS.contains(&name))
                // Lombok's, which write overloads or let it generate one.
                || f.src
                    .iter()
                    .any(|s| s.contains("@Delegate") || s.contains("Tolerate")));
        let elsewhere = ["class", "interface", "enum", "record"].iter().any(|word| {
            let text = format!("{word} {}", b.0.name);
            opaque.iter().any(|o| o.contains(&text))
        }) || (no_package && opaque.iter().any(|o| mentions(o, b.0.name)));
        if unclear || inherited || elsewhere {
            continue;
        }
        let mut overloads: Vec<_> =
            m.0.members
                .iter()
                .filter(|x| x.kind == kind && x.name == name)
                .map(|x| (x.vis, x.count()))
                .collect();
        if kind == Kind::Method && m.0.components.contains(&name) {
            overloads.push((Vis::Public, (0, false))); // The accessor.
        }
        let importable = kind != Kind::Constructor
            && [b, o, t, m].iter().all(|(ty, member)| {
                // Lombok's `staticName` adds a static method of any name.
                member.is_static && !ty.generates_constructors && !ty.sets_fields
            });
        let around = match side {
            MergeSide::Ours => in_theirs,
            MergeSide::Theirs => in_ours,
        }
        .visibility(other.0);
        let imported = around.filter(|_| importable).map(|around| {
            let left = overloads.iter().map(|o| o.0);
            let left = left.chain(in_merged.named(m.0, name)).max();
            (b.1.vis.min(around), left.unwrap_or(new))
        });
        out.push(Target {
            file,
            path: b.0.path.clone(),
            kind,
            name,
            params: b.1.count(),
            side,
            old: b.1.vis.min(other.0.vis),
            new,
            overloads,
            imported,
        });
    }
    // One import of a method and a field is one finding: that of the member
    // more could see, or the method.
    let rank = |t: &Target| t.imported.map(|i| (i.0, t.kind == Kind::Method));
    let twice: Vec<bool> = out
        .iter()
        .map(|t| {
            out.iter().any(|u| {
                (&u.path, u.name, u.side) == (&t.path, t.name, t.side) && rank(u) > rank(t)
            })
        })
        .collect();
    for (t, _) in out.iter_mut().zip(twice).filter(|(_, twice)| *twice) {
        t.imported = None;
    }
    Some(out)
}

/// Whether a member with these parameters takes `args` arguments.
fn accepts((params, varargs): (usize, bool), args: usize) -> bool {
    args == params || (varargs && args >= params.saturating_sub(1))
}

// --------------------------------------------------------------- One file

struct Member<'a> {
    kind: Kind,
    name: &'a str,
    /// The parameter types without whitespace; `T...` for varargs.
    params: Vec<String>,
    vis: Vis,
    /// Whether `static` is written, or it is an enum constant.
    is_static: bool,
}

impl Member<'_> {
    fn count(&self) -> (usize, bool) {
        let varargs = self.params.last().is_some_and(|p| p.ends_with("..."));
        (self.params.len(), varargs)
    }
}

/// A type one version of a file declares.
struct Type<'a> {
    /// Empty for a body without a name.
    name: &'a str,
    /// `Outer.Inner`
    path: String,
    vis: Vis,
    /// An interface or `@interface`: its members are public.
    is_interface: bool,
    /// An enum or record, whose constructors are not followed.
    is_special: bool,
    /// An enum, which has `values()` and `valueOf(String)` without writing them.
    is_enum: bool,
    top_level: bool,
    outer: Option<usize>,
    /// The top-level type around it, or itself.
    top: usize,
    range: Range<usize>,
    /// Where its simple name reaches it.
    scope: Range<usize>,
    has_supers: bool,
    /// The simple names of its supertypes; `None` for a form not read.
    supers: Vec<Option<&'a str>>,
    /// Lombok adds constructors.
    generates_constructors: bool,
    /// Lombok sets the visibility of fields.
    sets_fields: bool,
    members: Vec<Member<'a>>,
    /// The components of a record, each with a public accessor of that name.
    components: Vec<&'a str>,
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

#[derive(Debug, Clone, Copy)]
enum Receiver<'a> {
    /// `x.`, a variable or a type
    Name(&'a str),
    /// `this.x.`
    This(&'a str),
    /// `new X(..)`, itself or in front of `.`
    New(&'a str),
}

struct Use<'a> {
    kind: Kind,
    receiver: Receiver<'a>,
    /// How many arguments it passes; `None` for a method reference, which
    /// doesn't show that.
    args: Option<usize>,
    at: usize,
    within: usize,
}

/// What one version of a file declares and uses.
#[derive(Default)]
struct JavaFile<'a> {
    /// The source tree the file is in; `None` without a path.
    root: Option<&'a str>,
    package: Option<&'a str>,
    /// Single imports: the simple name, the full path, whether it is static.
    imports: Vec<(&'a str, &'a str, bool)>,
    /// Whether it has an `import static a.B.*`, which may bind a field of any
    /// name.
    static_glob: bool,
    type_params: HashSet<&'a str>,
    types: Vec<Type<'a>>,
    bindings: HashMap<&'a str, Vec<Binding<'a>>>,
    /// By the name of the member.
    uses: HashMap<&'a str, Vec<Use<'a>>>,
}

/// A member's type path, kind, name and parameter types.
type Key<'f> = (&'f str, Kind, &'f str, &'f [String]);

impl<'a> JavaFile<'a> {
    /// Version `v` of `f`, with its uses of members named in `wanted`. `None`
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

    /// Its members; `None` for a key it has twice.
    fn members(&self) -> HashMap<Key<'_>, Option<(&Type<'a>, &Member<'a>)>> {
        let mut out = HashMap::new();
        for ty in &self.types {
            for m in &ty.members {
                out.entry((ty.path.as_str(), m.kind, m.name, m.params.as_slice()))
                    .and_modify(|found| *found = None)
                    .or_insert(Some((ty, m)));
            }
        }
        out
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
            "import_declaration" => {
                let is_static = children(node).iter().any(|c| c.kind() == "static");
                let single = import(node, src);
                self.static_glob |= is_static && single.is_none();
                self.imports
                    .extend(single.map(|(name, path)| (name, path, is_static)));
            }
            "type_parameter" => {
                let name = children(node)
                    .into_iter()
                    .find(|c| c.kind() == "type_identifier")?;
                self.type_params.insert(text(name, src)?);
            }
            "method_declaration" | "constructor_declaration" => {
                let ty = self.types.get_mut(within?)?;
                let kind = match node.kind() {
                    "method_declaration" => Kind::Method,
                    _ if ty.is_special => return Some(()),
                    _ => Kind::Constructor,
                };
                ty.members.push(Member {
                    kind,
                    name: text(field("name")?, src)?,
                    params: params(field("parameters")?, src)?,
                    vis: visibility(node, ty.is_interface),
                    is_static: is_static(node),
                });
            }
            "field_declaration" | "constant_declaration" => {
                let ty = self.types.get_mut(within?)?;
                let vis = visibility(node, ty.is_interface);
                for d in declarators(node) {
                    let name = d.child_by_field_name("name")?;
                    ty.members.push(Member {
                        kind: Kind::Field,
                        name: text(name, src)?,
                        params: Vec::new(),
                        vis,
                        is_static: is_static(node),
                    });
                    bind(name, plain_type(node, d), ty.range.clone(), true)?;
                }
            }
            "enum_constant" => {
                let ty = self.types.get_mut(within?)?;
                ty.members.push(Member {
                    kind: Kind::Field,
                    name: text(field("name")?, src)?,
                    params: Vec::new(),
                    vis: Vis::Public,
                    is_static: true,
                });
                bind(field("name")?, None, ty.range.clone(), true)?;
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
                if is_field {
                    let record = self.types.get_mut(within?)?;
                    record.components.push(text(name, src)?);
                }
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
            "method_invocation"
            | "method_reference"
            | "field_access"
            | "object_creation_expression" => {
                if let (Some(within), Some((name, kind, receiver))) = (within, used(node, src)) {
                    if wanted.contains(name) {
                        let count = || {
                            field("arguments").map_or(0, |list| {
                                children(list).iter().filter(|c| c.is_named()).count()
                            })
                        };
                        let args = (node.kind() != "method_reference").then(count);
                        self.uses.entry(name).or_default().push(Use {
                            kind,
                            receiver,
                            args,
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

    /// The written type of the variable `name` at `u`, and where it is
    /// written; `None` if any of this is unclear.
    fn variable(&self, name: &str, u: &Use, this: bool) -> Option<(&'a str, usize)> {
        let all = self.bindings.get(name)?;
        let found = if this {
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

    /// Who can see `ty`, one of its types, and every type around it.
    fn visibility(&self, ty: &Type) -> Option<Vis> {
        let (mut vis, mut outer) = (ty.vis, ty.outer);
        while let Some(t) = outer {
            let around = self.types.get(t)?;
            vis = vis.min(around.vis);
            outer = around.outer;
        }
        Some(vis)
    }

    /// Who can see each member of `ty`, one of its types, that is called
    /// `name`, member types and an enum's implicit methods included.
    fn named<'s>(&'s self, ty: &'s Type, name: &'s str) -> impl Iterator<Item = Vis> + 's {
        let path = format!("{}.{name}", ty.path);
        let members = ty.members.iter().filter(move |m| m.name == name);
        let types = self.types.iter().filter(move |t| t.path == path);
        let implicit = ty.is_enum && ENUM_STATIC_METHODS.contains(&name);
        members
            .map(|m| m.vis)
            .chain(types.map(|t| t.vis))
            .chain(implicit.then_some(Vis::Public))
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
    let annotated = |with: &[&str]| {
        modifiers(node).into_iter().any(|m| {
            m.child_by_field_name("name")
                .and_then(|n| text(n, src))
                .and_then(|n| n.rsplit('.').next())
                .is_some_and(|n| with.contains(&n.trim()))
        })
    };
    Some(Type {
        name,
        path: around.map_or(name.to_string(), |o| format!("{}.{name}", o.path)),
        vis: visibility(node, around.is_some_and(|o| o.is_interface)),
        is_interface: matches!(
            node.kind(),
            "interface_declaration" | "annotation_type_declaration"
        ),
        is_special: matches!(node.kind(), "enum_declaration" | "record_declaration"),
        is_enum: node.kind() == "enum_declaration",
        top_level: parent.kind() == "program",
        outer,
        top: around.map_or(types.len(), |o| o.top),
        range: node.byte_range(),
        scope: match parent.kind() {
            "program" | "class_body" | "interface_body" | "annotation_type_body" => {
                parent.byte_range()
            }
            "enum_body_declarations" => parent.parent()?.byte_range(),
            // A local type, from its declaration on.
            _ => node.start_byte()..parent.end_byte(),
        },
        has_supers: node.kind() == "class_body"
            || children(node).iter().any(|c| {
                matches!(
                    c.kind(),
                    "superclass" | "super_interfaces" | "extends_interfaces"
                )
            }),
        supers: supers(node, parent, src),
        generates_constructors: annotated(LOMBOK_CONSTRUCTORS),
        sets_fields: annotated(&["FieldDefaults", "Value"]),
        members: Vec::new(),
        components: Vec::new(),
    })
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

/// The modifiers and annotations of a declaration.
fn modifiers(node: Node) -> Vec<Node> {
    children(node)
        .into_iter()
        .filter(|c| c.kind() == "modifiers")
        .flat_map(children)
        .collect()
}

fn visibility(node: Node, in_interface: bool) -> Vis {
    let written = modifiers(node).into_iter().find_map(|m| match m.kind() {
        "private" => Some(Vis::Private),
        "protected" => Some(Vis::Protected),
        "public" => Some(Vis::Public),
        _ => None,
    });
    written.unwrap_or(match in_interface {
        true => Vis::Public,
        false => Vis::Package,
    })
}

fn is_static(node: Node) -> bool {
    modifiers(node).iter().any(|m| m.kind() == "static")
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

/// The types in a parameter list, without whitespace.
fn params(list: Node, src: &str) -> Option<Vec<String>> {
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
                (ty, "...")
            }
            _ => continue,
        };
        let written = text(ty, src)?.chars().chain(end.chars());
        out.push(written.filter(|c| !c.is_whitespace()).collect());
    }
    Some(out)
}

/// The member that `node` uses, and on what; `None` for a form not followed.
fn used<'a>(node: Node, src: &'a str) -> Option<(&'a str, Kind, Receiver<'a>)> {
    if node.kind() == "object_creation_expression" {
        // Not `outer.new K()`.
        if children(node).first()?.kind() != "new" {
            return None;
        }
        let name = simple_type(node.child_by_field_name("type")?, src)?;
        return Some((name, Kind::Constructor, Receiver::New(name)));
    }
    let is_reference = node.kind() == "method_reference";
    let field = |name: &str| node.child_by_field_name(name);
    let (kind, object, member) = match node.kind() {
        "method_invocation" => (Kind::Method, field("object"), field("name")?),
        // Its parts have no field names.
        "method_reference" => {
            let parts = children(node);
            (Kind::Method, parts.first().copied(), *parts.last()?)
        }
        _ => (Kind::Field, field("object"), field("field")?),
    };
    // `K.this`, `K.super.run()`, `K::new`
    if member.kind() != "identifier" || children(node).iter().any(|c| c.kind() == "super") {
        return None;
    }
    let object = object?;
    let receiver = match object.kind() {
        "identifier" => Receiver::Name(text(object, src)?),
        "type_identifier" if is_reference => Receiver::Name(text(object, src)?),
        "field_access" => {
            let field = object.child_by_field_name("field")?;
            let of = object.child_by_field_name("object")?;
            if of.kind() != "this"
                || field.kind() != "identifier"
                || children(object).iter().any(|c| c.kind() == "super")
            {
                return None;
            }
            Receiver::This(text(field, src)?)
        }
        // Not `outer.new K().run()`, nor a subclass, `new K() { .. }.run()`.
        "object_creation_expression" if node.kind() == "method_invocation" => {
            let parts = children(object);
            if parts.first()?.kind() != "new" || parts.iter().any(|c| c.kind() == "class_body") {
                return None;
            }
            Receiver::New(simple_type(object.child_by_field_name("type")?, src)?)
        }
        _ => return None,
    };
    Some((text(member, src)?, kind, receiver))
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Form {
    /// A call, `new K(..)` or a use of a field
    Call,
    /// `K::run`
    Reference,
    /// `import static p.K.run`
    Import,
}

/// How many uses are out of reach, by file, type (the path for an import) and
/// form.
type Uses = BTreeMap<(usize, String, Form), usize>;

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
        // One declared inside these types would hide an inherited one, but
        // `private` reaches that from here, so there is nothing to report.
        let mut around = Some(within);
        while let Some(t) = around {
            if !self.shows_supers(file, t, name)? {
                return None;
            }
            around = self.files.get(file)?.types.get(t)?.outer;
        }
        Some(found)
    }

    /// Whether the merge shows every supertype of type `t` of `file`, and none
    /// has a field called `name`. `None` if a name can't be read.
    ///
    /// Any member type called `name` they have is then in `by_name`, where
    /// [`lookup`](Self::lookup) needs it to be the only one. The types around
    /// each of them must be shown as well: a member type those inherit would
    /// hide the supertype `lookup` finds.
    fn shows_supers(&self, file: usize, t: usize, name: &str) -> Option<bool> {
        if self.files.get(file)?.types.get(t)?.supers.is_empty() {
            return Some(true);
        }
        let mut todo = vec![(file, t)];
        let mut seen = HashSet::from([(file, t)]);
        while let Some((file, t)) = todo.pop() {
            let ty = self.files.get(file)?.types.get(t)?;
            let is_name = |m: &Member| m.kind == Kind::Field && m.name == name;
            if ty.members.iter().any(is_name) {
                return Some(false);
            }
            let mut next: Vec<(usize, usize)> = ty.outer.map(|o| (file, o)).into_iter().collect();
            for sup in &ty.supers {
                next.push(self.lookup(file, (*sup)?, ty.range.start)?);
            }
            todo.extend(next.into_iter().filter(|n| seen.insert(*n)));
        }
        Some(true)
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
            // No import names a type without a package.
            (None, None) => imports.peek().is_none(),
            _ => false,
        };
        found.then_some((to, t))
    }

    /// The type whose member `u` in `file` uses.
    fn owner(&self, file: usize, u: &Use) -> Option<(usize, usize)> {
        let here = self.files.get(file)?;
        let (name, at) = match u.receiver {
            Receiver::New(name) => (name, u.at),
            Receiver::This(x) => here.variable(x, u, true)?,
            Receiver::Name(x) if here.bindings.contains_key(x) => here.variable(x, u, false)?,
            // A static import may bind a field of that name.
            Receiver::Name(x)
                if here.static_glob || here.imports.iter().any(|i| i.0 == x && i.2) =>
            {
                return None
            }
            Receiver::Name(x) => (x, u.at),
        };
        self.resolve(file, name, at, u.within)
    }

    /// The uses of `t` that its old visibility allows and its new one doesn't.
    fn out_of_reach(&self, t: &Target) -> Uses {
        let mut out = Uses::new();
        for (file, here) in self.files.iter().enumerate() {
            for u in here.uses.get(t.name).into_iter().flatten() {
                if u.kind == t.kind && self.is_out_of_reach(t, file, u) == Some(true) {
                    if let Some(label) = here.label(u.within) {
                        let form = match u.args {
                            Some(_) => Form::Call,
                            None => Form::Reference,
                        };
                        let at = (file, label.to_string(), form);
                        *out.entry(at).or_insert(0) += 1;
                    }
                }
            }
            for &(name, path, is_static) in &here.imports {
                if is_static
                    && name == t.name
                    && self.import_out_of_reach(t, file, path) == Some(true)
                {
                    let at = (file, path.to_string(), Form::Import);
                    *out.entry(at).or_insert(0) += 1;
                }
            }
        }
        out
    }

    /// Whether `import static path` in `file` could bring `t`, and now brings
    /// nothing that `file` may see.
    fn import_out_of_reach(&self, t: &Target, file: usize, path: &str) -> Option<bool> {
        let (old, left) = t.imported?;
        let (here, there) = (self.files.get(file)?, self.files.get(t.file)?);
        let ty = path.strip_suffix(t.name)?.strip_suffix('.')?;
        let is_named = |package: Option<&str>, of: &str| {
            package.and_then(|p| ty.strip_prefix(p)?.strip_prefix('.')) == Some(of)
        };
        if file == t.file || !is_named(there.package, &t.path) || !sees(here.root?, there.root?) {
            return Some(false);
        }
        // Another file may declare the type too.
        let mut declared = 0;
        for &(f, i) in self.by_name.get(t.path.rsplit('.').next()?)? {
            let file = self.files.get(f)?;
            declared += usize::from(is_named(file.package, &file.types.get(i)?.path));
        }
        let (could, can) = match here.package == there.package {
            true => (old >= Vis::Package, left >= Vis::Package),
            // A subclass may see a protected one.
            false => (old == Vis::Public, left >= Vis::Protected),
        };
        Some(declared == 1 && could && !can)
    }

    fn is_out_of_reach(&self, t: &Target, file: usize, u: &Use) -> Option<bool> {
        let fits =
            |params| t.kind == Kind::Field || u.args.map_or(true, |args| accepts(params, args));
        if !fits(t.params) {
            return Some(false);
        }
        let (to, index) = self.owner(file, u)?;
        let (here, there) = (self.files.get(file)?, self.files.get(to)?);
        let ty = there.types.get(index)?;
        if to != t.file || ty.path != t.path {
            return Some(false);
        }
        let same_file = file == to;
        let same_top = same_file && here.types.get(u.within)?.top == ty.top;
        // Without a package, `lookup` found the type in a tree this file sees.
        let same_package = same_file || here.package == there.package;
        let reach = |vis| match vis {
            Vis::Private => same_top,
            // A subclass elsewhere may see a protected one: left out.
            Vis::Package | Vis::Protected => same_package,
            Vis::Public => true,
        };
        let visible = |&(vis, params): &(Vis, _)| reach(vis) && fits(params);
        Some(reach(t.old) && !reach(t.new) && !t.overloads.iter().any(visible))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::{looks_like_java, may_narrow, run, FileAnalysis};

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[[&str; 4]]) -> (usize, bool) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .zip(["K.java", "B.java"])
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
    fn trees_are_read_only_after_a_member_was_narrowed() {
        const K: &str = "class K {\n    int run() {\n        return 1;\n    }\n}\n";
        const B: &str = "class B {\n}\n";
        const NEW: &str = "class B {\n    int g() {\n        return new K().run();\n    }\n}\n";
        let private = K.replace("int run", "private int run");
        let body = K.replace("return 1", "return 2");
        let b = [B, B, NEW, NEW];
        assert_eq!(cost(&[[K, &private, K, &private], b]), (1, true));
        assert_eq!(cost(&[[K, &body, K, &body], b]), (0, false));
    }

    #[test]
    fn an_unread_java_file_is_told_from_other_text() {
        for (text, want) in [
            ("// c\npackage a.b;\n\nclass A {", true),
            ("package a.b; // c\n", true),
            ("package main\n\nvar a = 1;\n", false),
            ("syntax = \"proto3\";\n\npackage a.b;\n", false),
            ("a package b;\n", false),
            ("", false),
        ] {
            assert_eq!(looks_like_java(text), want, "{text}");
        }
    }

    #[test]
    fn only_a_narrowed_declaration_opens_the_gate() {
        let base = "public class K {\n    public void run() {\n        a();\n    }\n\n    int f = 1;\n    protected K(int a) {}\n    @A(1) public void g() {}\n    public\n    void h() {}\n}\n";
        for (name, from, to, want) in [
            ("nothing", "a();", "a();", false),
            ("body", "a();", "b();", false),
            ("value", "f = 1", "f = 2", false),
            (
                "new method",
                "    int f",
                "    public void n() {}\n    int f",
                false,
            ),
            (
                "new private method",
                "    int f",
                "    private void n() {}\n    int f",
                false,
            ),
            ("parameters", "run()", "run(int a)", false),
            (
                "removed method",
                "    @A(1) public void g() {}\n",
                "",
                false,
            ),
            ("package to public", "int f", "public int f", false),
            ("protected to public", "protected K", "public K", false),
            (
                "public to private",
                "public void run",
                "private void run",
                true,
            ),
            (
                "public to protected",
                "public void run",
                "protected void run",
                true,
            ),
            ("public removed", "public void run", "void run", true),
            (
                "and a parameter",
                "public void run(",
                "void run(int a",
                true,
            ),
            ("package to private", "int f", "private int f", true),
            ("protected removed", "protected K", "K", true),
            ("after an annotation", "@A(1) public", "@A(1) private", true),
            ("on its own line", "    public\n", "    private\n", true),
        ] {
            let side = base.replacen(from, to, 1);
            assert_eq!(side == base, name == "nothing", "{name}");
            assert_eq!(may_narrow(base, &side), want, "{name}\n{side}");
        }
    }
}
