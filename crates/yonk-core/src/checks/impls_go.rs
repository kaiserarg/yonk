//! Part of check 5, [`FindingKind::MissingField`]: one side adds a method to
//! a Go interface, the other adds a type with an assertion that it implements
//! that interface (`var _ I = T{}`, `&T{}` or `(*T)(nil)`), written for the
//! old method set. Git merges this cleanly, but the result does not compile.
//!
//! # What counts
//!
//! Go interfaces are implicit, so only an explicit package-level assertion is
//! judged. The type and the interface must both be declared, in full, by the
//! merge's files of one package (a directory and a package name).
//!
//! The check can't see the files of the package that the merge left alone, and
//! one of them may define the method. So the type must be new: base declares
//! no `T` in the merge's files, and an unchanged file can't have a method of a
//! type that base lacks.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: embedded fields and interfaces, type parameters, aliases of the type,
//! names declared twice, build constraints (another file may declare the
//! interface again), `//go:generate` (it may write the method), and a file
//! without a path (its package is unknown).
//!
//! # Cost
//!
//! The top-level declarations of the merged files, when their text has the
//! words `interface` and `var`; those of the other versions only when the
//! merged files have an assertion.

use super::fields::go_struct_members;
use super::{mentions, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
use crate::Language;
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node;

/// `GOOS` and `GOARCH` values that constrain a file by its name
/// (`x_linux.go`), from Go's `internal/syslist`.
const PLATFORMS: &[&str] = &[
    "aix",
    "android",
    "darwin",
    "dragonfly",
    "freebsd",
    "hurd",
    "illumos",
    "ios",
    "js",
    "linux",
    "nacl",
    "netbsd",
    "openbsd",
    "plan9",
    "solaris",
    "wasip1",
    "windows",
    "zos",
    "386",
    "amd64",
    "amd64p32",
    "arm",
    "armbe",
    "arm64",
    "arm64be",
    "loong64",
    "mips",
    "mipsle",
    "mips64",
    "mips64le",
    "mips64p32",
    "mips64p32le",
    "ppc",
    "ppc64",
    "ppc64le",
    "riscv",
    "riscv64",
    "s390",
    "s390x",
    "sparc",
    "sparc64",
    "wasm",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = files
        .iter()
        .filter(|f| f.lang == Language::Go && f.path.is_some())
        .collect();
    let any_has = |word: &str| files.iter().any(|f| f.src[MERGED].contains(word));
    if !any_has("interface") || !any_has("var") {
        return;
    }
    // A file that can't be read may define anything.
    let readable = |f: &&FileAnalysis| (0..4).all(|v| f.tree_ok(v));
    if !files.iter().all(readable) {
        return;
    }
    let Some(merged) = collect(&files, MERGED) else {
        return;
    };
    if merged.values().all(|p| p.asserts.is_empty()) {
        return;
    }
    let (Some(base), Some(ours), Some(theirs)) = (
        collect(&files, BASE),
        collect(&files, OURS),
        collect(&files, THEIRS),
    ) else {
        return;
    };
    let versions = [base, ours, theirs, merged];
    for (key, pkg) in &versions[MERGED] {
        let [Some(base), Some(ours), Some(theirs)] =
            [BASE, OURS, THEIRS].map(|v| versions[v].get(key))
        else {
            continue; // The interface is not in every version.
        };
        let merge = Merge {
            files: &files,
            pkgs: [base, ours, theirs, pkg],
        };
        let generated = pkg
            .files
            .iter()
            .any(|&i| files[i].src[MERGED].contains("//go:generate"));
        if generated || opaque.iter().any(|t| in_package(t, key.1)) {
            continue;
        }
        for (&(ty, iface), at) in &pkg.asserts {
            if opaque.iter().any(|t| mentions(t, ty)) {
                continue;
            }
            out.extend(merge.judge(ty, iface, at));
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

/// One package in the four versions.
struct Merge<'m, 'a> {
    files: &'m [&'m FileAnalysis<'a>],
    pkgs: [&'m Pkg<'a>; 4],
}

impl Merge<'_, '_> {
    /// The finding for the assertion that `ty` implements `iface`, which the
    /// merged files in `at` make, if the merge broke it.
    fn judge(&self, ty: &str, iface: &str, at: &[usize]) -> Option<Finding> {
        let [base, ours, theirs, merged] = self.pkgs;
        // One side adds the type, with the assertion.
        let side = match (ours.types.get(ty), theirs.types.get(ty)) {
            (Some(_), None) => MergeSide::Ours,
            (None, Some(_)) => MergeSide::Theirs,
            _ => return None,
        };
        let grower = side.other();
        let author = self.pkgs[side.version()];
        if base.types.contains_key(ty)
            || !author.asserts.contains_key(&(ty, iface))
            || merged.aliases.iter().any(|a| mentions(a, ty))
        {
            return None;
        }
        let declared = [author.concrete(ty)?, merged.concrete(ty)?];

        let (_, old) = base.interface(iface)?;
        let (_, kept) = author.interface(iface)?;
        let (_, grown) = self.pkgs[grower.version()].interface(iface)?;
        let (_, methods) = merged.interface(iface)?;
        if !kept.iter().all(|m| author.has(ty, m)) {
            return None; // Broken before the merge.
        }
        let missing: Vec<&str> = methods
            .iter()
            .copied()
            .filter(|m| !merged.has(ty, m))
            .collect();
        let added = |m: &&str| grown.contains(m) && !kept.contains(m) && !old.contains(m);
        if missing.is_empty() || !missing.iter().all(added) {
            return None;
        }

        let interfaces = self.pkgs.iter().filter_map(|p| p.interface(iface));
        if interfaces
            .map(|(file, _)| file)
            .chain(declared)
            .any(|i| self.constrained(i))
        {
            return None;
        }
        let file = at.iter().copied().find(|&i| !self.constrained(i))?;
        Some(Finding {
            path: self.files[file].path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: ty.to_string(),
            side: Some(grower),
            message: message(ty, iface, grower, &missing),
        })
    }

    /// Whether some builds leave file `i` out, in any version.
    fn constrained(&self, i: usize) -> bool {
        let f = self.files[i];
        f.path.map_or(true, constrained_name)
            || f.src.iter().any(|s| {
                s.lines()
                    .map(str::trim_start)
                    .any(|l| l.starts_with("//go:build") || is_plus_build(l))
            })
    }
}

/// An old-style constraint: `// +build linux`.
fn is_plus_build(line: &str) -> bool {
    line.strip_prefix("//")
        .is_some_and(|l| l.trim_start().starts_with("+build"))
}

/// Whether Go leaves out a file of this name in some builds (`x_linux.go`),
/// or in all of them (`_x.go`, `.x.go`).
fn constrained_name(path: &str) -> bool {
    let name = path.rsplit_once('/').map_or(path, |(_, n)| n);
    let stem = name.strip_suffix(".go").unwrap_or(name);
    let stem = stem.strip_suffix("_test").unwrap_or(stem);
    name.starts_with(['_', '.'])
        || stem
            .rsplit_once('_')
            .is_some_and(|(_, last)| PLATFORMS.contains(&last))
}

fn message(ty: &str, iface: &str, grower: MergeSide, missing: &[&str]) -> String {
    let names: Vec<String> = missing.iter().map(|m| format!("`{m}`")).collect();
    let (methods, them) = match names.len() {
        1 => ("method", "it"),
        _ => ("methods", "them"),
    };
    format!(
        "`{iface}` gained {methods} {} in {}, but `{ty}` from {} is asserted to implement it and lacks {them}",
        names.join(", "),
        grower.name(),
        grower.other().name(),
    )
}

// -------------------------------------------------------------- Packages

/// A type declaration, as far as its method set can be read.
enum TypeDef<'a> {
    /// An interface that lists all its methods.
    Interface(BTreeSet<&'a str>),
    /// A type whose only methods are those declared on it.
    Concrete,
    Unknown,
}

/// What one version of the merge's files declares at the top level of one
/// package. Files are indices.
#[derive(Default)]
struct Pkg<'a> {
    files: Vec<usize>,
    types: BTreeMap<&'a str, Vec<(usize, TypeDef<'a>)>>,
    /// The types that aliases stand for, as written.
    aliases: Vec<&'a str>,
    /// Receiver, as written, and name.
    methods: Vec<(&'a str, &'a str)>,
    /// (type, interface) -> the files that assert it.
    asserts: BTreeMap<(&'a str, &'a str), Vec<usize>>,
}

/// The packages of one version, by directory and name.
type Pkgs<'a> = BTreeMap<(&'a str, &'a str), Pkg<'a>>;

/// The packages of version `v`; `None` if a file can't be read.
fn collect<'a>(files: &[&FileAnalysis<'a>], v: usize) -> Option<Pkgs<'a>> {
    let mut pkgs = Pkgs::new();
    for (i, f) in files.iter().enumerate() {
        let Some(path) = f.path else { continue };
        let tree = f.tree(v)?;
        let src = f.src[v];
        let decls = children(tree.root_node());
        let Some(name) = decls
            .iter()
            .find(|n| n.kind() == "package_clause")
            .and_then(|&n| text(*children(n).first()?, src))
        else {
            continue; // No such file in this version.
        };
        let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
        let pkg = pkgs.entry((dir, name)).or_default();
        pkg.files.push(i);
        for decl in decls {
            match decl.kind() {
                "type_declaration" => {
                    for spec in children(decl) {
                        pkg.add_type(i, spec, src);
                    }
                }
                "method_declaration" => {
                    let field = |name| text(decl.child_by_field_name(name)?, src);
                    pkg.methods.extend(field("receiver").zip(field("name")));
                }
                "var_declaration" => {
                    for child in children(decl) {
                        let specs = match child.kind() {
                            "var_spec_list" => children(child),
                            _ => vec![child],
                        };
                        for pair in specs.into_iter().filter_map(|s| assertion(s, src)) {
                            pkg.asserts.entry(pair).or_default().push(i);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Some(pkgs)
}

impl<'a> Pkg<'a> {
    /// Add a `type_spec` or a `type_alias` of file `file`.
    fn add_type(&mut self, file: usize, spec: Node, src: &'a str) {
        let field = |name| spec.child_by_field_name(name);
        let Some(name) = field("name").and_then(|n| text(n, src)) else {
            return;
        };
        let def = if spec.kind() == "type_alias" {
            self.aliases
                .extend(field("type").and_then(|t| text(t, src)));
            TypeDef::Unknown
        } else if field("type_parameters").is_some() {
            TypeDef::Unknown
        } else {
            field("type").map_or(TypeDef::Unknown, |t| type_def(t, src))
        };
        self.types.entry(name).or_default().push((file, def));
    }

    /// The file of the only declaration of `name`, if it is a type whose
    /// methods can all be read.
    fn concrete(&self, name: &str) -> Option<usize> {
        match self.types.get(name)?.as_slice() {
            [(file, TypeDef::Concrete)] => Some(*file),
            _ => None,
        }
    }

    /// The only declaration of `name`, if it is a readable interface: its file
    /// and methods.
    fn interface(&self, name: &str) -> Option<(usize, &BTreeSet<&'a str>)> {
        match self.types.get(name)?.as_slice() {
            [(file, TypeDef::Interface(methods))] => Some((*file, methods)),
            _ => None,
        }
    }

    /// Whether type `ty` may have the method: one with a pointer receiver counts
    /// too, even where the assertion is about the value.
    fn has(&self, ty: &str, method: &str) -> bool {
        self.methods
            .iter()
            .any(|(receiver, name)| *name == method && mentions(receiver, ty))
    }
}

fn type_def<'a>(ty: Node, src: &'a str) -> TypeDef<'a> {
    match ty.kind() {
        "interface_type" => children(ty)
            .into_iter()
            .map(|m| match m.kind() {
                "method_elem" => text(m.child_by_field_name("name")?, src),
                _ => None, // An embedded interface or a union.
            })
            .collect::<Option<_>>()
            .map_or(TypeDef::Unknown, TypeDef::Interface),
        "struct_type" => {
            let embeds = children(ty)
                .into_iter()
                .flat_map(|list| go_struct_members(list, src))
                .any(|m| m.embedded);
            match embeds {
                true => TypeDef::Unknown,
                false => TypeDef::Concrete,
            }
        }
        "map_type" | "slice_type" | "function_type" => TypeDef::Concrete,
        _ => TypeDef::Unknown,
    }
}

/// The type and the interface of a `var_spec` like `_ I = T{}`.
fn assertion<'a>(spec: Node, src: &'a str) -> Option<(&'a str, &'a str)> {
    let mut c = spec.walk();
    let mut names = spec.children_by_field_name("name", &mut c);
    let name = names.next()?;
    if names.next().is_some() || text(name, src)? != "_" {
        return None;
    }
    let iface = of_kind(spec.child_by_field_name("type")?, "type_identifier")?;
    let value = only(spec.child_by_field_name("value")?)?;
    Some((asserted(value, src)?, text(iface, src)?))
}

/// `T` in `T{}`, `&T{}` or `(*T)(nil)`.
fn asserted<'a>(value: Node, src: &'a str) -> Option<&'a str> {
    let name = match value.kind() {
        "composite_literal" => literal_type(value)?,
        "unary_expression" => literal_type(operand(value, "&", src)?)?,
        // `(*T)(nil)` reads as a call or as a conversion.
        "call_expression" => {
            let arg = only(value.child_by_field_name("arguments")?)?;
            of_kind(arg, "nil")?;
            let function = value.child_by_field_name("function")?;
            let deref = only(of_kind(function, "parenthesized_expression")?)?;
            of_kind(operand(deref, "*", src)?, "identifier")?
        }
        "type_conversion_expression" => {
            of_kind(value.child_by_field_name("operand")?, "nil")?;
            let ty = value.child_by_field_name("type")?;
            let pointer = only(of_kind(ty, "parenthesized_type")?)?;
            of_kind(only(of_kind(pointer, "pointer_type")?)?, "type_identifier")?
        }
        _ => return None,
    };
    text(name, src)
}

/// The plain type name of a composite literal.
fn literal_type(node: Node) -> Option<Node> {
    let ty = of_kind(node, "composite_literal")?.child_by_field_name("type")?;
    of_kind(ty, "type_identifier")
}

/// The operand of a unary expression with operator `op`.
fn operand<'t>(node: Node<'t>, op: &str, src: &str) -> Option<Node<'t>> {
    let node = of_kind(node, "unary_expression")?;
    (text(node.child_by_field_name("operator")?, src)? == op)
        .then(|| node.child_by_field_name("operand"))?
}

fn of_kind<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    (node.kind() == kind).then_some(node)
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
