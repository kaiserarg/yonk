//! Part of check 1, [`FindingKind::BrokenReference`]: one side removes a
//! method from a Java class or interface, the other adds an `@Override` of it.
//! Git merges this cleanly, but the result does not compile (`method does not
//! override or implement a method from a supertype`).
//!
//! # What counts
//!
//! A method with `@Override` that one side added to a class, record, enum,
//! interface or anonymous class, when no supertype in the merged text declares
//! a method it may override, and one of them did until the other side removed
//! it. Parameters are compared by the simple names of their types, and a type
//! parameter may be any reference type.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a supertype the merge's files don't show (even a JDK one), or whose
//! name may mean another type, also of a type around it, whose member types
//! are in scope; an annotation on a superclass or its fields (Lombok writes
//! methods); cyclic supertypes; the body of an enum constant; methods of
//! `Object`, and those every enum or the components of a record have; another
//! type named `Override`. An `@Override` of the same method name that had no
//! target before the merge keeps the check silent too.
//!
//! A method whose parameters only changed was not removed: the supertype must
//! have fewer methods of that name than before. That change is deliberately
//! not reported here. Nor is a method removed from a nested type, which is no
//! entity of its own.
//!
//! A type in another file is found as in the `impls_java` module: by package,
//! in the same source tree or, from a test tree, the main tree of its module.
//!
//! An `@Override` that the name-only check already reported as a use of the
//! removed method is not reported again.
//!
//! # Cost
//!
//! Nothing but a look at the entity names unless a side removed a method from
//! a Java type and the other changed a Java file that has the word `Override`
//! and that method's name. Then one walk of each Java file per version, and of
//! the input versions only when the merged text has such an `@Override`.

use super::{walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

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

/// Methods every enum has besides those.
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
    let names = candidates(&files);
    if names.is_empty() {
        return;
    }
    let Some(merged) = Version::new(&files, MERGED) else {
        return;
    };
    let mut dangling = merged.dangling(&names);
    if dangling.is_empty() {
        return;
    }
    let (Some(base), Some(ours), Some(theirs)) = (
        Version::new(&files, BASE),
        Version::new(&files, OURS),
        Version::new(&files, THEIRS),
    ) else {
        return;
    };
    for v in [&base, &ours, &theirs] {
        // Without a target before the merge.
        let old: HashSet<&str> = v.dangling(&names).iter().map(|d| d.method.name).collect();
        dangling.retain(|d| !old.contains(d.method.name));
    }

    // By type, method name and the side that removed the method: the name of
    // the supertype it was in.
    let mut broken: BTreeMap<(usize, &str, MergeSide), &str> = BTreeMap::new();
    for d in &dangling {
        let Some(ty) = merged.types.get(d.ty) else {
            continue;
        };
        let reached = || d.chain.iter().filter_map(|&t| merged.types.get(t));
        if reached().chain([ty]).any(|t| may_declare(opaque, t.name)) {
            continue;
        }
        for (side, remover, adder) in [
            (MergeSide::Ours, &ours, &theirs),
            (MergeSide::Theirs, &theirs, &ours),
        ] {
            let added = adder.overrides(ty, d.method);
            if added.len() <= base.overrides(ty, d.method).len()
                || !remover.overrides(ty, d.method).is_empty()
            {
                continue;
            }
            let target = reached()
                .filter(|up| {
                    removed(up, d.method, ty, [&base, remover, adder, &merged]) == Some(true)
                        && added.iter().any(|&t| adder.reaches(t, up))
                })
                .map(|up| up.name)
                .min();
            if let Some(name) = target {
                broken
                    .entry((d.ty, d.method.name, side))
                    .and_modify(|n| *n = name.min(*n))
                    .or_insert(name);
            }
        }
    }
    for ((t, method, side), target) in broken {
        let Some(ty) = merged.types.get(t) else {
            continue;
        };
        let path = files.get(ty.file).and_then(|f| f.path);
        // The body of an anonymous or nested class has no entities, so there
        // the name-only check may see the method's name as a use.
        if out.iter().any(|f| {
            f.kind == FindingKind::BrokenReference
                && f.path.as_deref() == path
                && f.symbol == method
                && f.side == Some(side)
        }) {
            continue;
        }
        let place = match ty.kind {
            Kind::Anonymous => "an anonymous class".to_string(),
            _ => format!("`{}`", ty.name),
        };
        out.push(Finding {
            path: path.map(str::to_string),
            kind: FindingKind::BrokenReference,
            symbol: method.to_string(),
            side: Some(side),
            message: format!(
                "{} removed `{target}.{method}`, but {} added an `@Override` of it in {place}",
                side.name(),
                side.other().name(),
            ),
        });
    }
}

/// The names of the methods one side removed from a type, when the other side
/// changed a file that may have an `@Override` of it. Reads no tree.
fn candidates<'f>(files: &[&'f FileAnalysis]) -> HashSet<&'f str> {
    let mut out = HashSet::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (s, o) = (side.version(), side.other().version());
        let removed: HashSet<&str> = files
            .iter()
            .filter(|f| f.src[s] != f.src[BASE])
            .flat_map(|f| {
                let left = |name: &String| f.defs[s].get(name).copied().unwrap_or(0);
                f.defs[BASE]
                    .iter()
                    .filter(move |(name, count)| left(name) < **count)
                    .filter_map(|(name, _)| Some(name.rsplit_once('.')?.1))
            })
            .collect();
        if removed.is_empty() {
            continue;
        }
        let texts: Vec<&str> = files
            .iter()
            .filter(|f| f.src[o] != f.src[BASE] && f.src[o].contains("Override"))
            .map(|f| f.src[o])
            .collect();
        out.extend(
            removed
                .into_iter()
                .filter(|name| texts.iter().any(|text| text.contains(name))),
        );
    }
    out
}

/// Whether a file that can't be read may declare the type `name`.
fn may_declare(opaque: &[&str], name: &str) -> bool {
    !name.is_empty()
        && ["class", "interface"].iter().any(|word| {
            let text = format!("{word} {name}");
            opaque.iter().any(|o| o.contains(&text))
        })
}

/// Whether `remover` took the method that `method` of the merged type `ty`
/// overrides out of `up`, and `adder` still has it. `up` must be the only type
/// of its name, in one file, in every version.
fn removed(
    up: &Type,
    method: &Method,
    ty: &Type,
    [base, remover, adder, merged]: [&Version; 4],
) -> Option<bool> {
    let [b, r, a, _] = [
        base.same(up)?,
        remover.same(up)?,
        adder.same(up)?,
        merged.same(up)?,
    ];
    let package = |t: &Type| merged.files.get(t.file).map(|f| f.package);
    let same_package = package(up)? == package(ty)?;
    let has = |t: &Type| {
        t.methods.iter().any(|m| {
            let visible = m.is_open || t.kind == Kind::Interface || same_package;
            !m.is_fixed && visible && m.may_match(method)
        })
    };
    let count = |t: &Type| t.methods.iter().filter(|m| m.name == method.name).count();
    Some(has(b) && has(a) && !r.methods.iter().any(|m| m.may_match(method)) && count(r) < count(b))
}

/// An `@Override` method of a type, none of whose supertypes has it.
struct Dangling<'v, 'a> {
    ty: usize,
    method: &'v Method<'a>,
    /// Every supertype.
    chain: Vec<usize>,
}

/// The type of a parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Param<'a> {
    /// Without its package, outer types and type arguments.
    name: &'a str,
    /// Array dimensions; `int...` has one.
    dims: usize,
    primitive: bool,
    /// The name may be that of a type parameter.
    var: bool,
}

impl Param<'_> {
    fn may_equal(&self, other: &Param) -> bool {
        if self.var || other.var {
            let bare = |p: &Param| p.primitive && p.dims == 0;
            return !bare(self) && !bare(other);
        }
        self.name == other.name && self.dims == other.dims
    }
}

#[derive(Debug)]
struct Method<'a> {
    name: &'a str,
    /// `None` for a type not read.
    params: Vec<Option<Param<'a>>>,
    is_override: bool,
    /// Private, static or final: nothing overrides it.
    is_fixed: bool,
    /// Public or protected.
    is_open: bool,
}

impl Method<'_> {
    /// Whether one of the two may override the other, by name and parameters.
    fn may_match(&self, other: &Method) -> bool {
        self.name == other.name
            && self.params.len() == other.params.len()
            && self
                .params
                .iter()
                .zip(&other.params)
                .all(|pair| match pair {
                    (Some(a), Some(b)) => a.may_equal(b),
                    _ => true,
                })
    }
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
    methods: Vec<Method<'a>>,
    /// The components of a record.
    components: Vec<&'a str>,
    /// It may have methods its text does not show.
    unclear: bool,
}

impl<'a> Type<'a> {
    /// Whether `method` overrides one that no file shows.
    fn implied(&self, method: &Method) -> bool {
        OBJECT_METHODS.contains(&method.name)
            || (self.kind == Kind::Enum && ENUM_METHODS.contains(&method.name))
            || (method.params.is_empty() && self.components.contains(&method.name))
    }

    /// What tells the type from others of its file: its name, or for an
    /// anonymous class that of its supertype.
    fn key(&self) -> (bool, &'a str) {
        match self.supers.first() {
            Some(Some(name)) if self.kind == Kind::Anonymous => (true, name),
            _ => (false, self.name),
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
    type_params: HashSet<&'a str>,
}

/// One version of all Java files of the merge.
struct Version<'a> {
    files: Vec<Names<'a>>,
    types: Vec<Type<'a>>,
    by_name: HashMap<&'a str, Vec<usize>>,
}

impl<'a> Version<'a> {
    /// `None` if a file has no tree or a syntax error, or `@Override` may mean
    /// another annotation.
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
        (!out.has_other_override()).then_some(out)
    }

    /// The only type called `name`.
    fn only(&self, name: &str) -> Option<usize> {
        match self.by_name.get(name)?.as_slice() {
            &[t] => Some(t),
            _ => None,
        }
    }

    /// The type of the merge that `name` means at `at` in `file`, if that is
    /// certain once no unseen type is around `at` ([`chain`](Self::chain)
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

    /// The type that is `other`, of any version, in this one: the only one of
    /// its name, in the same file.
    fn same(&self, other: &Type) -> Option<&Type<'a>> {
        self.types
            .get(self.only(other.name)?)
            .filter(|ty| ty.file == other.file)
    }

    /// Whether `@Override` may mean another annotation.
    fn has_other_override(&self) -> bool {
        self.by_name.contains_key("Override")
            || self
                .files
                .iter()
                .flat_map(|f| &f.imports)
                .any(|(name, path)| *name == "Override" && *path != "java.lang.Override")
    }

    /// Every supertype of `start`; `None` when that is unclear, or one may
    /// have methods its text does not show.
    fn chain(&self, start: usize) -> Option<Vec<usize>> {
        let kind = self.types.get(start)?.kind;
        if matches!(kind, Kind::Annotation | Kind::Constant) {
            return None;
        }
        // Each type to read, and whether `start` inherits from it. The types
        // around those only have to be known: a member type they inherit from
        // a type not seen would hide the one `resolve` finds.
        let mut todo = vec![(start, true)];
        let mut seen = HashSet::from([(start, true)]);
        let mut chain = Vec::new();
        // From each type `start` inherits from to its direct supertypes.
        let mut edges: Vec<(usize, usize)> = Vec::new();
        while let Some((t, inherited)) = todo.pop() {
            let up = self.types.get(t)?;
            if inherited && t != start {
                if up.unclear {
                    return None;
                }
                chain.push(t);
            }
            let mut next: Vec<(usize, bool)> = up.outer.map(|o| (o, false)).into_iter().collect();
            for name in &up.supers {
                let to = self.resolve(up.file, (*name)?, up.at)?;
                if inherited {
                    edges.push((t, to));
                }
                next.push((to, inherited));
            }
            todo.extend(next.into_iter().filter(|n| seen.insert(*n)));
        }
        // Take off the types without supertypes until none is left. A cycle
        // never goes.
        while !edges.is_empty() {
            let before = edges.len();
            let lower: HashSet<usize> = edges.iter().map(|e| e.0).collect();
            edges.retain(|e| lower.contains(&e.1));
            if edges.len() == before {
                return None;
            }
        }
        Some(chain)
    }

    /// The `@Override` methods called one of `names` that surely have no
    /// target.
    fn dangling(&self, names: &HashSet<&str>) -> Vec<Dangling<'_, 'a>> {
        let mut out = Vec::new();
        for (t, ty) in self.types.iter().enumerate() {
            let mut methods = ty
                .methods
                .iter()
                .filter(|m| m.is_override && names.contains(m.name) && !ty.implied(m))
                .peekable();
            if methods.peek().is_none() {
                continue;
            }
            let Some(chain) = self.chain(t) else {
                continue;
            };
            let ups = || chain.iter().filter_map(|&up| self.types.get(up));
            for method in methods {
                if !ups().any(|up| up.methods.iter().any(|m| m.may_match(method))) {
                    out.push(Dangling {
                        ty: t,
                        method,
                        chain: chain.clone(),
                    });
                }
            }
        }
        out
    }

    /// The types that are `ty`, of any version, once per `@Override` of
    /// `method` they have.
    fn overrides(&self, ty: &Type, method: &Method) -> Vec<usize> {
        let types = self.types.iter().enumerate();
        types
            .filter(|(_, t)| t.file == ty.file && t.key() == ty.key())
            .flat_map(|(i, t)| t.methods.iter().map(move |m| (i, m)))
            .filter(|(_, m)| m.is_override && m.name == method.name && m.params == method.params)
            .map(|(i, _)| i)
            .collect()
    }

    /// Whether the type `t` surely inherits from `up`, of any version.
    fn reaches(&self, t: usize, up: &Type) -> bool {
        let same = |t: &usize| {
            let ty = self.types.get(*t);
            ty.is_some_and(|ty| ty.file == up.file && ty.name == up.name)
        };
        self.chain(t).is_some_and(|chain| chain.iter().any(same))
    }

    /// Add what `tree`, the version's text `src` of `file`, declares.
    fn read(&mut self, file: usize, tree: &Tree, src: &'a str) -> Option<()> {
        if tree.root_node().has_error() {
            return None;
        }
        let mut names = Names::default();
        let first = self.types.len();
        // The types around the current node, innermost last: end byte, index.
        let mut around: Vec<(usize, usize)> = Vec::new();
        walk(tree, |node| {
            while around.last().is_some_and(|a| node.start_byte() >= a.0) {
                around.pop();
            }
            let within = around.last().map(|a| a.1);
            if let Some(mut ty) = declared(node, src, within) {
                ty.file = file;
                around.push((node.end_byte(), self.types.len()));
                self.types.push(ty);
                return;
            }
            match node.kind() {
                "package_declaration" => names.package = path(node).and_then(|n| text(n, src)),
                "import_declaration" => names.imports.extend(import(node, src)),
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
                        ty.unclear |=
                            ty.kind != Kind::Interface && has_modifier(node, is_annotation);
                    } else if let Some(method) = method(node, src) {
                        ty.methods.push(method);
                    } else {
                        ty.unclear = true;
                    }
                }
                _ => {}
            }
        });
        let methods = self
            .types
            .iter_mut()
            .skip(first)
            .flat_map(|t| &mut t.methods);
        for param in methods.flat_map(|m| &mut m.params).flatten() {
            param.var = names.type_params.contains(param.name);
        }
        self.files.push(names);
        Some(())
    }
}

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
        methods: Vec::new(),
        components: Vec::new(),
        unclear: kind == Kind::Annotation,
    };
    match kind {
        Kind::Constant => return Some(ty),
        Kind::Anonymous => {
            // `outer.new I() {}` names a member of the type of `outer`.
            let bare = parent.child(0).is_some_and(|c| c.kind() == "new");
            let name = parent.child_by_field_name("type").filter(|_| bare);
            ty.supers = vec![name.and_then(|n| type_name(n, src))];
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
    ty.unclear |= kind != Kind::Interface && has_modifier(node, is_annotation);
    for child in children(node) {
        match child.kind() {
            "superclass" => ty.supers.extend(types(child, src)),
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
                    ty.components.extend(name.and_then(|n| text(n, src)));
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

/// The simple name of a type written `I` or `I<..>`.
fn type_name<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let node = match node.kind() {
        "generic_type" => children(node).into_iter().next()?,
        _ => node,
    };
    (node.kind() == "type_identifier")
        .then(|| text(node, src))
        .flatten()
}

fn method<'a>(node: Node, src: &'a str) -> Option<Method<'a>> {
    let is_override = |n: &Node| {
        is_annotation(n.kind())
            && n.child_by_field_name("name")
                .and_then(|n| text(n, src))
                .is_some_and(|name| matches!(name, "Override" | "java.lang.Override"))
    };
    Some(Method {
        name: text(node.child_by_field_name("name")?, src)?,
        params: children(node.child_by_field_name("parameters")?)
            .into_iter()
            .filter(|n| n.is_named() && n.kind() != "receiver_parameter")
            .map(|n| param(n, src))
            .collect(),
        is_override: children(node)
            .into_iter()
            .filter(|c| c.kind() == "modifiers")
            .any(|m| children(m).iter().any(is_override)),
        is_fixed: has_modifier(node, |m| matches!(m, "private" | "static" | "final")),
        is_open: has_modifier(node, |m| matches!(m, "public" | "protected")),
    })
}

/// The type of one parameter; `None` for a form not read.
fn param<'a>(node: Node, src: &'a str) -> Option<Param<'a>> {
    let (mut ty, declarator, mut dims) = match node.kind() {
        "formal_parameter" => (node.child_by_field_name("type")?, node, 0),
        "spread_parameter" => {
            let mut parts = children(node)
                .into_iter()
                .filter(|c| c.is_named() && c.kind() != "modifiers" && !is_annotation(c.kind()));
            (parts.next()?, parts.next()?, 1)
        }
        _ => return None,
    };
    dims += dimensions(declarator);
    while ty.kind() == "array_type" {
        dims += dimensions(ty);
        ty = ty.child_by_field_name("element")?;
    }
    if ty.kind() == "generic_type" {
        ty = children(ty).into_iter().next()?;
    }
    if ty.kind() == "scoped_type_identifier" {
        ty = children(ty).pop()?;
    }
    let primitive = matches!(
        ty.kind(),
        "integral_type" | "floating_point_type" | "boolean_type"
    );
    (primitive || ty.kind() == "type_identifier").then_some(())?;
    Some(Param {
        name: text(ty, src)?,
        dims,
        primitive,
        var: false,
    })
}

/// How many `[]` the `dimensions` of `node` have.
fn dimensions(node: Node) -> usize {
    node.child_by_field_name("dimensions").map_or(0, |d| {
        children(d).iter().filter(|c| c.kind() == "[").count()
    })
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
fn children(n: Node) -> Vec<Node> {
    let mut c = n.walk();
    n.children(&mut c).filter(|n| !n.is_extra()).collect()
}

fn text<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    src.get(n.byte_range())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::analyze;
    use std::path::Path;

    const K: &str = "class K {\n    void run() {\n    }\n}\n";
    const EMPTY: &str = "class K {\n}\n";
    const EDITED: &str = "class K {\n    void run() {\n        go();\n    }\n}\n";
    const B: &str = "class B extends K {\n    @Override\n    void run() {\n    }\n}\n";

    /// The names of a merge of `K.java` on one side, `B.java` on the other.
    fn names(k: &str, b: &str) -> Vec<String> {
        let lang = crate::Language::from_path(Path::new("K.java")).unwrap();
        let found = [[k, K, "", b], [K, k, b, ""]].map(|[k_ours, k_theirs, b_ours, b_theirs]| {
            let files = [
                analyze(lang, Some("K.java"), [K, k_ours, k_theirs, k]).unwrap(),
                analyze(lang, Some("B.java"), ["", b_ours, b_theirs, b]).unwrap(),
            ];
            let files: Vec<&FileAnalysis> = files.iter().collect();
            let mut names: Vec<String> = candidates(&files).iter().map(|n| n.to_string()).collect();
            names.sort_unstable();
            names
        });
        assert_eq!(found[0], found[1]);
        found[0].clone()
    }

    /// Without a candidate, the check reads no tree.
    #[test]
    fn other_changes_give_no_candidate() {
        assert_eq!(names(EMPTY, B), ["run"]);
        for (what, k, b) in [
            ("a body edit and an @Override", EDITED, B),
            ("a removal alone", EMPTY, ""),
            ("an @Override alone", K, B),
            (
                "a removal and a class without @Override",
                EMPTY,
                "class B extends K {\n    void run() {}\n}\n",
            ),
            (
                "a removal and an @Override of another method",
                EMPTY,
                "class B extends K {\n    @Override\n    void go() {}\n}\n",
            ),
        ] {
            assert!(names(k, b).is_empty(), "{what}");
        }
    }
}
