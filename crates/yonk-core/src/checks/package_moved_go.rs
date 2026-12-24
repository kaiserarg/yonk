//! A new Go import of a package directory the other side moved or deleted
//! (bead yonk-geqe0).
//!
//! One side moves `old/` to `nw/`; the other adds a file that imports
//! `m/old`. The edits are in different files, so the merge is clean, and
//! `go build` stops with "package m/old is not in std" or "no required module
//! provides package". It is reported as a [`FindingKind::BrokenReference`] to
//! the import path, blaming the side that moved the package. One finding for
//! the import replaces what other checks say of each name it was used for.
//!
//! # What counts
//!
//! The moving side and the merge have no Go file left in a directory that had
//! one in base and on the other side, as far as the merge shows. A Go file of
//! the same module imports exactly that package, more often on the other side
//! than in base and in the merge than on the moving side, and every `old.Name`
//! in it is a name the deleted files declared.
//!
//! [`RepoFiles`] can't list a directory, so an unchanged Go file may be left in
//! this one unseen. The last condition makes the finding hold even then: the
//! names used are gone, as no other file of the package could declare them too.
//! But the package may not be, so the message says which names were moved or
//! deleted, never that the package was. `doc.go` and `<package>.go`, the
//! likeliest files to be left, are asked for by name, and either one keeps this
//! check quiet.
//!
//! Anything uncertain reports nothing:
//!
//! - no `go.mod` is known, the module differs between versions, or its
//!   `go.mod` has a `replace`, an `ignore`, conflict markers, or names another
//!   module that may hold the import path;
//! - a `go.work` is around;
//! - a deleted file or the importing file is left out of some builds
//!   ([`constrained`]) or has a syntax error, or the package is `main`;
//! - a deleted file was generated and no new package declares the names: a
//!   build step may write the file again;
//! - the import is blank or a dot import, or nothing is used through it;
//! - the moving side still imports the package itself: that was broken before
//!   the merge.
//!
//! # Cost
//!
//! Until a directory lost all its Go files on one side only, nothing but the
//! paths of the merge and whether each text is empty is read. The repository
//! is asked once, and only when there is something to report.

use super::{
    arity::GoModules, go_dir, node_field, walk, FileAnalysis, FileVersions, Finding, FindingKind,
    GoUses, MergeSide, RepoFiles, BASE, MERGED,
};
use crate::Language;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Tree;

/// The `GOOS` and `GOARCH` values a file name can end in.
const PLATFORMS: &str = "aix android darwin dragonfly freebsd hurd illumos ios js linux nacl \
    netbsd openbsd plan9 solaris wasip1 windows zos 386 amd64 amd64p32 arm armbe arm64 arm64be \
    loong64 mips mipsle mips64 mips64le mips64p32 mips64p32le ppc ppc64 ppc64le riscv riscv64 \
    s390 s390x sparc sparc64 wasm";

/// A finding that holds unless the repository has one of `unless`.
struct Pending<'a> {
    finding: Finding,
    /// The names used through the import.
    used: BTreeSet<&'a str>,
    unless: Vec<String>,
}

/// A package directory a side emptied.
struct Gone<'a> {
    dir: &'a str,
    /// The name in its `package` clauses.
    package: &'a str,
    /// What the deleted files declared, in base and on the other side.
    names: BTreeSet<&'a str>,
    /// Whether a deleted file was generated, so that a build may bring it back.
    generated: bool,
    /// The directory of its module, and its import path.
    module: &'a str,
    import: String,
}

/// `known` are the files of the merge and the unchanged `go.mod` files around
/// its Go files, `modules` what those say. Runs after the other Go checks,
/// whose findings in `out` it may replace.
pub(super) fn run<'a>(
    known: &[FileVersions<'a>],
    files: &[FileAnalysis<'a>],
    modules: &GoModules<'a>,
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let mut pending = Vec::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let emptied = emptied(known, side);
        if emptied.is_empty() {
            continue;
        }
        let merge = Merge {
            known,
            files,
            modules,
            side,
            homes: OnceCell::new(),
        };
        for (dir, deleted) in emptied {
            if let Some(gone) = merge.gone(dir, &deleted) {
                // `None` means something is unknown: report nothing.
                pending.extend(merge.new_imports(&gone).unwrap_or_default());
            }
        }
    }
    if pending.is_empty() {
        return;
    }
    let wanted: BTreeSet<&String> = pending.iter().flat_map(|p| &p.unless).collect();
    let wanted: Vec<String> = wanted.into_iter().cloned().collect();
    let read = repo.map_or_else(Vec::new, |repo| repo.read(&wanted));
    let present: BTreeSet<&String> = wanted
        .iter()
        .zip(&read)
        .filter(|(_, text)| text.is_some())
        .map(|(path, _)| path)
        .collect();
    for p in pending {
        if p.unless.iter().any(|path| present.contains(path)) {
            continue;
        }
        out.retain(|f| {
            f.kind != FindingKind::BrokenReference
                || f.path != p.finding.path
                || f.side != p.finding.side
                || !p.used.contains(f.symbol.as_str())
        });
        out.push(p.finding);
    }
}

fn texts<'a>(f: &FileVersions<'a>) -> [&'a str; 4] {
    [f.base, f.ours, f.theirs, f.merged]
}

/// The directories in which `side` deleted Go files the other side still has,
/// and the merge has no Go file left: each with the deleted files, tests left
/// out.
fn emptied<'a>(known: &[FileVersions<'a>], side: MergeSide) -> BTreeMap<&'a str, Vec<&'a str>> {
    let (x, y) = (side.version(), side.other().version());
    let mut out: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for f in known.iter().filter(|f| f.path.ends_with(".go")) {
        let src = texts(f);
        if [BASE, y].iter().all(|&v| !src[v].is_empty())
            && [x, MERGED].iter().all(|&v| src[v].is_empty())
            && !f.path.ends_with("_test.go")
        {
            out.entry(go_dir(f.path)).or_default().push(f.path);
        }
    }
    if !out.is_empty() {
        for f in known {
            let src = texts(f);
            if !src[x].is_empty() || !src[MERGED].is_empty() {
                if f.path.ends_with(".go") {
                    out.remove(go_dir(f.path));
                }
                // A symbolic link in the directory's place.
                out.remove(f.path);
            }
        }
    }
    out
}

struct Merge<'m, 'a> {
    known: &'m [FileVersions<'a>],
    files: &'m [FileAnalysis<'a>],
    modules: &'m GoModules<'a>,
    /// The side that emptied a directory.
    side: MergeSide,
    /// The directories that are new on that side, with what they declare
    /// there and in the merge, when first needed.
    homes: OnceCell<BTreeMap<&'a str, BTreeSet<&'a str>>>,
}

impl<'a> Merge<'_, 'a> {
    /// The package that was in `dir`, whose files `deleted` are. `None` if
    /// anything about it is uncertain.
    fn gone(&self, dir: &'a str, deleted: &[&str]) -> Option<Gone<'a>> {
        let y = self.side.other().version();
        let (module, import) = self.import_path(dir)?;
        if !self.only_module(module, &import)? {
            return None;
        }
        let mut package = None;
        let mut generated = false;
        let mut names: [BTreeSet<&str>; 2] = Default::default();
        for path in deleted {
            let f = self.files.iter().find(|f| f.path == Some(path))?;
            if constrained(path, f.src) {
                return None;
            }
            generated |= [BASE, y].iter().any(|&v| is_generated(f.src[v]));
            for (names, v) in names.iter_mut().zip([BASE, y]) {
                let decls = decls(f, v)?;
                if *package.get_or_insert(decls.package) != decls.package {
                    return None;
                }
                names.extend(decls.names);
            }
        }
        let package = package.filter(|p| *p != "main")?;
        let [base, other] = names;
        Some(Gone {
            dir,
            package,
            names: base.intersection(&other).copied().collect(),
            generated,
            module,
            import,
        })
    }

    /// The directory of the module that holds `dir`, and the import path of
    /// the package in `dir`, if all four versions agree.
    fn import_path(&self, dir: &str) -> Option<(&'a str, String)> {
        let [base, rest @ ..] = self.modules;
        let path = import_path(dir, base)?;
        rest.iter()
            .all(|m| import_path(dir, m).as_ref() == Some(&path))
            .then_some(path)
    }

    /// Whether only the module in `module` can provide the package `import`,
    /// going by its `go.mod`. `None` without one.
    fn only_module(&self, module: &str, import: &str) -> Option<bool> {
        let path = join(module, "go.mod");
        let go_mod = self.known.iter().find(|f| f.path == path)?;
        let own = self.modules[BASE].iter().find(|(at, _)| *at == module)?.1;
        let other = |token: &str| {
            matches!(token, "replace" | "ignore") || (token != own && covers(token, import))
        };
        Some(texts(go_mod).iter().all(|text| {
            text.lines().all(|line| {
                let line = line.split("//").next().unwrap_or(line);
                !line.starts_with("<<<<<<<")
                    && !line
                        .split(|c: char| c.is_whitespace() || "()\"`".contains(c))
                        .any(other)
            })
        }))
    }

    /// The findings for the imports of `gone` the other side added. `None` if
    /// the moving side may still import it.
    fn new_imports(&self, gone: &Gone<'a>) -> Option<Vec<Pending<'a>>> {
        let (x, y) = (self.side.version(), self.side.other().version());
        let import = gone.import.as_str();
        let unread = self.known.iter().any(|f| {
            f.path.ends_with(".go")
                && texts(f).iter().any(|text| text.contains(import))
                && !self.files.iter().any(|a| a.path == Some(f.path))
        });
        if unread {
            return None;
        }
        let naming = |v: usize| {
            let go = self.files.iter().filter(|f| f.lang == Language::Go);
            go.filter(move |f| f.src[v].contains(import))
        };
        let candidates: Vec<&FileAnalysis> = naming(y)
            .filter(|f| f.src[MERGED].contains(import))
            .collect();
        if candidates.is_empty() {
            return None;
        }
        for f in naming(x) {
            if !f.tree_ok(x) || !imports(&*f.tree(x)?, f.src[x], import).is_empty() {
                return None;
            }
        }
        let unless = self.repo_files(gone)?;
        let mut out = Vec::new();
        for f in candidates {
            let Some(path) = f.path else { continue };
            let Some(used) = self.new_import(f, path, gone) else {
                continue;
            };
            let (mover, user) = (self.side.name(), self.side.other().name());
            // Not "moved the package": an unseen file may be left in it.
            let names = listed(&used);
            let what = match self.home(&used) {
                Some(to) => format!("moved {names} from `{import}` to `{to}`"),
                None if gone.generated => continue,
                None => format!("deleted {names} from `{import}`"),
            };
            out.push(Pending {
                finding: Finding {
                    path: Some(path.to_string()),
                    kind: FindingKind::BrokenReference,
                    symbol: import.to_string(),
                    side: Some(self.side),
                    message: format!("{mover} {what}, but {user} added an import of `{import}`"),
                },
                used,
                unless: unless.clone(),
            });
        }
        Some(out)
    }

    /// The names the merged file uses through an import of `gone` that the
    /// other side added. `None` unless all are ones the package declared.
    fn new_import(
        &self,
        f: &FileAnalysis<'a>,
        path: &str,
        gone: &Gone<'a>,
    ) -> Option<BTreeSet<&'a str>> {
        if !(0..4).all(|v| f.tree_ok(v))
            || constrained(path, f.src)
            || self.import_path(go_dir(path))?.0 != gone.module
        {
            return None;
        }
        let count = |v: usize| {
            if !f.src[v].contains(gone.import.as_str()) {
                return Some(0);
            }
            Some(imports(&*f.tree(v)?, f.src[v], &gone.import).len())
        };
        // The moving side has none: `new_imports` made sure.
        if count(self.side.other().version())? <= count(BASE)? {
            return None;
        }
        let tree = f.tree(MERGED)?;
        let locals = imports(&tree, f.src[MERGED], &gone.import);
        // A dot import's uses can't be told from other names; a blank one has
        // none.
        if locals.is_empty() || locals.iter().any(|l| matches!(l, Some("." | "_"))) {
            return None;
        }
        let locals: Vec<&str> = locals
            .into_iter()
            .map(|l| l.unwrap_or(gone.package))
            .collect();
        let used = qualified(&tree, f.src[MERGED], &locals);
        (!used.is_empty() && used.is_subset(&gone.names)).then_some(used)
    }

    /// The files that, if the repository has them, make the finding uncertain.
    /// `None` if the merge has one of them.
    fn repo_files(&self, gone: &Gone<'a>) -> Option<Vec<String>> {
        let up = |d: &&'a str| (!d.is_empty()).then(|| go_dir(d));
        let work: Vec<String> = std::iter::successors(Some(gone.module), up)
            .map(|d| join(d, "go.work"))
            .collect();
        let in_merge = |path: &str| self.known.iter().any(|f| f.path == path);
        if work.iter().any(|path| in_merge(path)) {
            return None;
        }
        // One of the merge is deleted, or the directory would not be empty.
        let rest = ["doc.go".to_string(), format!("{}.go", gone.package)];
        let rest = rest.iter().map(|name| join(gone.dir, name));
        let rest = rest.filter(|path| !in_merge(path));
        Some(work.into_iter().chain(rest).collect())
    }

    /// The import path of the one new package that declares all of `used`.
    fn home(&self, used: &BTreeSet<&str>) -> Option<String> {
        let homes = self.homes.get_or_init(|| self.new_directories());
        let mut all = homes.iter().filter(|(_, names)| used.is_subset(names));
        let (dir, _) = all.next()?;
        if all.next().is_some() {
            return None;
        }
        Some(self.import_path(dir)?.1)
    }

    fn new_directories(&self) -> BTreeMap<&'a str, BTreeSet<&'a str>> {
        let x = self.side.version();
        let mut out: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for f in self.files.iter().filter(|f| f.lang == Language::Go) {
            let Some(path) = f.path.filter(|p| !p.ends_with("_test.go")) else {
                continue;
            };
            if !f.src[BASE].is_empty()
                || [x, MERGED].iter().any(|&v| f.src[v].is_empty())
                || constrained(path, f.src)
            {
                continue;
            }
            let (Some(new), Some(kept)) = (decls(f, x), decls(f, MERGED)) else {
                continue;
            };
            if new.package != "main" {
                let both = new.names.intersection(&kept.names).copied();
                out.entry(go_dir(path)).or_default().extend(both);
            }
        }
        for f in self.known {
            if f.path.ends_with(".go") && !f.base.is_empty() {
                out.remove(go_dir(f.path));
            }
        }
        out
    }
}

/// The names for a message: all of up to three, else two and a count.
fn listed(names: &BTreeSet<&str>) -> String {
    let shown = if names.len() > 3 { 2 } else { names.len() };
    let mut all: Vec<String> = names.iter().take(shown).map(|n| format!("`{n}`")).collect();
    if names.len() > shown {
        all.push(format!("{} more", names.len() - shown));
    }
    match all.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => all.concat(),
    }
}

/// What one version of a file declares at package level, methods left out.
struct Decls<'a> {
    package: &'a str,
    names: BTreeSet<&'a str>,
}

/// `None` if version `v` can't be read with certainty.
fn decls<'a>(f: &FileAnalysis<'a>, v: usize) -> Option<Decls<'a>> {
    if !f.tree_ok(v) {
        return None;
    }
    let tree = f.tree(v)?;
    let src = f.src[v];
    let mut package = None;
    let mut names = BTreeSet::new();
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
                package = Some(src.get(name.byte_range())?);
            }
            "function_declaration" | "type_spec" | "type_alias" | "const_spec" | "var_spec" => {
                for name in node.children_by_field_name("name", &mut c) {
                    names.insert(src.get(name.byte_range())?);
                }
            }
            _ => {}
        }
    }
    let package = package?;
    Some(Decls { package, names })
}

/// The imports of exactly `path`, each with the name it is given, if any.
fn imports<'a>(tree: &Tree, src: &'a str, path: &str) -> Vec<Option<&'a str>> {
    let mut out = Vec::new();
    walk(tree, |node| {
        if node.kind() == "import_spec" {
            let imported = node_field(node, "path", src);
            if imported.map(|p| p.trim_matches(['"', '`'])) == Some(path) {
                out.push(node_field(node, "name", src));
            }
        }
    });
    out
}

/// Every `Name` of a `local.Name` in the file, for one of `locals`, where no
/// variable or parameter hides `local`.
fn qualified<'a>(tree: &Tree, src: &'a str, locals: &[&str]) -> BTreeSet<&'a str> {
    let scan = GoUses::new(tree, src, "");
    let mut out = BTreeSet::new();
    walk(tree, |node| {
        let (local, name) = match node.kind() {
            "selector_expression" => ("operand", "field"),
            "qualified_type" => ("package", "name"),
            _ => return,
        };
        let at = node.start_byte();
        let Some(local) = node_field(node, local, src).filter(|l| locals.contains(l)) else {
            return;
        };
        let bindings = scan.bindings.get(local);
        if !bindings.is_some_and(|all| all.iter().any(|b| b.range.contains(&at))) {
            out.extend(node_field(node, name, src));
        }
    });
    out
}

/// Whether the file has the line that marks generated Go code.
fn is_generated(src: &str) -> bool {
    src.lines()
        .any(|line| line.starts_with("// Code generated ") && line.ends_with(" DO NOT EDIT."))
}

/// Whether some builds leave the file out, in any version (by a build
/// constraint, by its name, or for using cgo, which can be off), or the `go`
/// command ignores its directory.
fn constrained(path: &str, src: [&str; 4]) -> bool {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = name.strip_suffix(".go").unwrap_or(name);
    let stem = stem.strip_suffix("_test").unwrap_or(stem);
    name.starts_with(['_', '.'])
        || dir
            .split('/')
            .any(|d| matches!(d, "testdata" | "vendor") || d.starts_with(['_', '.']))
        || stem
            .rsplit_once('_')
            .is_some_and(|(_, last)| PLATFORMS.split(' ').any(|p| p == last))
        || src.iter().flat_map(|s| s.lines()).any(|line| {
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
    Some((at, join(module, rest)))
}

/// Whether the module path `module` may hold the package `path`.
fn covers(module: &str, path: &str) -> bool {
    !module.is_empty()
        && path
            .strip_prefix(module)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// `a/b`, or the one that is not empty.
fn join(a: &str, b: &str) -> String {
    match (a, b) {
        ("", _) => b.to_string(),
        (_, "") => a.to_string(),
        _ => format!("{a}/{b}"),
    }
}
