//! Part of check 5, [`FindingKind::MissingField`]: one side gives a Go method
//! a pointer receiver (`func (c *C) Do()`), the other assigns a value of the
//! type to an interface that lists the method (`var X I = C{}`), or returns
//! one as that interface (`func New() I { return C{} }`). Git merges this
//! cleanly, but only `*C` has the method now, so the result does not compile.
//!
//! # What counts
//!
//! A `var` with an interface's plain name as its type and a literal `C{..}` as
//! its value, at the top level or in a function. Or a `return` of such a
//! literal in a function or method whose only result has an interface's plain
//! name as its type; `C` must then embed nothing.
//!
//! The type, the method and the interface must each be declared exactly once,
//! by the merge's files of one package (a directory and a package name), and
//! every method the interface lists must have been a value method of `C` on the
//! side that adds the assignment or the return.
//!
//! Anything unclear is left out: aliases, generic types, a name that the
//! package also gives to a local type or a type parameter, build constraints
//! (another file may declare the type again), files that can't be read, and a
//! file without a path (its package is unknown). So is a side that changed the
//! receiver and has such an assignment or return itself: it was broken before
//! the merge.
//!
//! Missed on purpose: a `return` in a function literal, from a function with
//! several results, or of a type that embeds another; arguments, plain
//! assignments, a variable as the value (`var X I = c`), other packages
//! (`var X a.I = a.C{}`), and interfaces in files that the merge did not
//! change.
//!
//! # Cost
//!
//! A look at the first line of the methods in changed Go files. Trees are read
//! only when one side gave a value method of base a pointer receiver and the
//! other side changed a file that has the type's name and `var` or `return`;
//! then only those of the files in the type's directory, the merged ones first.

use super::{
    arity::GoModules, go_dir, mentions, node_field, strip_dup_suffix, unwrapped, walk,
    FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::entity::EntityKind;
use crate::Language;
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node;

/// `GOOS` and `GOARCH` values that constrain a file by its name
/// (`x_linux.go`), from Go's `internal/syslist`.
const PLATFORMS: &str = "aix android darwin dragonfly freebsd hurd illumos ios js linux nacl \
    netbsd openbsd plan9 solaris wasip1 windows zos 386 amd64 amd64p32 arm armbe arm64 arm64be \
    loong64 mips mipsle mips64 mips64le mips64p32 mips64p32le ppc ppc64 ppc64le riscv riscv64 \
    s390 s390x sparc sparc64 wasm";

/// The longest value a message shows in full, in bytes.
const MAX_SHOWN: usize = 60;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    _modules: &GoModules,
    out: &mut Vec<Finding>,
) {
    for (dir, methods) in candidates(files) {
        let files: Vec<&FileAnalysis> = go_files(files)
            .filter(|(d, _)| *d == dir)
            .map(|(_, f)| f)
            .collect();
        // A file that can't be read may declare anything.
        if skipped_dir(dir) || !files.iter().all(|f| (0..4).all(|v| f.tree_ok(v))) {
            continue;
        }
        let Some(merged) = collect(&files, MERGED) else {
            continue;
        };
        let assigned = |ty: &str| {
            let mut assigns = merged.values().flat_map(|p| &p.assigns);
            assigns.any(|a| a.ty == ty)
        };
        if !methods.iter().any(|m| assigned(m.ty)) {
            continue;
        }
        let (Some(base), Some(ours), Some(theirs)) = (
            collect(&files, BASE),
            collect(&files, OURS),
            collect(&files, THEIRS),
        ) else {
            continue;
        };
        for (package, merged) in &merged {
            let (Some(base), Some(ours), Some(theirs)) =
                (base.get(package), ours.get(package), theirs.get(package))
            else {
                continue; // The package is not in every version.
            };
            if opaque.iter().any(|t| in_package(t, package)) {
                continue;
            }
            let merge = Merge {
                files: &files,
                pkgs: [base, ours, theirs, merged],
            };
            // One finding for a type and an interface, by the first method.
            let mut reported = BTreeSet::new();
            for m in &methods {
                let ifaces: BTreeSet<&str> = merged
                    .assigns
                    .iter()
                    .filter(|a| a.ty == m.ty)
                    .map(|a| a.iface)
                    .collect();
                for iface in ifaces {
                    if reported.contains(&(m.ty, iface)) {
                        continue;
                    }
                    if let Some(finding) = merge.judge(m, iface) {
                        reported.insert((m.ty, iface));
                        out.push(finding);
                    }
                }
            }
        }
    }
}

/// The Go files with a path, and their directories.
fn go_files<'f, 'a>(
    files: &'f [FileAnalysis<'a>],
) -> impl Iterator<Item = (&'a str, &'f FileAnalysis<'a>)> {
    files
        .iter()
        .filter(|f| f.lang == Language::Go)
        .filter_map(|f| Some((go_dir(f.path?), f)))
}

/// A method that `side` seems to have given a pointer receiver.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Changed<'a> {
    ty: &'a str,
    method: &'a str,
    side: MergeSide,
}

/// By directory, the methods that have a value receiver in base and a pointer
/// receiver on one side, when the other side changed a file that has the
/// type's name and `var` or `return`. Reads no tree.
fn candidates<'a>(files: &'a [FileAnalysis]) -> BTreeMap<&'a str, BTreeSet<Changed<'a>>> {
    let mut found: BTreeMap<&str, BTreeSet<Changed>> = BTreeMap::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (v, user) = (side.version(), side.other().version());
        for (dir, f) in go_files(files).filter(|(_, f)| f.src[v] != f.src[BASE]) {
            for (ty, method) in methods(f, v, true) {
                let used = go_files(files).any(|(d, f)| {
                    let src = f.src[user];
                    d == dir
                        && src != f.src[BASE]
                        && (src.contains("var") || src.contains("return"))
                        && src.contains(ty)
                });
                if used {
                    let changed = Changed { ty, method, side };
                    found.entry(dir).or_default().insert(changed);
                }
            }
        }
    }
    found.retain(|dir, changed| {
        let by_value: BTreeSet<(&str, &str)> = go_files(files)
            .filter(|(d, _)| d == dir)
            .flat_map(|(_, f)| methods(f, BASE, false))
            .collect();
        changed.retain(|c| by_value.contains(&(c.ty, c.method)));
        !changed.is_empty()
    });
    found
}

/// The type and name of version `v`'s methods whose receiver seems to be a
/// pointer, or a value.
fn methods<'f>(
    f: &'f FileAnalysis,
    v: usize,
    pointer: bool,
) -> impl Iterator<Item = (&'f str, &'f str)> {
    let src: &'f str = f.src[v];
    f.entities[v]
        .iter()
        .filter(|e| e.kind == EntityKind::Method)
        .filter(move |e| {
            let text = src.get(e.span.clone());
            text.and_then(pointer_receiver) == Some(pointer)
        })
        .filter_map(|e| strip_dup_suffix(&e.name).split_once('.'))
}

/// Whether the receiver of the method with this text (and maybe a comment
/// before it) is a pointer; `None` if that is unclear.
fn pointer_receiver(text: &str) -> Option<bool> {
    let mut start = 0;
    let rest = text.split_inclusive('\n').find_map(|line| {
        let rest = text.get(start..)?.trim_start_matches([' ', '\t']);
        start += line.len();
        rest.strip_prefix("func")
    })?;
    let receiver = rest.trim_start().strip_prefix('(')?;
    Some(receiver.get(..receiver.find(')')?)?.contains('*'))
}

/// One package in the four versions.
struct Merge<'m, 'a> {
    files: &'m [&'m FileAnalysis<'a>],
    pkgs: [&'m Pkg<'a>; 4],
}

impl Merge<'_, '_> {
    /// The finding for the assignment of a `changed.ty` literal to `iface`, or
    /// its return as `iface`, if the merge broke it.
    fn judge(&self, changed: &Changed, iface: &str) -> Option<Finding> {
        let &Changed { ty, method, side } = changed;
        let [base, _, _, merged] = self.pkgs;
        let changer = self.pkgs[side.version()];
        let user = self.pkgs[side.other().version()];
        // The files whose declarations the finding relies on.
        let mut relied = Vec::new();
        let mut embedding = false;
        for (v, pkg) in self.pkgs.iter().enumerate() {
            let (file, def) = pkg.only_type(ty)?;
            let (method_file, pointer) = pkg.only_method(ty, method)?;
            let Def::Plain { embeds } = def else {
                return None;
            };
            embedding |= embeds;
            if pointer != (v == side.version() || v == MERGED)
                || pkg.rebound.contains(ty)
                || pkg.rebound.contains(iface)
            {
                return None;
            }
            relied.extend([file, method_file]);
        }
        for pkg in [user, merged] {
            let (file, Def::Interface(listed)) = pkg.only_type(iface)? else {
                return None;
            };
            if !listed.contains(method) {
                return None;
            }
            relied.push(file);
        }
        // Otherwise the assignment may not have compiled before the merge.
        let (_, Def::Interface(listed)) = user.only_type(iface)? else {
            return None;
        };
        let by_value = |m: &&str| matches!(user.only_method(ty, m), Some((_, false)));
        if !listed.iter().all(by_value) {
            return None;
        }
        let of = |a: &&Assign| a.ty == ty && a.iface == iface;
        if changer.assigns.iter().any(|a| of(&a)) {
            return None;
        }
        let in_file = |p: &Pkg, file: usize| {
            let same = p.assigns.iter().filter(of);
            same.filter(|a| a.file == file).count()
        };
        let same = |p: &Pkg, a: &Assign| p.assigns.iter().filter(|b| *b == a).count();
        let added = merged.assigns.iter().filter(of).find(|a| {
            !(a.returned && embedding)
                && in_file(user, a.file) > in_file(base, a.file)
                && same(user, a) > same(base, a)
                && self.files.get(a.file).is_some_and(|f| !constrained(f))
        })?;
        if relied
            .iter()
            .any(|&i| self.files.get(i).map_or(true, |f| constrained(f)))
        {
            return None;
        }
        let value = match added.value.len() > MAX_SHOWN || added.value.contains('\n') {
            true => format!("{ty}{{...}}"),
            false => added.value.to_string(),
        };
        let name = added.name;
        let added_as = match added.returned {
            true => format!("made `{name}` return `{value}` as `{iface}`"),
            false => format!("added `var {name} {iface} = {value}`"),
        };
        Some(Finding {
            path: self.files.get(added.file)?.path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: format!("{ty}.{method}"),
            side: Some(side),
            message: format!(
                "{} gave `{ty}.{method}` a pointer receiver, so `{ty}{{}}` no longer implements \
                 `{iface}`, but {} {added_as}",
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

// -------------------------------------------------------------- Packages

/// What a type declaration says the type is.
enum Def<'a> {
    /// The methods it lists itself, without those of embedded interfaces.
    Interface(BTreeSet<&'a str>),
    /// A type literal that can have methods, and whether it is a struct that
    /// embeds another type.
    Plain { embeds: bool },
    /// An alias, a generic type, or a type named after another.
    Unknown,
}

/// A variable declared with a type's plain name and a literal of another:
/// `var name iface = ty{..}`. Or, if `returned`, a literal that the function or
/// method `name` returns as its only result, of type `iface`.
#[derive(PartialEq, Eq)]
struct Assign<'a> {
    file: usize,
    ty: &'a str,
    iface: &'a str,
    name: &'a str,
    value: &'a str,
    returned: bool,
}

/// What one version of the merge's files says in one package. Files are
/// indices.
#[derive(Default)]
struct Pkg<'a> {
    /// The types declared at the top level.
    types: BTreeMap<&'a str, Vec<(usize, Def<'a>)>>,
    /// (type, method) -> the files that declare it, and whether the receiver
    /// is a pointer.
    methods: BTreeMap<(&'a str, &'a str), Vec<(usize, bool)>>,
    assigns: Vec<Assign<'a>>,
    /// The names of local types and type parameters.
    rebound: BTreeSet<&'a str>,
}

impl<'a> Pkg<'a> {
    /// The only declaration of the type `name`: its file and what it is.
    fn only_type(&self, name: &str) -> Option<(usize, &Def<'a>)> {
        match self.types.get(name)?.as_slice() {
            [(file, def)] => Some((*file, def)),
            _ => None,
        }
    }

    /// The only declaration of a method: its file, and whether the receiver is
    /// a pointer.
    fn only_method(&self, ty: &str, name: &str) -> Option<(usize, bool)> {
        match self.methods.get(&(ty, name))?.as_slice() {
            [only] => Some(*only),
            _ => None,
        }
    }

    /// Add what `node` of file `file` declares.
    fn add(&mut self, node: Node, src: &'a str, file: usize) {
        match node.kind() {
            "type_spec" | "type_alias" => {
                let Some(name) = node_field(node, "name", src) else {
                    return;
                };
                let outer = node.parent().and_then(|n| n.parent());
                if outer.is_some_and(|n| n.kind() == "source_file") {
                    let defs = self.types.entry(name).or_default();
                    defs.push((file, def(node, src)));
                } else {
                    self.rebound.insert(name);
                }
            }
            "type_parameter_declaration" => {
                let mut c = node.walk();
                let names = node.children_by_field_name("name", &mut c);
                self.rebound.extend(names.filter_map(|n| text(n, src)));
            }
            "method_declaration" => {
                if let Some((ty, method, pointer)) = method(node, src) {
                    let at = self.methods.entry((ty, method)).or_default();
                    at.push((file, pointer));
                } else if let Some(receiver) = node.child_by_field_name("receiver") {
                    // The arguments of `func (b *Box[T])` are type parameters.
                    let mut todo = vec![receiver];
                    while let Some(n) = todo.pop() {
                        if n.kind() == "type_identifier" {
                            self.rebound.extend(text(n, src));
                        }
                        todo.extend(children(n));
                    }
                }
            }
            "var_spec" => {
                self.add_assigns(node, src, file);
            }
            "return_statement" => {
                self.add_return(node, src, file);
            }
            _ => {}
        }
    }

    /// Add the variables of a `var_spec` that get a literal; `None` if it has
    /// no plain type name or no value for each name.
    fn add_assigns(&mut self, spec: Node, src: &'a str, file: usize) -> Option<()> {
        let iface = spec.child_by_field_name("type")?;
        if iface.kind() != "type_identifier" {
            return None;
        }
        let iface = text(iface, src)?;
        let mut c = spec.walk();
        let names: Vec<Node> = spec.children_by_field_name("name", &mut c).collect();
        let names: Vec<Node> = names.into_iter().filter(|n| n.is_named()).collect();
        let values = children(spec.child_by_field_name("value")?);
        if names.len() != values.len() {
            return None;
        }
        for (name, value) in names.into_iter().zip(values) {
            let value = unwrapped(value);
            let Some(ty) = value.child_by_field_name("type") else {
                continue;
            };
            if value.kind() == "composite_literal" && ty.kind() == "type_identifier" {
                self.assigns.push(Assign {
                    file,
                    ty: text(ty, src)?,
                    iface,
                    name: text(name, src)?,
                    value: text(value, src)?,
                    returned: false,
                });
            }
        }
        Some(())
    }

    /// Add a `return` of one literal; `None` for any other value, in a function
    /// literal, or if the function's result is not one plain type name.
    fn add_return(&mut self, stmt: Node, src: &'a str, file: usize) -> Option<()> {
        let list = only(stmt)?;
        if list.kind() != "expression_list" {
            return None;
        }
        let value = unwrapped(only(list)?);
        if value.kind() != "composite_literal" {
            return None;
        }
        let ty = value.child_by_field_name("type")?;
        if ty.kind() != "type_identifier" {
            return None;
        }
        let mut func = stmt.parent()?;
        while !matches!(func.kind(), "function_declaration" | "method_declaration") {
            if func.kind() == "func_literal" {
                return None;
            }
            func = func.parent()?;
        }
        let mut iface = func.child_by_field_name("result")?;
        if iface.kind() == "parameter_list" {
            let param = only(iface)?;
            let mut c = param.walk();
            if param.kind() != "parameter_declaration"
                || param.children_by_field_name("name", &mut c).count() > 1
            {
                return None;
            }
            iface = param.child_by_field_name("type")?;
        }
        if iface.kind() != "type_identifier" {
            return None;
        }
        self.assigns.push(Assign {
            file,
            ty: text(ty, src)?,
            iface: text(iface, src)?,
            name: node_field(func, "name", src)?,
            value: text(value, src)?,
            returned: true,
        });
        Some(())
    }
}

/// The packages of one directory in version `v`, by name; `None` if a file
/// can't be read.
fn collect<'a>(files: &[&FileAnalysis<'a>], v: usize) -> Option<BTreeMap<&'a str, Pkg<'a>>> {
    let mut pkgs = BTreeMap::new();
    for (i, f) in files.iter().enumerate() {
        let tree = f.tree(v)?;
        let src = f.src[v];
        let Some(name) = children(tree.root_node())
            .into_iter()
            .find(|n| n.kind() == "package_clause")
            .and_then(|n| text(only(n)?, src))
        else {
            continue; // No such file in this version.
        };
        let pkg: &mut Pkg = pkgs.entry(name).or_default();
        walk(&tree, |node| pkg.add(node, src, i));
    }
    Some(pkgs)
}

/// What a `type_spec` or a `type_alias` declares.
fn def<'a>(spec: Node, src: &'a str) -> Def<'a> {
    if spec.kind() != "type_spec" || spec.child_by_field_name("type_parameters").is_some() {
        return Def::Unknown;
    }
    let Some(ty) = spec.child_by_field_name("type") else {
        return Def::Unknown;
    };
    match ty.kind() {
        "interface_type" => Def::Interface(
            children(ty)
                .into_iter()
                .filter(|n| n.kind() == "method_elem")
                .filter_map(|n| node_field(n, "name", src))
                .collect(),
        ),
        "struct_type" => Def::Plain {
            embeds: children(ty).into_iter().flat_map(children).any(|f| {
                f.kind() == "field_declaration" && f.child_by_field_name("name").is_none()
            }),
        },
        "map_type" | "slice_type" | "array_type" | "function_type" | "channel_type" => {
            Def::Plain { embeds: false }
        }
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

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    #[test]
    fn a_pointer_receiver_is_seen_in_the_text() {
        for (text, want) in [
            ("func (c *C) Do() {}", Some(true)),
            ("func (*C) Do() {}", Some(true)),
            ("func (c C) Do(p *int) {}", Some(false)),
            ("// Do does (*C) things.\nfunc (c C) Do() {}", Some(false)),
            ("func (\n\tc *C,\n) Do() {}", Some(true)),
            ("func(c *C) Do() {}", Some(true)),
            ("func (c", None),
            ("func", None),
            ("é\n", None),
            ("", None),
        ] {
            assert_eq!(pointer_receiver(text), want, "{text:?}");
        }
    }

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[[&str; 4]]) -> (usize, bool) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .zip(["a/a.go", "a/b.go"])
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
        let peak = reparsed::peak_of(|| run(&files, &[], &Default::default(), &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_a_receiver_became_a_pointer() {
        const VALUE: &str = "package a\n\ntype I interface{ Do() }\n\ntype C struct{ n int }\n\n\
                             func (c C) Do() {}\n";
        const USE: &str = "package a\n\nvar X I = C{}\n";
        let pointer = VALUE.replace("(c C)", "(c *C)");
        let edited = VALUE.replace("Do() {}", "Do() { _ = c.n }");
        let more = format!("{VALUE}\nfunc (c *C) More() {{}}\n");
        let used = ["", "", USE, USE];
        let changed = [VALUE, &pointer, VALUE, &pointer];
        let returned = "package a\n\nfunc New() I { return C{} }\n";
        let returns = ["", "", returned, returned];
        let neither = "package a\n\nfunc f() { _ = C{} }\n";
        assert_eq!(cost(&[changed, used]), (1, true));
        assert_eq!(cost(&[changed, returns]), (1, true));
        for (name, files) in [
            ("an edited body", [[VALUE, &edited, VALUE, &edited], used]),
            (
                "an edited body and a return",
                [[VALUE, &edited, VALUE, &edited], returns],
            ),
            ("a new pointer method", [[VALUE, &more, VALUE, &more], used]),
            (
                "no `var` or `return` added",
                [changed, ["", "", neither, neither]],
            ),
            ("a use on the same side", [changed, ["", USE, "", USE]]),
            (
                "a return on the same side",
                [changed, ["", returned, "", returned]],
            ),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }
}
