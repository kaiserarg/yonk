//! Part of check 1, [`FindingKind::BrokenReference`]: one side adds a type
//! parameter to a generic Java class, interface or record, or removes one, and
//! the other adds a use with the old number of type arguments. Git merges this
//! cleanly, but the result does not compile (`wrong number of type arguments;
//! required 2`, or `type K does not take parameters` when none is left).
//!
//! The same goes for a side that bounds a type parameter, or narrows its bound
//! (`K<T>` to `K<T extends Number>`), and a use the other side adds with a type
//! argument outside the new bound (`K<String>`: `type argument String is not
//! within bounds of type-variable T`).
//!
//! # What counts
//!
//! A type is followed when every version of the merge declares its name once,
//! in the same file and class, base has at least one type parameter, exactly
//! one side has another number of them, and the merge kept that side's number.
//! That number may be 0, also because the type became an enum. The type is
//! broken by a `K<..>` with base's number of arguments, wherever a type can
//! stand: `K<String> k`, `new K<String>()`, `extends K<String>`,
//! `List<K<String>>`. The full name of a top-level type (`p.K<String>`) is read
//! like `K<String>`.
//!
//! A file is reported, once, when the other side added such a use to it and
//! the merged text has one. The side that changed the type must have none at
//! all, not even one that may mean another type: otherwise it was broken before
//! the merge, or misread here.
//!
//! # Bounds
//!
//! When all versions agree on the number of type parameters, each parameter whose
//! bounds exactly one side changed, and the merge kept, is compared with the
//! arguments in its place. Both types must be known: one of [`JDK`], or a type
//! the merge declares and shows all supertypes of. An argument is outside the
//! bounds if it is surely no subtype of one of them.
//!
//! A file is reported, once for each parameter, when the other side added a use
//! with such an argument to it, and that argument surely fits the bounds that
//! side has. The side that changed the bounds must have no use at all with that
//! argument, or with another one outside its bounds.
//!
//! # What is left out
//!
//! The raw type `K` and the diamond `new K<>()` are right with any number of
//! type parameters, and so are `p.K` and `new p.K<>()`.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a merge with a Java file that can't be parsed (see [`looks_like_java`]);
//! a type name that is declared twice, is a type parameter, or is imported from
//! elsewhere; a type of another source tree (see [`sees`]), or of another
//! package without `public`; a type of the default package when a file that
//! can't be parsed, in any language, has its name; and a type name used inside a
//! type with a supertype the merge doesn't show, from which it may inherit a
//! member type of that name. That holds for the supertypes of the JDK too.
//!
//! The `p` of `p.K<..>` may also be a type, which wins over the package. So a use
//! by full name is left out if a part of the package's name starts with an
//! uppercase letter, or is also a type of the merge or a type parameter, an
//! import or a variable of the file, and in a file with a `.*` import.
//!
//! A type `p` in a file that is not part of the merge is not seen, so a use
//! that means a member of it is taken for one of the package's type. In the same
//! way, a class named like a type of [`JDK`] (`p.Number`) in a file that is not
//! part of the merge is not seen, so its name is taken for the JDK's type.
//!
//! Wildcards and type variables are never outside a bound here.
//!
//! Known misses: a type that was not generic before; a type that was deleted,
//! renamed or moved to another file; member types by a longer name
//! (`Outer.K<..>`, `p.Outer.K<..>`); a full name in a file with any `.*` import,
//! or whose package is written with spaces or comments; types imported with
//! `.*`; a declaration with a comment between `class`, its name and its `<`; and
//! what is left out above, most often a use inside a type that extends or
//! implements an unseen one.
//!
//! Known misses for bounds: a bound with type arguments (`Comparable<T>`,
//! `A<String>`) or that is a type parameter; an argument that is an array or a
//! wildcard, or is annotated; a bound or an argument by its full name
//! (`java.lang.String`, `p.A`); types of the JDK outside [`JDK`]; a bound changed
//! together with the number of type parameters; and an argument that no longer
//! fits because its class lost a supertype.
//!
//! # Cost
//!
//! A text scan for generic declarations in each Java file a side changed. Only
//! when a type parameter list differs there, or is gone from a type the file still
//! declares, and a file the other side changed has the type's name: one walk of
//! every merged Java file, and then, only if one has a use with the wrong number
//! of arguments or with one outside its bound, of the other versions that differ
//! from it.

use super::paths_rust::{children, text};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use tree_sitter::{Node, Tree};

/// The words that declare a type that can have type parameters.
const GENERIC_KINDS: &[&str] = &["class", "interface", "record"];

/// The words that declare a type.
const KINDS: &[&str] = &["class", "interface", "record", "enum"];

/// The types of `java.lang` whose supertypes are known here (see [`jdk_fits`]).
const JDK: &[&str] = &[
    "Object",
    "String",
    "CharSequence",
    "Number",
    "Integer",
    "Long",
    "Short",
    "Byte",
    "Double",
    "Float",
    "Character",
    "Boolean",
];

/// The most characters a type parameter list is read for, so that text with
/// many unclosed `<` is not scanned to its end for each.
const MAX_LIST: usize = 4096;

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
    names.retain(|name| merged.has_wrong_use(name) || merged.has_refused_use(name));
    if names.is_empty() {
        return Some(Vec::new());
    }
    let base = Version::new(files, BASE, opaque, Some(&merged))?;
    let ours = Version::new(files, OURS, opaque, Some(&merged))?;
    let theirs = Version::new(files, THEIRS, opaque, Some(&merged))?;

    let mut out = Vec::new();
    for name in names {
        let versions = [&base, &ours, &theirs, &merged];
        let Some(t) = Target::new(name, versions) else {
            out.extend(bound_findings(files, name, versions).unwrap_or_default());
            continue;
        };
        let (side, other) = match t.side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        if (0..files.len()).any(|file| side.named(file, name, t.old).next().is_some()) {
            continue; // Broken before the merge, or the name is unclear.
        }
        for (file, f) in files.iter().enumerate() {
            let before = base.named(file, name, t.old).count();
            if other.sure(file, name, t.old).count() <= before {
                continue;
            }
            let lines: BTreeSet<usize> = merged
                .sure(file, name, t.old)
                .map(|u| line(f.src[MERGED], u.at))
                .collect::<Option<_>>()?;
            if !lines.is_empty() {
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::BrokenReference,
                    symbol: name.to_string(),
                    side: Some(t.side),
                    message: t.message(&lines),
                });
            }
        }
    }
    Some(out)
}

/// The line of the byte `at` of `src`.
fn line(src: &str, at: usize) -> Option<usize> {
    Some(src.get(..at)?.matches('\n').count() + 1)
}

/// The uses of the type `name` with an argument outside a bound that one side
/// changed, given base, ours, theirs and the merge. `None` if they don't all
/// declare the type once, in the same place and with as many type parameters.
fn bound_findings(
    files: &[&FileAnalysis],
    name: &str,
    versions: [&Version; 4],
) -> Option<Vec<Finding>> {
    let [base, ours, theirs, merged] = versions;
    let types = declared_once(name, versions)?;
    let count = types[3].params.len();
    if types.iter().any(|ty| ty.params.len() != count) {
        return None;
    }
    let mut out = Vec::new();
    for (index, param) in types[3].params.iter().enumerate() {
        let [b, o, t, m] = types.map(|ty| ty.params.get(index).map(|p| &p.bounds));
        let (side, changing, other) = if m == b {
            continue;
        } else if o == m && t == b {
            (MergeSide::Ours, ours, theirs)
        } else if t == m && o == b {
            (MergeSide::Theirs, theirs, ours)
        } else {
            continue;
        };
        // The arguments outside the bounds, by file, with the lines they are at.
        let mut refused: Vec<BTreeMap<&str, BTreeSet<usize>>> = Vec::new();
        for (file, f) in files.iter().enumerate() {
            let mut here: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
            for u in merged.sure(file, name, count) {
                if merged.fits(file, u, index) == Some(false) {
                    let at = line(f.src[MERGED], u.at)?;
                    here.entry(u.arg(index)?).or_default().insert(at);
                }
            }
            refused.push(here);
        }
        let was_broken = |file: usize, u: &Use| {
            u.arg(index)
                .is_some_and(|a| refused.iter().any(|here| here.contains_key(a)))
                || changing.fits(file, u, index) == Some(false)
        };
        if (0..files.len()).any(|file| {
            let mut uses = changing.named(file, name, count);
            uses.any(|u| was_broken(file, u))
        }) {
            continue; // Broken before the merge, or the name is unclear.
        }
        for (file, (f, mut here)) in files.iter().zip(refused).enumerate() {
            // Keep what the other side added, and its own bounds allow.
            here.retain(|a, _| {
                let before = base.named(file, name, count);
                let before = before.filter(|u| u.arg(index) == Some(*a)).count();
                let now = other.sure(file, name, count);
                let now = now.filter(|u| u.arg(index) == Some(*a));
                now.filter(|u| other.fits(file, u, index) == Some(true))
                    .count()
                    > before
            });
            if !here.is_empty() {
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::BrokenReference,
                    symbol: name.to_string(),
                    side: Some(side),
                    message: bound_message(side, &types[3].path, param, &here),
                });
            }
        }
    }
    Some(out)
}

/// `uses`: the refused arguments, and the lines they are at in the merged text.
fn bound_message(
    side: MergeSide,
    path: &str,
    param: &Param,
    uses: &BTreeMap<&str, BTreeSet<usize>>,
) -> String {
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let bounds: Vec<String> = param.bounds.iter().map(|b| words(b)).collect();
    let args: Vec<String> = uses.keys().map(|a| format!("`{a}`")).collect();
    let lines: BTreeSet<usize> = uses.values().flatten().copied().collect();
    let at: Vec<String> = lines.iter().map(usize::to_string).collect();
    let s = |n: usize| if n == 1 { "" } else { "s" };
    let one = args.len() == 1 && lines.len() == 1;
    format!(
        "{} bounded type parameter `{}` of `{path}` by `{}`, but {} added {} with type argument{} {} at line{} {}",
        side.name(),
        param.name,
        bounds.join(" & "),
        side.other().name(),
        if one { "a use" } else { "uses" },
        s(args.len()),
        args.join(", "),
        s(lines.len()),
        at.join(", "),
    )
}

// ------------------------------------------------------------------- Gate

/// The names of the types whose type parameters one side may have changed and
/// the other may have added a use of.
fn candidates<'a>(files: &[&FileAnalysis<'a>]) -> BTreeSet<&'a str> {
    let mut out = BTreeSet::new();
    for (side, other) in [(OURS, THEIRS), (THEIRS, OURS)] {
        let used = |name: &str| {
            files
                .iter()
                .any(|f| f.src[other] != f.src[BASE] && mentions(f.src[other], name))
        };
        for f in files.iter().filter(|f| f.src[side] != f.src[BASE]) {
            let base = headers(f.src[BASE]);
            if base.is_empty() {
                continue;
            }
            let now = headers(f.src[side]);
            for (name, old) in base {
                let changed = match now.get(name) {
                    Some(lists) => *lists != old,
                    None => declares(f.src[side], name),
                };
                if changed && used(name) {
                    out.insert(name);
                }
            }
        }
    }
    out
}

/// The `<..>` after each `class K`, `interface K` and `record K` in `src`, by
/// name. Comments and strings are read too: this only says where to look.
fn headers(src: &str) -> HashMap<&str, Vec<&str>> {
    let mut out: HashMap<&str, Vec<&str>> = HashMap::new();
    for (name, rest) in declarations(src, GENERIC_KINDS) {
        if let Some(list) = type_list(rest.trim_start()) {
            out.entry(name).or_default().push(list);
        }
    }
    out
}

/// Whether `src` has a `class K`, or another kind of type, with this name.
fn declares(src: &str, name: &str) -> bool {
    declarations(src, KINDS).any(|(found, _)| found == name)
}

/// The name after each of the words `kinds` in `src`, and the text after it.
fn declarations<'a>(
    src: &'a str,
    kinds: &'static [&'static str],
) -> impl Iterator<Item = (&'a str, &'a str)> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let found = kinds.iter().flat_map(move |word| {
        src.match_indices(*word)
            .map(move |(at, _)| (at, word.len()))
    });
    found.filter_map(move |(at, len)| {
        let before = src.get(..at)?.chars().next_back();
        let rest = src.get(at + len..)?;
        if before.is_some_and(is_word) || !rest.starts_with(char::is_whitespace) {
            return None;
        }
        let rest = rest.trim_start();
        let name = rest.split(|c| !is_word(c)).next()?;
        (!name.is_empty()).then_some((name, rest.strip_prefix(name)?))
    })
}

/// The `<..>` that `text` starts with; `None` without one or if it is not
/// closed.
fn type_list(text: &str) -> Option<&str> {
    if !text.starts_with('<') {
        return None;
    }
    let mut depth = 0usize;
    for (i, c) in text.char_indices().take(MAX_LIST) {
        match c {
            '<' => depth += 1,
            '>' => depth = depth.checked_sub(1)?,
            _ => {}
        }
        if depth == 0 {
            return text.get(..=i);
        }
    }
    None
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

/// The type `name` in each version; `None` if they don't all declare it once
/// and in the same place.
fn declared_once<'v, 'a>(
    name: &str,
    versions: [&'v Version<'a, '_>; 4],
) -> Option<[&'v Type<'a>; 4]> {
    let [Some(b), Some(o), Some(t), Some(m)] = versions.map(|v| v.only(name)) else {
        return None;
    };
    let same = |((file, _), ty): (At, &Type)| file == m.0 .0 && ty.path == m.1.path;
    [b, o, t]
        .into_iter()
        .all(same)
        .then_some([b.1, o.1, t.1, m.1])
}

/// A generic type that one side gave another number of type parameters.
struct Target<'v> {
    /// `Outer.Inner`
    path: &'v str,
    /// How many type parameters it has in base and in the merge.
    old: usize,
    new: usize,
    side: MergeSide,
}

impl<'v> Target<'v> {
    /// The type `name`, given base, ours, theirs and the merge. `None` if they
    /// don't all declare it once and in the same place, or no single side changed
    /// the number of parameters of a type that had some.
    fn new(name: &str, versions: [&'v Version; 4]) -> Option<Self> {
        let types = declared_once(name, versions)?;
        let [old, ours, theirs, new] = types.map(|ty| ty.params.len());
        let side = match (ours, theirs) {
            (o, t) if o == new && t == old => MergeSide::Ours,
            (o, t) if o == old && t == new => MergeSide::Theirs,
            _ => return None,
        };
        (old >= 1 && new != old).then_some(Target {
            path: &types[3].path,
            old,
            new,
            side,
        })
    }

    /// `lines`: where the uses are in the merged text.
    fn message(&self, lines: &BTreeSet<usize>) -> String {
        let s = |n: usize| if n == 1 { "" } else { "s" };
        let uses = if lines.len() == 1 { "a use" } else { "uses" };
        let at: Vec<String> = lines.iter().map(usize::to_string).collect();
        format!(
            "{} changed `{}` from {} type parameter{} to {}, but {} added {uses} with {} type argument{} at line{} {}",
            self.side.name(),
            self.path,
            self.old,
            s(self.old),
            self.new,
            self.side.other().name(),
            self.old,
            s(self.old),
            s(lines.len()),
            at.join(", "),
        )
    }
}

// --------------------------------------------------------------- One file

/// A type parameter: `T extends A & B`.
struct Param<'a> {
    name: &'a str,
    /// The texts `A` and `B`.
    bounds: Vec<&'a str>,
}

/// A type one version of a file declares.
struct Type<'a> {
    /// Empty for a body without a name.
    name: &'a str,
    /// `Outer.Inner`
    path: String,
    /// Its type parameters; empty for a kind that can't have any.
    params: Vec<Param<'a>>,
    is_public: bool,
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

/// `K<..>` with at least one argument.
struct Use<'a> {
    name: &'a str,
    /// What is before the last dot: `p` in `p.K<..>`. It may be a type, too.
    package: Option<&'a str>,
    /// The simple name of each argument; `None` for a form not read, such as a
    /// wildcard, an array or `p.A`.
    args: Vec<Option<&'a str>>,
    at: usize,
    /// The type it is in, or in whose header.
    within: Option<usize>,
}

impl<'a> Use<'a> {
    /// The simple name of the argument `index`, if it has one.
    fn arg(&self, index: usize) -> Option<&'a str> {
        *self.args.get(index)?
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
    /// Whether it has an import with `.*`.
    star: bool,
    type_params: HashSet<&'a str>,
    /// The names of all its variables.
    vars: HashSet<&'a str>,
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
        // The `K<..>` of the last `outer.new K<..>()`, a member of `outer`'s type.
        let mut member: Option<usize> = None;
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
            if node.kind() == "object_creation_expression" {
                let first = children(node).into_iter().next();
                if first.is_some_and(|c| c.kind() != "new") {
                    member = node.child_by_field_name("type").map(|n| n.id());
                }
            }
            if member != Some(node.id()) {
                readable &= out.visit(node, src, within).is_some();
            }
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
                    self.star = true;
                } else {
                    let name = path.child_by_field_name("name").unwrap_or(path);
                    self.imports.push((text(name, src)?, text(path, src)?));
                }
            }
            "type_parameter" => {
                self.type_params.insert(type_param(node, src)?.name);
            }
            "generic_type" => {
                let parts = children(node);
                let args = parts.iter().find(|c| c.kind() == "type_arguments")?;
                let args = children(*args).into_iter().filter(Node::is_named);
                let args: Vec<_> = args.map(|a| simple_type(a, src)).collect();
                // The diamond has no arguments.
                let name = parts.first().and_then(|n| type_name(*n, src));
                if let (Some((package, name)), true) = (name, !args.is_empty()) {
                    self.uses.push(Use {
                        name,
                        package,
                        args,
                        at: node.start_byte(),
                        within,
                    });
                }
            }
            "variable_declarator"
            | "formal_parameter"
            | "catch_formal_parameter"
            | "enhanced_for_statement"
            | "resource"
            | "instanceof_expression"
            | "enum_constant" => self.add_var(node.child_by_field_name("name"), src),
            // `p -> ..`
            "lambda_expression" => self.add_var(node.child_by_field_name("parameters"), src),
            "inferred_parameters" | "type_pattern" | "record_pattern_component" => {
                for child in children(node) {
                    self.add_var(Some(child), src);
                }
            }
            _ => {}
        }
        Some(())
    }

    /// Add the variable `name`, if it is one name.
    fn add_var(&mut self, name: Option<Node>, src: &'a str) {
        let name = name.filter(|n| n.kind() == "identifier");
        self.vars.extend(name.and_then(|n| text(n, src)));
    }
}

/// The parts of a type's name: `K`, or `p` and `K` of `p.K`. `None` for a form
/// not read, such as `Outer<X>.K`.
fn type_name<'a>(node: Node, src: &'a str) -> Option<(Option<&'a str>, &'a str)> {
    if node.kind() == "type_identifier" {
        return Some((None, text(node, src)?));
    }
    if node.kind() != "scoped_type_identifier" {
        return None;
    }
    let parts = children(node);
    let package = parts
        .first()
        .filter(|c| matches!(c.kind(), "type_identifier" | "scoped_type_identifier"))?;
    let name = parts.last().filter(|c| c.kind() == "type_identifier")?;
    Some((Some(text(*package, src)?), text(*name, src)?))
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
    let is_generic_kind = matches!(
        node.kind(),
        "class_declaration" | "interface_declaration" | "record_declaration"
    );
    let list = node.child_by_field_name("type_parameters");
    let params = list.filter(|_| is_generic_kind).map(children);
    let params = params.into_iter().flatten();
    let params = params
        .filter(|p| p.kind() == "type_parameter")
        .map(|p| type_param(p, src))
        .collect::<Option<_>>()?;
    // The components of a record also see the types it inherits.
    let body = match node.kind() {
        "class_body" => node,
        "record_declaration" => node.child_by_field_name("parameters")?,
        _ => node.child_by_field_name("body")?,
    };
    Some(Type {
        name,
        path,
        params,
        is_public: children(node)
            .into_iter()
            .filter(|c| c.kind() == "modifiers")
            .flat_map(children)
            .any(|m| m.kind() == "public"),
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

/// The type parameter `node`.
fn type_param<'a>(node: Node, src: &'a str) -> Option<Param<'a>> {
    let parts = children(node);
    let name = parts.iter().find(|c| c.kind() == "type_identifier")?;
    let bounds = parts.iter().filter(|c| c.kind() == "type_bound");
    let bounds = bounds.flat_map(|b| children(*b)).filter(Node::is_named);
    Some(Param {
        name: text(*name, src)?,
        bounds: bounds.map(|b| text(b, src)).collect::<Option<_>>()?,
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

// These have twins in `modifiers_java.rs`, which are private there.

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

/// A type whose supertypes are known.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Known {
    /// One of [`JDK`].
    Jdk(&'static str),
    /// One the merge declares.
    Own(At),
}

/// Whether the type `arg` of [`JDK`] is a subtype of `bound`. All of them are
/// final or implement only types of the JDK, so never one of the merge.
fn jdk_fits(arg: &str, bound: Known) -> bool {
    let Known::Jdk(bound) = bound else {
        return false;
    };
    let is_number = || {
        matches!(
            arg,
            "Integer" | "Long" | "Short" | "Byte" | "Double" | "Float"
        )
    };
    match bound {
        "Object" => true,
        "CharSequence" if arg == "String" => true,
        "Number" if is_number() => true,
        _ => arg == bound,
    }
}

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
        if !ty.top_level || !sees(here.root?, there.root?) {
            return None;
        }
        let (from, package) = match (here.package, there.package) {
            (Some(from), Some(package)) => (from, package),
            (None, None) => {
                // The default package: its types can't be imported, and a text
                // that can't be read is not known to be Java without a `package`.
                let unclear = here.imports.iter().any(|i| i.0 == name)
                    || self.opaque.iter().any(|o| mentions(o, name));
                return (!unclear).then_some((to, t));
            }
            _ => return None,
        };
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
            part.starts_with(char::is_uppercase)
                || self.by_name.contains_key(part)
                || here.type_params.contains(part)
                || here.vars.contains(part)
                || here.imports.iter().any(|i| i.0 == part)
                || self.may_hide(part)
        };
        if package.split('.').any(may_be_type) {
            return None;
        }
        // A file without a path has no root, but sees its own types.
        let visible = to == file
            || (sees(here.root?, there.root?) && (ty.is_public || here.package == there.package));
        visible.then_some((to, t))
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

    /// The uses in `file` of any type `name` with `args` type arguments. One by
    /// full name counts only with the package of the type followed: `q.K<..>`
    /// says nothing about `p.K`.
    fn named<'s>(
        &'s self,
        file: usize,
        name: &'s str,
        args: usize,
    ) -> impl Iterator<Item = &'s Use<'a>> {
        let declaring = self.only(name).and_then(|((to, _), _)| self.files.get(to));
        let package = declaring.and_then(|f| f.package);
        let uses = self.files.get(file).into_iter().flat_map(|f| &f.uses);
        uses.filter(move |u| {
            u.args.len() == args && u.name == name && (u.package.is_none() || u.package == package)
        })
    }

    /// Those that surely mean the only type of the merge with that name.
    fn sure<'s>(
        &'s self,
        file: usize,
        name: &'s str,
        args: usize,
    ) -> impl Iterator<Item = &'s Use<'a>> {
        self.named(file, name, args)
            .filter(move |u| self.is_sure(file, u).is_some())
    }

    fn is_sure(&self, file: usize, u: &Use) -> Option<()> {
        match u.package {
            Some(package) => self.lookup_full(file, package, u.name)?,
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

    /// Whether some use surely has another number of type arguments than the
    /// type `name` has parameters.
    fn has_wrong_use(&self, name: &str) -> bool {
        let params = self.only(name).map_or(0, |(_, ty)| ty.params.len());
        self.files.iter().enumerate().any(|(file, f)| {
            let mut wrong = f
                .uses
                .iter()
                .filter(|u| u.name == name && u.args.len() != params);
            wrong.any(|u| self.is_sure(file, u).is_some())
        })
    }

    /// Whether some use surely has a type argument outside its bounds.
    fn has_refused_use(&self, name: &str) -> bool {
        let params = self.only(name).map_or(0, |(_, ty)| ty.params.len());
        (0..self.files.len()).any(|file| {
            self.named(file, name, params).any(|u| {
                (0..params).any(|index| self.fits(file, u, index) == Some(false))
                    && self.is_sure(file, u).is_some()
            })
        })
    }

    /// Whether the argument `index` of `u` is within the bounds that the only
    /// type with that name has for it; `None` if that is unclear.
    fn fits(&self, file: usize, u: &Use, index: usize) -> Option<bool> {
        let arg = self.resolve(file, u.arg(index)?, u.at)?;
        let ((to, _), ty) = self.only(u.name)?;
        if let Some(outer) = ty.outer {
            // It may inherit a member type with the name of a bound.
            self.shows_supers((to, outer))?;
        }
        let mut all = Some(true);
        for bound in &ty.params.get(index)?.bounds {
            let bound = self.resolve(to, bound, ty.range.start);
            match bound.and_then(|bound| self.is_subtype(arg, bound)) {
                Some(true) => {}
                Some(false) => return Some(false),
                None => all = None,
            }
        }
        all
    }

    /// The type that `name` means at `at` in `file`, if that is certain once no
    /// type around `at` inherits another one.
    fn resolve(&self, file: usize, name: &str, at: usize) -> Option<Known> {
        let Some(jdk) = JDK.iter().find(|jdk| **jdk == name) else {
            return self.lookup(file, name, at).map(Known::Own);
        };
        let here = self.files.get(file)?;
        let elsewhere =
            |i: &(&str, &str)| i.0 == name && i.1.strip_prefix("java.lang.") != Some(name);
        let unclear = self.by_name.contains_key(name)
            || here.type_params.contains(name)
            || self.may_hide(name)
            || here.imports.iter().any(elsewhere);
        (!unclear).then_some(Known::Jdk(jdk))
    }

    /// Whether `arg` is `bound` or a subtype of it; `None` if it has supertypes
    /// the merge doesn't show.
    fn is_subtype(&self, arg: Known, bound: Known) -> Option<bool> {
        let start = match arg {
            Known::Jdk(arg) => return Some(jdk_fits(arg, bound)),
            Known::Own(_) if bound == Known::Jdk("Object") => return Some(true),
            Known::Own(at) => at,
        };
        let mut unclear = false;
        let mut todo = vec![start];
        let mut seen = HashSet::from([start]);
        while let Some(at) = todo.pop() {
            if Known::Own(at) == bound {
                return Some(true);
            }
            let ty = self.get(at)?;
            let outer = ty.outer.map(|o| self.shows_supers((at.0, o)));
            if outer == Some(None) {
                unclear = true; // Its supertypes may be inherited member types.
                continue;
            }
            for sup in &ty.supers {
                match sup.and_then(|sup| self.resolve(at.0, sup, ty.range.start)) {
                    Some(Known::Jdk(sup)) if jdk_fits(sup, bound) => return Some(true),
                    Some(Known::Jdk(_)) => {}
                    Some(Known::Own(sup)) => {
                        if seen.insert(sup) {
                            todo.push(sup);
                        }
                    }
                    None => unclear = true,
                }
            }
        }
        (!unclear).then_some(false)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    #[test]
    fn type_parameter_lists_are_seen_in_the_text() {
        for (text, want) in [
            ("class K<T> {}", &[("K", "<T>")][..]),
            ("public interface K <T, V> {}", &[("K", "<T, V>")]),
            ("record K<T>(T t) {}", &[("K", "<T>")]),
            ("class\n    K<\n    T\n> {}", &[("K", "<\n    T\n>")]),
            (
                "class K<T extends Comparable<List<T>>> extends A<T> {}",
                &[("K", "<T extends Comparable<List<T>>>")],
            ),
            ("class Ké<Tü> {} // é", &[("Ké", "<Tü>")]),
            ("class K {} interface L<T> {}", &[("L", "<T>")]),
            ("class K extends A<T> {}", &[]),
            ("subclass K<T>", &[]),
            ("éclass K<T>", &[]),
            ("classK<T>", &[]),
            ("K.class <T>", &[]),
            ("enum K<T>", &[]),
            ("class K<T", &[]),
            ("class K<é", &[]),
            ("class K<", &[]),
            ("class é", &[]),
            ("class ", &[]),
            ("class", &[]),
            ("", &[]),
        ] {
            let want: HashMap<&str, Vec<&str>> = want
                .iter()
                .map(|(name, list)| (*name, vec![*list]))
                .collect();
            assert_eq!(headers(text), want, "{text:?}");
        }
    }

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[[&str; 4]]) -> (usize, bool) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .zip(["p/K.java", "p/U.java"])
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
    fn trees_are_read_only_after_type_parameters_changed() {
        const PLAIN: &str = "package p;\n\nclass K {\n}\n";
        const ONE: &str = "package p;\n\nclass K<T> {\n}\n";
        const TWO: &str = "package p;\n\nclass K<T, V> {\n}\n";
        const EDITED: &str = "package p;\n\nclass K<T> {\n    int n;\n}\n";
        const RENAMED: &str = "package p;\n\nclass L<T> {\n}\n";
        const USE: &str = "package p;\n\nclass U {\n    K<String> k;\n}\n";
        const OTHER: &str = "package p;\n\nclass U {\n    int k;\n}\n";
        let used = ["", "", USE, USE];
        let k = [ONE, TWO, ONE, TWO];
        assert_eq!(cost(&[k, used]), (1, true));
        let removed = [ONE, PLAIN, ONE, PLAIN];
        assert_eq!(cost(&[removed, used]), (1, true));
        const FULL: &str = "package p;\n\nclass U {\n    p.K<String> k;\n}\n";
        let full = ["", "", FULL, FULL];
        assert_eq!(cost(&[k, full]), (1, true));
        for (name, files) in [
            ("an edited type", [[ONE, EDITED, ONE, EDITED], used]),
            ("edited, a full name", [[ONE, EDITED, ONE, EDITED], full]),
            ("not generic before", [[PLAIN, ONE, PLAIN, ONE], used]),
            ("a new type", [["", TWO, "", TWO], used]),
            ("no use of the name", [k, ["", "", OTHER, OTHER]]),
            ("a use on the same side", [k, ["", USE, "", USE]]),
            ("a deleted type", [[ONE, "", ONE, ""], used]),
            ("a renamed type", [[ONE, RENAMED, ONE, RENAMED], used]),
            ("removed, no use", [removed, ["", "", OTHER, OTHER]]),
            ("removed, same side", [removed, ["", USE, "", USE]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }

    #[test]
    fn trees_are_read_only_after_a_bound_changed() {
        const FREE: &str = "package p;\n\nclass K<T> {\n}\n";
        const BOUND: &str = "package p;\n\nclass K<T extends Number> {\n}\n";
        const EDITED: &str = "package p;\n\nclass K<T extends Number> {\n    int n;\n}\n";
        const USE: &str = "package p;\n\nclass U {\n    K<String> k;\n}\n";
        const FITS: &str = "package p;\n\nclass U {\n    K<Integer> k;\n}\n";
        const OTHER: &str = "package p;\n\nclass U {\n    int k;\n}\n";
        let k = [FREE, BOUND, FREE, BOUND];
        assert_eq!(cost(&[k, ["", "", USE, USE]]), (1, true));
        // Only the merge is read when no argument is outside the bound.
        assert_eq!(cost(&[k, ["", "", FITS, FITS]]).0, 0);
        for (name, files) in [
            (
                "an edited body",
                [[BOUND, EDITED, BOUND, EDITED], ["", "", USE, USE]],
            ),
            ("no use of the name", [k, ["", "", OTHER, OTHER]]),
            ("a use on the same side", [k, ["", USE, "", USE]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }
}
