//! Go names used through a package that no longer declares them: one side
//! moved a package-level name to another package, while the other side added
//! a use of it through the old one (`rulestore.GroupDelta`). The edits are in
//! different files, so the merge is clean, and the result doesn't compile. It
//! is reported as a [`FindingKind::BrokenReference`]
//! ([`super::broken_references`] can't see it: the merge still defines the
//! name).
//!
//! # What counts
//!
//! A name moved when the package declared it in base and on the other side,
//! no file of the package declares it on the moving side or in the merge, and
//! another directory gained it on the moving side and has it in the merge. An
//! alias left behind (`type T = models.T`) is a declaration, so it counts as
//! not moved.
//!
//! A use is a `pkg.Name` in a file that imports exactly the package's import
//! path, which the nearest `go.mod` decides, where `pkg` is not shadowed by a
//! local. It must be in the merge and on the other side, and the other side
//! must have more of them in the file than base: a base use that a resolution
//! kept was not added.
//!
//! Anything uncertain reports nothing:
//!
//! - no `go.mod` is known, or the use is in another module, which may require
//!   another version of the package;
//! - a file that declares the name in the package, or the file of the use, is
//!   left out of some builds (build constraint, `x_linux.go`, cgo's
//!   `import "C"`), or is in a `testdata` or `vendor` directory or one whose
//!   name starts with `_` or `.`, which the `go` command ignores;
//! - the moving side still uses the name, bare in the package or through it
//!   elsewhere: a file the merge doesn't show declares it;
//! - a file that could not be read mentions the name;
//! - the files of the package disagree on its name.
//!
//! # Known limits
//!
//! [`super::check_merge`] sees only the files of the merge, so it can't tell
//! that an unchanged nested `go.mod` puts a use in another module.
//! [`super::check_merge_in`], which the CLI uses, reads it from the repository.
//!
//! A struct key in the old package (`T{GroupDelta: x}`) counts as a bare use of
//! the name, so the move is not reported: the grammar can't tell a field's key
//! from a constant's.
//!
//! # Cost
//!
//! Only the top-level declarations of the files a side changed are read,
//! unless a name went from one directory to another.

use super::{
    arity::GoModules, go_dir, mentions, node_field, walk, FileAnalysis, Finding, FindingKind,
    GoUses, MergeSide, BASE, MERGED,
};
use crate::Language;
use std::cell::OnceCell;
use std::collections::BTreeSet;
use tree_sitter::Tree;

/// The `GOOS` and `GOARCH` values a file name can end in.
const PLATFORMS: &str = "aix android darwin dragonfly freebsd hurd illumos ios js linux nacl \
    netbsd openbsd plan9 solaris wasip1 windows zos 386 amd64 amd64p32 arm armbe arm64 arm64be \
    loong64 mips mipsle mips64 mips64le mips64p32 mips64p32le ppc ppc64 ppc64le riscv riscv64 \
    s390 s390x sparc sparc64 wasm";

/// A Go file of the merge.
struct GoFile<'f, 'a> {
    file: &'f FileAnalysis<'a>,
    path: &'a str,
    dir: &'a str,
    /// A `_test.go` file: no other package sees its declarations.
    test: bool,
}

/// What one version of a file declares at package level.
struct Decls<'a> {
    /// The name in its `package` clause; `None` for an absent file.
    package: Option<&'a str>,
    names: BTreeSet<&'a str>,
}

/// The declarations of one file's four versions, `None` for an unreadable one.
type Versions<'a> = [Option<Decls<'a>>; 4];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    modules: &GoModules,
    out: &mut Vec<Finding>,
) {
    let files: Vec<GoFile> = files
        .iter()
        .filter(|f| f.lang == Language::Go)
        .filter_map(|file| {
            let path = file.path?;
            Some(GoFile {
                file,
                path,
                dir: go_dir(path),
                test: path.ends_with("_test.go"),
            })
        })
        .collect();
    if files.len() < 2 || modules[MERGED].is_empty() {
        return;
    }
    let all: OnceCell<Vec<Versions>> = OnceCell::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        for (dir, name) in left_a_directory(&files, side.version()) {
            if opaque.iter().any(|text| mentions(text, name)) {
                continue;
            }
            let decls = all.get_or_init(|| {
                let each = files.iter();
                each.map(|g| [0, 1, 2, 3].map(|v| decls(g.file, v)))
                    .collect()
            });
            let merge = Merge {
                files: &files,
                decls,
                modules,
            };
            // `None` means something is unknown: report nothing.
            let _ = merge.moved(side, dir, name, out);
        }
    }
}

/// The exported names version `x` no longer declares in a directory (first)
/// and newly declares in another one, as far as the files it changed tell.
fn left_a_directory<'a>(files: &[GoFile<'_, 'a>], x: usize) -> BTreeSet<(&'a str, &'a str)> {
    let mut lost = BTreeSet::new();
    let mut gained = BTreeSet::new();
    for g in files {
        if g.test || g.file.src[BASE] == g.file.src[x] {
            continue;
        }
        let (Some(before), Some(after)) = (decls(g.file, BASE), decls(g.file, x)) else {
            continue;
        };
        lost.extend(before.names.difference(&after.names).map(|n| (g.dir, *n)));
        gained.extend(after.names.difference(&before.names).map(|n| (g.dir, *n)));
    }
    lost.retain(|&(dir, name)| {
        name.starts_with(char::is_uppercase)
            && !gained.contains(&(dir, name))
            && gained.iter().any(|&(_, n)| n == name)
    });
    lost
}

struct Merge<'m, 'f, 'a> {
    files: &'m [GoFile<'f, 'a>],
    /// Of each of `files`.
    decls: &'m [Versions<'a>],
    modules: &'m GoModules<'m>,
}

impl<'a> Merge<'_, '_, 'a> {
    /// Report the uses of `name` through the package in `dir`, which `side`
    /// moved it out of. `None` if it may still be there.
    fn moved(
        &self,
        side: MergeSide,
        dir: &'a str,
        name: &'a str,
        out: &mut Vec<Finding>,
    ) -> Option<()> {
        let (x, y) = (side.version(), side.other().version());
        let unreadable = self.each().any(|(g, versions)| {
            let mut texts = versions.iter().zip(g.file.src);
            texts.any(|(decls, src)| decls.is_none() && src.contains(name))
        });
        let declared = |v: usize| self.declaring(v, name).any(|g| g.dir == dir && !g.test);
        let left = |v: usize| self.declaring(v, name).any(|g| g.dir == dir);
        if unreadable || !declared(BASE) || !declared(y) || left(x) || left(MERGED) {
            return None;
        }
        let in_some_builds = [BASE, y]
            .into_iter()
            .flat_map(|v| self.declaring(v, name))
            .any(|g| g.dir == dir && constrained(g));
        let has_new_home = self.declaring(x, name).any(|new| {
            !new.test
                && !constrained(new)
                && self
                    .declaring(MERGED, name)
                    .any(|g| g.dir == new.dir && !g.test)
                && !self.declaring(BASE, name).any(|g| g.dir == new.dir)
        });
        if in_some_builds || !has_new_home {
            return None;
        }
        let package = self.package(dir)?;
        let import = |v: usize| import_path(dir, &self.modules[v]);
        let (before, moved_from) = (import(BASE)?, import(x)?);
        let (used, merged) = (import(y)?, import(MERGED)?);
        for g in self.files {
            if (g.dir == dir && bare_use(g.file, x, name)?)
                || !uses(g.file, x, name, &moved_from.1, package)?.is_empty()
            {
                return None;
            }
        }
        for g in self.files.iter().filter(|g| !constrained(g)) {
            let same_module = |v: usize, module: &str| {
                import_path(g.dir, &self.modules[v]).is_some_and(|(at, _)| at == module)
            };
            if !same_module(y, used.0) || !same_module(MERGED, merged.0) {
                continue;
            }
            let Some(kept) = uses(g.file, MERGED, name, &merged.1, package) else {
                continue;
            };
            if kept.is_empty() {
                continue;
            }
            let (Some(old), Some(new)) = (
                uses(g.file, BASE, name, &before.1, package),
                uses(g.file, y, name, &used.1, package),
            ) else {
                continue;
            };
            if new.len() <= old.len() {
                continue;
            }
            let Some(local) = kept.iter().find(|local| new.contains(local)) else {
                continue;
            };
            let reported = out.iter().any(|f| {
                f.kind == FindingKind::BrokenReference
                    && f.path.as_deref() == Some(g.path)
                    && f.symbol == name
            });
            if reported {
                continue;
            }
            out.push(Finding {
                path: Some(g.path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: name.to_string(),
                side: Some(side),
                message: format!(
                    "{} moved `{name}` out of package `{package}`, but {} added a use of \
                     `{local}.{name}`",
                    side.name(),
                    side.other().name(),
                ),
            });
        }
        Some(())
    }

    fn each(&self) -> impl Iterator<Item = (&GoFile<'_, 'a>, &Versions<'a>)> {
        self.files.iter().zip(self.decls)
    }

    /// The files whose version `v` declares `name`.
    fn declaring<'s>(
        &'s self,
        v: usize,
        name: &'s str,
    ) -> impl Iterator<Item = &'s GoFile<'s, 'a>> + 's {
        self.each()
            .filter(move |(_, d)| d[v].as_ref().is_some_and(|d| d.names.contains(name)))
            .map(|(g, _)| g)
    }

    /// The name of the package in `dir`, if every version of its files agrees.
    fn package(&self, dir: &str) -> Option<&'a str> {
        let mut names = self
            .each()
            .filter(|(g, _)| g.dir == dir && !g.test)
            .flat_map(|(_, versions)| versions.iter().flatten())
            .filter_map(|d| d.package);
        let first = names.next()?;
        names.all(|n| n == first).then_some(first)
    }
}

/// The package-level declarations of version `v`, methods left out; `None`
/// if it can't be read with certainty.
fn decls<'a>(f: &FileAnalysis<'a>, v: usize) -> Option<Decls<'a>> {
    if !f.tree_ok(v) {
        return None;
    }
    let tree = f.tree(v)?;
    let src = f.src[v];
    let mut out = Decls {
        package: None,
        names: BTreeSet::new(),
    };
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        let mut c = node.walk();
        match node.kind() {
            "source_file" | "type_declaration" | "const_declaration" | "var_declaration"
            | "var_spec_list" => stack.extend(node.named_children(&mut c)),
            "package_clause" => {
                let name = node
                    .named_children(&mut c)
                    .find(|n| n.kind() == "package_identifier")?;
                out.package = Some(src.get(name.byte_range())?);
            }
            "function_declaration" | "type_spec" | "type_alias" | "const_spec" | "var_spec" => {
                for name in node.children_by_field_name("name", &mut c) {
                    out.names.insert(src.get(name.byte_range())?);
                }
            }
            _ => {}
        }
    }
    Some(out)
}

/// Whether some builds leave the file out, in any version (by a build
/// constraint, by its name, or for using cgo, which can be off), or the `go`
/// command ignores its directory.
fn constrained(g: &GoFile) -> bool {
    let name = g.path.rsplit_once('/').map_or(g.path, |(_, n)| n);
    let stem = name.strip_suffix(".go").unwrap_or(name);
    let stem = stem.strip_suffix("_test").unwrap_or(stem);
    name.starts_with(['_', '.'])
        || g.dir
            .split('/')
            .any(|d| matches!(d, "testdata" | "vendor") || d.starts_with(['_', '.']))
        || stem
            .rsplit_once('_')
            .is_some_and(|(_, last)| PLATFORMS.split(' ').any(|p| p == last))
        || g.file.src.iter().flat_map(|s| s.lines()).any(|line| {
            let line = line.trim();
            imports_c(line)
                || line.strip_prefix("//").is_some_and(|rest| {
                    rest.starts_with("go:build") || rest.trim_start().starts_with("+build")
                })
        })
}

/// Whether a trimmed line imports cgo's `"C"`, alone or in a grouped import.
fn imports_c(line: &str) -> bool {
    let spec = line.strip_prefix("import").unwrap_or(line);
    let spec = spec.trim_start_matches([' ', '\t', '(']);
    spec.strip_prefix("\"C\"").is_some_and(|rest| {
        let rest = rest.trim_start();
        rest.is_empty() || ["//", "/*", ")", ";"].iter().any(|p| rest.starts_with(p))
    })
}

/// The directory of the module that holds `dir`, the innermost of `modules`
/// (directory, module path), and the import path of the package in `dir`.
fn import_path<'m>(dir: &str, modules: &[(&'m str, &'m str)]) -> Option<(&'m str, String)> {
    let below = |at: &str| match at {
        "" => Some(dir),
        _ if dir == at => Some(""),
        _ => dir.strip_prefix(at)?.strip_prefix('/'),
    };
    let (at, module, rest) = modules
        .iter()
        .filter_map(|&(at, module)| Some((at, module, below(at)?)))
        .max_by_key(|(at, ..)| at.len())?;
    let path = match rest {
        "" => module.to_string(),
        _ => format!("{module}/{rest}"),
    };
    Some((at, path))
}

/// Whether version `v` uses `name` other than through a package or a value.
fn bare_use(f: &FileAnalysis, v: usize, name: &str) -> Option<bool> {
    let src = f.src[v];
    if !src.contains(name) {
        return Some(false);
    }
    let mut found = false;
    walk(&*f.tree(v)?, |node| {
        found |= matches!(node.kind(), "identifier" | "type_identifier")
            && src.get(node.byte_range()) == Some(name)
            && node.parent().map_or(true, |p| p.kind() != "qualified_type");
    });
    Some(found)
}

/// The local names through which version `v` uses `name` of the package
/// `package`, imported from exactly `path`, one per use. `None` without a tree.
fn uses<'a>(
    f: &FileAnalysis<'a>,
    v: usize,
    name: &str,
    path: &str,
    package: &'a str,
) -> Option<Vec<&'a str>> {
    let src = f.src[v];
    if !src.contains(name) || !src.contains(path) {
        return Some(Vec::new());
    }
    let tree = f.tree(v)?;
    let (locals, mut found) = qualified(&tree, src, name, path, package);
    found.retain(|(_, local)| locals.contains(local));
    if found.is_empty() {
        return Some(Vec::new());
    }
    // A local variable or parameter with the package's name hides it.
    let scan = GoUses::new(&tree, src, name);
    let hidden = |at: usize, local: &str| {
        let bindings = scan.bindings.get(local);
        bindings.is_some_and(|all| all.iter().any(|b| b.range.contains(&at)))
    };
    found.retain(|&(at, local)| !hidden(at, local));
    Some(found.into_iter().map(|(_, local)| local).collect())
}

/// The names the file imports `path` as, and every `x.name` in it: its offset
/// and `x`, in order.
fn qualified<'a>(
    tree: &Tree,
    src: &'a str,
    name: &str,
    path: &str,
    package: &'a str,
) -> (Vec<&'a str>, Vec<(usize, &'a str)>) {
    let mut locals = Vec::new();
    let mut found = Vec::new();
    walk(tree, |node| match node.kind() {
        "import_spec" => {
            let imported = node_field(node, "path", src);
            if imported.map(|p| p.trim_matches(['"', '`'])) == Some(path) {
                let local = node_field(node, "name", src).unwrap_or(package);
                if !matches!(local, "." | "_") {
                    locals.push(local);
                }
            }
        }
        "qualified_type" if node_field(node, "name", src) == Some(name) => {
            found.extend(node_field(node, "package", src).map(|p| (node.start_byte(), p)));
        }
        "selector_expression" if node_field(node, "field", src) == Some(name) => {
            let operand = node
                .child_by_field_name("operand")
                .filter(|o| o.kind() == "identifier");
            let text = operand.and_then(|o| src.get(o.byte_range()));
            found.extend(text.map(|x| (node.start_byte(), x)));
        }
        _ => {}
    });
    (locals, found)
}
