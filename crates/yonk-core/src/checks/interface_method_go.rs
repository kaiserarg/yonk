//! Part of check 5, [`FindingKind::MissingField`]: one side turns a Go type
//! into an interface (often moving its methods to a new struct), the other
//! adds a method to the type as it was. Git merges this cleanly, but Go allows
//! no methods on an interface type, so the result does not compile.
//!
//! # What counts
//!
//! The type must be declared exactly once in every version of the merge's
//! files of one package (a directory and a package name): written out as a
//! struct, map, slice, array, function or channel in base and on the side that
//! adds the method, and as an interface on the other side and in the merge.
//! The method's receiver must be exactly that type or a pointer to it.
//!
//! Anything unclear is left out: aliases, types named after other types, type
//! parameters, build constraints (another file may declare the type again), a
//! side that already had a method on its own interface, files that can't be
//! read, and a file without a path (its package is unknown).
//!
//! # Cost
//!
//! The top-level declarations of the merged files, when their text has the
//! word `interface`; those of the other versions only when a merged file
//! declares a method on an interface.

use super::{mentions, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
use crate::Language;
use std::collections::BTreeMap;
use tree_sitter::Node;

/// `GOOS` and `GOARCH` values that constrain a file by its name
/// (`x_linux.go`), from Go's `internal/syslist`.
const PLATFORMS: &str = "aix android darwin dragonfly freebsd hurd illumos ios js linux nacl \
    netbsd openbsd plan9 solaris wasip1 windows zos 386 amd64 amd64p32 arm armbe arm64 arm64be \
    loong64 mips mipsle mips64 mips64le mips64p32 mips64p32le ppc ppc64 ppc64le riscv riscv64 \
    s390 s390x sparc sparc64 wasm";

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = files
        .iter()
        .filter(|f| f.lang == Language::Go && f.path.is_some())
        .collect();
    if !files.iter().any(|f| f.src[MERGED].contains("interface")) {
        return;
    }
    // A file that can't be read may declare anything.
    if !files.iter().all(|f| (0..4).all(|v| f.tree_ok(v))) {
        return;
    }
    let Some(merged) = collect(&files, MERGED) else {
        return;
    };
    if merged.values().all(|p| p.candidates().next().is_none()) {
        return;
    }
    let (Some(base), Some(ours), Some(theirs)) = (
        collect(&files, BASE),
        collect(&files, OURS),
        collect(&files, THEIRS),
    ) else {
        return;
    };
    for (key, merged) in &merged {
        let (Some(base), Some(ours), Some(theirs)) =
            (base.get(key), ours.get(key), theirs.get(key))
        else {
            continue; // The package is not in every version.
        };
        if opaque.iter().any(|t| in_package(t, key.1)) {
            continue;
        }
        let merge = Merge {
            files: &files,
            pkgs: [base, ours, theirs, merged],
        };
        for (ty, method) in merged.candidates() {
            out.extend(merge.judge(ty, method));
        }
    }
}

/// One package in the four versions.
struct Merge<'m, 'a> {
    files: &'m [&'m FileAnalysis<'a>],
    pkgs: [&'m Pkg<'a>; 4],
}

impl Merge<'_, '_> {
    /// The finding for `method`, which the merge declares on the interface
    /// `ty`, if the merge broke it.
    fn judge(&self, ty: &str, method: &str) -> Option<Finding> {
        let [base, ours, theirs, merged] = self.pkgs;
        let side = match (ours.only_type(ty)?.1, theirs.only_type(ty)?.1) {
            (Def::Interface, Def::Concrete) => MergeSide::Ours,
            (Def::Concrete, Def::Interface) => MergeSide::Theirs,
            _ => return None,
        };
        let converter = self.pkgs[side.version()];
        let adder = self.pkgs[side.other().version()];
        let declared_on = |p: &Pkg| p.methods.keys().any(|&(t, _)| t == ty);
        if base.only_type(ty)?.1 != Def::Concrete
            || base.methods.contains_key(&(ty, method))
            || declared_on(converter)
        {
            return None;
        }
        let added = adder.methods.get(&(ty, method))?;
        let kept = merged.methods.get(&(ty, method))?;
        let types = self.pkgs.iter().filter_map(|p| p.only_type(ty));
        if types
            .map(|(file, _)| file)
            .chain(added.iter().chain(kept).map(|&(file, _)| file))
            .any(|i| self.files.get(i).map_or(true, |f| constrained(f)))
        {
            return None;
        }
        let &(file, pointer) = kept.first()?;
        let shown = match pointer {
            true => format!("(*{ty}).{method}"),
            false => format!("{ty}.{method}"),
        };
        Some(Finding {
            path: self.files.get(file)?.path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: format!("{ty}.{method}"),
            side: Some(side),
            message: format!(
                "{} made `{ty}` an interface, but {} added the method `{shown}`; \
                 Go allows no methods on an interface type",
                side.name(),
                side.other().name(),
            ),
        })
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

// -------------------------------------------------------------- Packages

/// What a type declaration says the type is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Def {
    Interface,
    /// A type literal that can have methods.
    Concrete,
    /// An alias, a generic type, or a type named after another.
    Unknown,
}

/// What one version of the merge's files declares at the top level of one
/// package. Files are indices.
#[derive(Default)]
struct Pkg<'a> {
    types: BTreeMap<&'a str, Vec<(usize, Def)>>,
    /// (type, method) -> the files that declare it, and whether the receiver
    /// is a pointer.
    methods: BTreeMap<(&'a str, &'a str), Vec<(usize, bool)>>,
}

/// The packages of one version, by directory and name.
type Pkgs<'a> = BTreeMap<(&'a str, &'a str), Pkg<'a>>;

impl<'a> Pkg<'a> {
    /// The only declaration of `name`: its file and what it is.
    fn only_type(&self, name: &str) -> Option<(usize, Def)> {
        match self.types.get(name)?.as_slice() {
            [only] => Some(*only),
            _ => None,
        }
    }

    /// The methods declared on an interface, with their type.
    fn candidates(&self) -> impl Iterator<Item = (&'a str, &'a str)> + '_ {
        self.methods
            .keys()
            .copied()
            .filter(|(ty, _)| matches!(self.only_type(ty), Some((_, Def::Interface))))
    }
}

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
        for decl in decls {
            match decl.kind() {
                "type_declaration" => {
                    for spec in children(decl) {
                        if let Some(name) =
                            spec.child_by_field_name("name").and_then(|n| text(n, src))
                        {
                            pkg.types.entry(name).or_default().push((i, def(spec)));
                        }
                    }
                }
                "method_declaration" => {
                    if let Some((ty, method, pointer)) = method(decl, src) {
                        let at = pkg.methods.entry((ty, method)).or_default();
                        at.push((i, pointer));
                    }
                }
                _ => {}
            }
        }
    }
    Some(pkgs)
}

/// What a `type_spec` or a `type_alias` declares.
fn def(spec: Node) -> Def {
    if spec.kind() != "type_spec" || spec.child_by_field_name("type_parameters").is_some() {
        return Def::Unknown;
    }
    match spec.child_by_field_name("type").map(|t| t.kind()) {
        Some("interface_type") => Def::Interface,
        Some(
            "struct_type" | "map_type" | "slice_type" | "array_type" | "function_type"
            | "channel_type",
        ) => Def::Concrete,
        _ => Def::Unknown,
    }
}

/// The receiver's type, the name, and whether the receiver is a pointer;
/// `None` for a receiver that is not a plain type name.
fn method<'a>(decl: Node, src: &'a str) -> Option<(&'a str, &'a str, bool)> {
    let name = text(decl.child_by_field_name("name")?, src)?;
    let param = only(decl.child_by_field_name("receiver")?)?;
    if param.kind() != "parameter_declaration" {
        return None;
    }
    let mut ty = param.child_by_field_name("type")?;
    let mut pointer = false;
    loop {
        match ty.kind() {
            "type_identifier" => return Some((text(ty, src)?, name, pointer)),
            "parenthesized_type" => {}
            "pointer_type" if !pointer => pointer = true,
            _ => return None,
        }
        ty = only(ty)?;
    }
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
