//! Part of check 5, [`FindingKind::MissingField`]: one side adds an abstract
//! method to a Java interface, the other adds a class that implements the
//! interface as it was. Git merges this cleanly, but the result does not
//! compile (`T is not abstract and does not override abstract method b()`).
//!
//! # What counts
//!
//! Classes, records, enums and anonymous classes, against the interfaces they
//! name or inherit. Methods are matched by name and parameter count. A type is
//! reported only when the merged text lacks a method that exactly one side
//! added, and no type in base, ours or theirs lacks that method already.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: an abstract class; a supertype the merge's files don't show, or whose
//! name may mean another type (declared twice, a type parameter, imported from
//! elsewhere), also of a type around it, whose member types are in scope; an
//! annotation on the class, a superclass or a field of either (Lombok writes
//! methods); an enum with constant bodies; and a method that any class or
//! other interface reached declares, whatever its modifiers or types. The
//! JDK's `Serializable` and `Cloneable` have no members, so they are seen
//! through, unless the name may mean another type.
//!
//! A type in another file is found by package, and only in the same source tree
//! (the path without the package's directories) or, from a test tree, in the
//! main tree of the same module (`src/test/java` and `src/main/java`). Another
//! tree may see its own type of that package and name, which the merge need not
//! show. Paths can't tell which modules depend on each other, so a class that
//! implements an interface of another module is deliberately not reported.
//!
//! # Cost
//!
//! Nothing unless a side changed a Java file with the word `interface`. Then
//! one walk of each Java file in base, ours and theirs, and in the merged text
//! only when an interface gained a method.

use super::{walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// Methods every class has from `Object`.
pub(super) const OBJECT_METHODS: &[&str] = &[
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

/// Methods every enum has besides those.
pub(super) const ENUM_METHODS: &[&str] = &[
    "name",
    "ordinal",
    "compareTo",
    "valueOf",
    "values",
    "getDeclaringClass",
    "describeConstable",
];

/// JDK interfaces without methods or member types: package, name, path.
const MARKERS: &[(&str, &str, &str)] = &[
    ("java.io", "Serializable", "java.io.Serializable"),
    ("java.lang", "Cloneable", "java.lang.Cloneable"),
];

/// A method: its name and parameter count.
type Method<'a> = (&'a str, usize);

/// A method of an interface: the file, the interface's name, the method.
type Member<'a> = (usize, &'a str, Method<'a>);

/// What one finding tells.
#[derive(Default)]
struct Broken<'a> {
    methods: Vec<&'a str>,
    types: Vec<String>,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = files.iter().filter(|f| f.lang.name() == "java").collect();
    let changed = |f: &&FileAnalysis| {
        let [base, ours, theirs, _] = f.src;
        base.contains("interface") && (ours != base || theirs != base)
    };
    if !files.iter().any(changed) {
        return;
    }
    let (Some(base), Some(ours), Some(theirs)) = (
        Version::new(&files, BASE),
        Version::new(&files, OURS),
        Version::new(&files, THEIRS),
    ) else {
        return;
    };
    let grown = grown(&base, &ours, &theirs);
    if grown.is_empty() {
        return;
    }
    let Some(merged) = Version::new(&files, MERGED) else {
        return;
    };

    let mut missing: Vec<(usize, Member)> = Vec::new();
    for t in 0..merged.types.len() {
        let lacks = merged.missing(t).unwrap_or_default();
        missing.extend(
            lacks
                .into_iter()
                .filter(|m| grown.contains_key(m))
                .map(|m| (t, m)),
        );
    }
    for v in [&base, &ours, &theirs] {
        if missing.is_empty() {
            return;
        }
        // Missing before the merge.
        let old: HashSet<Member> = (0..v.types.len())
            .filter_map(|t| v.missing(t))
            .flatten()
            .collect();
        missing.retain(|(_, m)| !old.contains(m));
    }

    // By file of the type, interface and side.
    let mut broken: BTreeMap<(usize, &str, MergeSide), Broken> = BTreeMap::new();
    for (t, member) in missing {
        let (Some(ty), Some(&side)) = (merged.types.get(t), grown.get(&member)) else {
            continue;
        };
        let (_, interface, (method, _)) = member;
        let declared = |words: &str, name: &str| {
            let text = format!("{words} {name}");
            opaque.iter().any(|o| o.contains(&text))
        };
        if declared("interface", interface) || (!ty.name.is_empty() && declared("class", ty.name)) {
            continue;
        }
        let entry = broken.entry((ty.file, interface, side)).or_default();
        if !entry.methods.contains(&method) {
            entry.methods.push(method);
        }
        let grower = if side == MergeSide::Ours {
            &ours
        } else {
            &theirs
        };
        let label = ty.label(grower, side.other());
        if !entry.types.contains(&label) {
            entry.types.push(label);
        }
    }
    for ((file, interface, side), mut b) in broken {
        b.methods.sort_unstable();
        out.push(Finding {
            path: files
                .get(file)
                .and_then(|f| f.path)
                .map(|path| path.to_string()),
            kind: FindingKind::MissingField,
            symbol: interface.to_string(),
            side: Some(side),
            message: message(interface, side, &b),
        });
    }
}

fn message(interface: &str, side: MergeSide, broken: &Broken) -> String {
    let methods: Vec<String> = broken.methods.iter().map(|m| format!("`{m}`")).collect();
    let (noun, it) = match methods.len() {
        1 => ("method", "it"),
        _ => ("methods", "every one of them"),
    };
    let verb = match broken.types.len() {
        1 => "doesn't",
        _ => "don't",
    };
    format!(
        "`{interface}` gained {noun} {} in {}, but {} {verb} implement {it}",
        methods.join(", "),
        side.name(),
        broken.types.join(", "),
    )
}

/// The abstract methods exactly one side added to an interface, and that side.
/// The interface is the only type of its name, in one file, in every version.
fn grown<'a>(
    base: &Version<'a>,
    ours: &Version<'a>,
    theirs: &Version<'a>,
) -> HashMap<Member<'a>, MergeSide> {
    let mut out = HashMap::new();
    for name in base.by_name.keys() {
        let (Some(b), Some(o), Some(t)) = (
            base.interface(name),
            ours.interface(name),
            theirs.interface(name),
        ) else {
            continue;
        };
        if b.file != o.file || b.file != t.file {
            continue;
        }
        for (side, new, other) in [(MergeSide::Ours, o, t), (MergeSide::Theirs, t, o)] {
            for (&method, &is_abstract) in &new.methods {
                if is_abstract && !b.requires(method) && !other.requires(method) {
                    out.insert((b.file, *name, method), side);
                }
            }
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Class,
    Record,
    Enum,
    Interface,
    /// `@interface`
    Annotation,
    /// `new I() { .. }`
    Anonymous,
    /// The body of an enum constant.
    Constant,
}

/// A type one version of a file declares.
struct Type<'a> {
    file: usize,
    /// Empty for a body without a name.
    name: &'a str,
    kind: Kind,
    top_level: bool,
    /// Where its declaration starts.
    at: usize,
    /// Where its simple name reaches it.
    scope: Range<usize>,
    /// The type whose body it is in.
    outer: Option<usize>,
    /// Superclass and interfaces; `None` for a form not read.
    supers: Vec<Option<&'a str>>,
    /// Whether each method is one an interface asks its classes to write.
    methods: HashMap<Method<'a>, bool>,
    is_abstract: bool,
    /// It may have methods its text does not show.
    unclear: bool,
}

impl<'a> Type<'a> {
    fn add(&mut self, method: Method<'a>, is_abstract: bool) {
        *self.methods.entry(method).or_insert(true) &= is_abstract;
    }

    fn requires(&self, method: Method) -> bool {
        self.methods.get(&method) == Some(&true)
    }

    /// Whether every object has `name` from a class no file shows.
    fn inherits(&self, name: &str) -> bool {
        OBJECT_METHODS.contains(&name) || (self.kind == Kind::Enum && ENUM_METHODS.contains(&name))
    }

    /// `` class `T` from theirs ``, when `grower`, the version of the side that
    /// changed the interface, has no such type.
    fn label(&self, grower: &Version, other: MergeSide) -> String {
        let kind = match self.kind {
            Kind::Record => "record",
            Kind::Enum => "enum",
            Kind::Anonymous => return "an anonymous class".to_string(),
            _ => "class",
        };
        if grower.by_name.contains_key(self.name) {
            format!("{kind} `{}`", self.name)
        } else {
            format!("{kind} `{}` from {}", self.name, other.name())
        }
    }
}

/// The names one version of a file binds, besides its types.
#[derive(Default)]
struct Names<'a> {
    /// The source tree the file is in; `None` without a path.
    root: Option<&'a str>,
    package: Option<&'a str>,
    /// Single-type and single static imports: the simple name, the full path.
    imports: Vec<(&'a str, &'a str)>,
    /// The path before `.*` of each other import.
    globs: Vec<&'a str>,
    type_params: HashSet<&'a str>,
}

/// One version of all Java files of the merge.
struct Version<'a> {
    files: Vec<Names<'a>>,
    types: Vec<Type<'a>>,
    by_name: HashMap<&'a str, Vec<usize>>,
}

impl<'a> Version<'a> {
    /// `None` if a file has no tree or a syntax error.
    fn new(files: &[&FileAnalysis<'a>], v: usize) -> Option<Self> {
        let mut out = Version {
            files: Vec::with_capacity(files.len()),
            types: Vec::new(),
            by_name: HashMap::new(),
        };
        for (file, f) in files.iter().enumerate() {
            out.read(file, &*f.tree(v)?, f.src.get(v)?)?;
            if let Some(names) = out.files.last_mut() {
                let package = names.package;
                names.root = f.path.map(|path| source_root(path, package));
            }
        }
        for (t, ty) in out.types.iter().enumerate() {
            if !ty.name.is_empty() {
                out.by_name.entry(ty.name).or_default().push(t);
            }
        }
        Some(out)
    }

    /// The only type called `name`.
    fn only(&self, name: &str) -> Option<usize> {
        match self.by_name.get(name)?.as_slice() {
            &[t] => Some(t),
            _ => None,
        }
    }

    /// The only type called `name`, if it is an interface.
    fn interface(&self, name: &str) -> Option<&Type<'a>> {
        self.types
            .get(self.only(name)?)
            .filter(|ty| ty.kind == Kind::Interface)
    }

    /// The type of the merge that `name` means at `at` in `file`, if that is
    /// certain once no unseen type is around `at` ([`missing`](Self::missing)
    /// sees to that).
    fn resolve(&self, file: usize, name: &str, at: usize) -> Option<usize> {
        let t = self.only(name)?;
        let ty = self.types.get(t)?;
        let here = self.files.get(file)?;
        if here.type_params.contains(name) {
            return None;
        }
        if ty.file == file {
            return ty.scope.contains(&at).then_some(t);
        }
        let there = self.files.get(ty.file)?;
        if !sees(here.root?, there.root?) {
            return None;
        }
        let package = there.package?;
        let from = here.package?;
        let mut imports = here.imports.iter().filter(|(n, _)| *n == name).peekable();
        let found = if imports.peek().is_some() {
            let full = format!("{package}.{name}");
            imports.all(|(_, path)| *path == full)
        } else {
            from == package
        };
        (ty.top_level && found).then_some(t)
    }

    /// Whether the interface `name` in `file` is one of [`MARKERS`]. An unseen
    /// type of that name in the same package is an accepted risk: it matters
    /// only if it extends the interface that grew and has the new method.
    fn is_marker(&self, file: usize, name: &str) -> bool {
        if MARKERS.iter().any(|(_, _, path)| *path == name) {
            return true;
        }
        let Some((package, _, path)) = MARKERS.iter().find(|(_, n, _)| *n == name) else {
            return false;
        };
        let Some(here) = self.files.get(file) else {
            return false;
        };
        // `resolve` decides about a name the merge declares.
        if self.by_name.contains_key(name) || here.type_params.contains(name) {
            return false;
        }
        let mut imports = here.imports.iter().filter(|(n, _)| *n == name).peekable();
        if imports.peek().is_some() {
            imports.all(|(_, p)| p == path)
        } else {
            *package == "java.lang" || here.globs.contains(package)
        }
    }

    /// The interface methods that type `start` must have and lacks; `None`
    /// when it need not have them, or that is unclear.
    fn missing(&self, start: usize) -> Option<Vec<Member<'a>>> {
        let ty = self.types.get(start)?;
        if ty.is_abstract
            || ty.supers.is_empty()
            || matches!(ty.kind, Kind::Interface | Kind::Annotation | Kind::Constant)
        {
            return None;
        }
        // The interface that asks for each method; `None` once another one
        // does too, or once a type reached has it.
        let mut wanted: HashMap<Method<'a>, Option<usize>> = HashMap::new();
        // Each type to read, and whether `start` inherits from it. The types
        // around those only have to be known: a member type they inherit from
        // a type not seen would hide the one `resolve` finds.
        let mut todo = vec![(start, true)];
        let mut seen = HashSet::from([(start, true)]);
        while let Some((t, inherited)) = todo.pop() {
            let up = self.types.get(t)?;
            if inherited {
                if up.unclear {
                    return None;
                }
                for (&method, &is_abstract) in &up.methods {
                    wanted
                        .entry(method)
                        .and_modify(|w| *w = None)
                        .or_insert(is_abstract.then_some(t));
                }
            }
            let mut next: Vec<(usize, bool)> = up.outer.map(|o| (o, false)).into_iter().collect();
            for name in &up.supers {
                let name = (*name)?;
                if self.is_marker(up.file, name) {
                    continue;
                }
                next.push((self.resolve(up.file, name, up.at)?, inherited));
            }
            todo.extend(next.into_iter().filter(|n| seen.insert(*n)));
        }
        let lacks = wanted.into_iter().filter_map(|(method, interface)| {
            let interface = self.types.get(interface?)?;
            (!ty.inherits(method.0)).then_some((interface.file, interface.name, method))
        });
        Some(lacks.collect())
    }

    /// Add what `tree`, the version's text `src` of `file`, declares.
    fn read(&mut self, file: usize, tree: &Tree, src: &'a str) -> Option<()> {
        if tree.root_node().has_error() {
            return None;
        }
        let mut names = Names::default();
        // The types around the current node, innermost last: end byte, index.
        let mut around: Vec<(usize, usize)> = Vec::new();
        walk(tree, |node| {
            while around.last().is_some_and(|a| node.start_byte() >= a.0) {
                around.pop();
            }
            let within = around.last().map(|a| a.1);
            if let Some(mut ty) = declared(node, src, within) {
                ty.file = file;
                if let (Kind::Constant, Some(e)) =
                    (ty.kind, within.and_then(|t| self.types.get_mut(t)))
                {
                    e.unclear = true;
                }
                around.push((node.end_byte(), self.types.len()));
                self.types.push(ty);
                return;
            }
            match node.kind() {
                "package_declaration" => names.package = path(node).and_then(|n| text(n, src)),
                "import_declaration" => {
                    if children(node).iter().any(|c| c.kind() == "asterisk") {
                        names.globs.extend(path(node).and_then(|n| text(n, src)));
                    }
                    names.imports.extend(import(node, src));
                }
                "type_parameter" => names.type_params.extend(
                    children(node)
                        .into_iter()
                        .find(|c| c.kind() == "type_identifier")
                        .and_then(|n| text(n, src)),
                ),
                "method_declaration" | "field_declaration" => {
                    let Some(ty) = within.and_then(|t| self.types.get_mut(t)) else {
                        return;
                    };
                    if node.kind() == "field_declaration" {
                        ty.unclear |= has_modifier(node, is_annotation);
                    } else if let Some((name, count)) = method(node, src) {
                        let is_abstract = ty.kind == Kind::Interface
                            && node.child_by_field_name("body").is_none()
                            && !has_modifier(node, |m| {
                                matches!(m, "default" | "static" | "private")
                            });
                        ty.add((name, count), is_abstract);
                    } else {
                        ty.unclear = true;
                    }
                }
                _ => {}
            }
        });
        self.files.push(names);
        Some(())
    }
}

/// The source tree of the file at `path`: its directory without those of its
/// package, or the whole directory when that doesn't end in them.
pub(super) fn source_root<'a>(path: &'a str, package: Option<&str>) -> &'a str {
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
pub(super) fn sees(from: &str, to: &str) -> bool {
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

/// The type `node` declares, or whose body it is when that has no name.
fn declared<'a>(node: Node, src: &'a str, outer: Option<usize>) -> Option<Type<'a>> {
    let kind = match node.kind() {
        "class_declaration" => Kind::Class,
        "record_declaration" => Kind::Record,
        "enum_declaration" => Kind::Enum,
        "interface_declaration" => Kind::Interface,
        "annotation_type_declaration" => Kind::Annotation,
        "class_body" => match node.parent()?.kind() {
            "object_creation_expression" => Kind::Anonymous,
            "enum_constant" => Kind::Constant,
            _ => return None,
        },
        _ => return None,
    };
    let parent = node.parent()?;
    let mut ty = Type {
        file: 0,
        name: "",
        kind,
        top_level: parent.kind() == "program",
        at: node.start_byte(),
        scope: 0..0,
        outer,
        supers: Vec::new(),
        methods: HashMap::new(),
        is_abstract: false,
        unclear: kind == Kind::Annotation,
    };
    match kind {
        Kind::Constant => return Some(ty),
        Kind::Anonymous => {
            ty.supers = vec![parent
                .child_by_field_name("type")
                .and_then(|n| type_name(n, src))];
            // `outer.new I() {}` names a member of the type of `outer`.
            ty.unclear = parent.child(0).map_or(true, |c| c.kind() != "new");
            return Some(ty);
        }
        _ => {}
    }
    // A name that can't be read must not look like a body without one.
    ty.name = node
        .child_by_field_name("name")
        .and_then(|n| text(n, src))
        .unwrap_or("?");
    ty.scope = match parent.kind() {
        "program" | "class_body" | "interface_body" | "annotation_type_body" => parent.byte_range(),
        "enum_body_declarations" => parent.parent().unwrap_or(parent).byte_range(),
        // A local type, from its declaration on.
        _ => node.start_byte()..parent.end_byte(),
    };
    ty.is_abstract = has_modifier(node, |m| m == "abstract");
    ty.unclear |= kind != Kind::Interface && has_modifier(node, is_annotation);
    for child in children(node) {
        match child.kind() {
            // A class is never one of `MARKERS`, so such a name is unclear.
            "superclass" => ty.supers.extend(types(child, src).into_iter().map(|name| {
                name.filter(|name| !MARKERS.iter().any(|(_, n, p)| n == name || p == name))
            })),
            "super_interfaces" | "extends_interfaces" => {
                for list in children(child) {
                    if list.kind() == "type_list" {
                        ty.supers.extend(types(list, src));
                    }
                }
            }
            "formal_parameters" => {
                for component in children(child) {
                    let name = match component.kind() {
                        "formal_parameter" => component.child_by_field_name("name"),
                        "spread_parameter" => children(component)
                            .pop()
                            .and_then(|d| d.child_by_field_name("name")),
                        _ => continue,
                    };
                    match name.and_then(|n| text(n, src)) {
                        Some(name) => ty.add((name, 0), false),
                        None => ty.unclear = true,
                    }
                }
            }
            _ => {}
        }
    }
    Some(ty)
}

/// The types a `type_list` or `superclass` names.
fn types<'a>(list: Node, src: &'a str) -> Vec<Option<&'a str>> {
    children(list)
        .into_iter()
        .filter(|n| n.is_named())
        .map(|n| type_name(n, src))
        .collect()
}

/// The simple name of a type written `I` or `I<..>`, or a path in [`MARKERS`].
fn type_name<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let node = match node.kind() {
        "generic_type" => children(node).into_iter().next()?,
        _ => node,
    };
    let name = text(node, src)?;
    match node.kind() {
        "type_identifier" => Some(name),
        "scoped_type_identifier" => MARKERS
            .iter()
            .any(|(_, _, path)| *path == name)
            .then_some(name),
        _ => None,
    }
}

fn method<'a>(node: Node, src: &'a str) -> Option<Method<'a>> {
    let name = text(node.child_by_field_name("name")?, src)?;
    let params = children(node.child_by_field_name("parameters")?)
        .into_iter()
        .filter(|n| matches!(n.kind(), "formal_parameter" | "spread_parameter"))
        .count();
    Some((name, params))
}

/// The simple name an import binds and its path; `None` for `a.*`.
pub(super) fn import<'a>(node: Node, src: &'a str) -> Option<(&'a str, &'a str)> {
    if children(node).iter().any(|c| c.kind() == "asterisk") {
        return None;
    }
    let path = path(node)?;
    let name = path.child_by_field_name("name").unwrap_or(path);
    Some((text(name, src)?, text(path, src)?))
}

/// The name in a `package` or `import` declaration.
pub(super) fn path(node: Node) -> Option<Node> {
    children(node)
        .into_iter()
        .find(|c| matches!(c.kind(), "identifier" | "scoped_identifier"))
}

/// Whether a modifier or annotation of this kind is on `node`.
fn has_modifier(node: Node, is: impl Fn(&str) -> bool) -> bool {
    children(node)
        .into_iter()
        .filter(|c| c.kind() == "modifiers")
        .any(|m| children(m).iter().any(|c| is(c.kind())))
}

fn is_annotation(kind: &str) -> bool {
    matches!(kind, "annotation" | "marker_annotation")
}

/// The children of `n` without comments, anonymous nodes included.
pub(super) fn children(n: Node) -> Vec<Node> {
    let mut c = n.walk();
    n.children(&mut c).filter(|n| !n.is_extra()).collect()
}

pub(super) fn text<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    src.get(n.byte_range())
}
