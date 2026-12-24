//! New Go imports of a module the other side removed from `go.mod` (bead
//! yonk-cxbnf).
//!
//! One side stops using `github.com/pkg/errors` and removes it from
//! `go.mod`; the other adds a file that imports it. Each file merges on its
//! own, so the import is kept, no `require` provides it, and `go build`
//! stops with "no required module provides package".
//!
//! The rule, per `go.mod` of the merge: a module was required in base and by
//! the side that added the import, and is required neither by the other side
//! nor by the merged file. A Go file of that `go.mod`'s module has more
//! imports of a package of the removed module on the adding side than in
//! base, and more in the merge than on the removing side. The finding is a
//! [`FindingKind::BrokenReference`] to the module, blaming the side that
//! removed it.
//!
//! As for Go, the longest required module path that is a prefix of an import
//! path provides the package. Nothing is reported when that is not certain:
//! another `require` or a `replace` covers the import, the main module holds
//! it, a `go.work` or `vendor/` is around, a `go.mod` or Go file does not
//! parse, a `go.mod` has an `ignore` directive, or the `go` line is missing or
//! below 1.17 (such a `go.mod` need not list the modules its dependencies bring
//! in). Nor when the removing side still imports the module itself: that was
//! broken before the merge.
//!
//! Cost: only the `go.mod` files of the merge are read up front. Go files
//! are looked at only once one lost a `require`, their trees only when they
//! contain the module's path as text, and the repository only for a finding.

use super::{FileAnalysis, FileVersions, Finding, FindingKind, MergeSide, RepoFiles, BASE, MERGED};
use crate::Language;
use std::collections::{BTreeMap, BTreeSet};

/// From this `go` version on, `go.mod` lists every module that provides a
/// package the main module imports.
const COMPLETE_SINCE: (u32, u32) = (1, 17);

/// What one version of a `go.mod` says.
#[derive(Debug, Default)]
struct GoMod {
    module: String,
    /// The `go` line's major and minor version; `(0, 0)` without one.
    go: (u32, u32),
    requires: BTreeSet<String>,
    /// The module paths left of `=>`.
    replaces: BTreeSet<String>,
}

impl GoMod {
    /// `None` for a text that cannot be read with certainty.
    fn parse(text: &str) -> Option<Self> {
        let mut out = GoMod::default();
        // The directive whose `( ... )` block the line is in.
        let mut block: Option<String> = None;
        for line in text.lines() {
            if ["<<<<<<<", "|||||||", "=======", ">>>>>>>"]
                .iter()
                .any(|m| line.starts_with(m))
            {
                return None;
            }
            let tokens = tokens(line)?;
            let tokens: Vec<&str> = tokens.iter().map(String::as_str).collect();
            match (&block, tokens.as_slice()) {
                (_, []) => {}
                (Some(_), [")"]) => block = None,
                (Some(verb), args) => out.directive(verb, args)?,
                (None, [_, "(", ")"]) => {}
                (None, [verb, "("]) => block = Some((*verb).to_string()),
                (None, [verb, args @ ..]) => out.directive(verb, args)?,
            }
        }
        (block.is_none() && !out.module.is_empty()).then_some(out)
    }

    /// Reads one directive; `None` if a known one is malformed, or for
    /// `ignore`, which leaves directories out of the build.
    fn directive(&mut self, verb: &str, args: &[&str]) -> Option<()> {
        match (verb, args) {
            ("module", [path]) if self.module.is_empty() => self.module = (*path).to_string(),
            ("go", [version]) => self.go = go_version(version)?,
            ("require", [path, version]) if version.starts_with('v') => {
                self.requires.insert((*path).to_string());
            }
            ("replace", [path, "=>", _] | [path, _, "=>", _])
            | ("replace", [path, "=>", _, _] | [path, _, "=>", _, _]) => {
                self.replaces.insert((*path).to_string());
            }
            ("module" | "go" | "require" | "replace" | "ignore", _) => return None,
            _ => {}
        }
        Some(())
    }

    /// The required module that provides the package `path`.
    fn provider(&self, path: &str) -> Option<&str> {
        self.requires
            .iter()
            .filter(|m| covers(m, path))
            .max_by_key(|m| m.len())
            .map(String::as_str)
    }

    /// Whether a `require` or `replace` may provide the package `path`.
    fn may_provide(&self, path: &str) -> bool {
        self.provider(path).is_some() || self.replaces.iter().any(|m| covers(m, path))
    }
}

/// The tokens of a `go.mod` line, unquoted, without its comment. `None` for
/// a quote that does not end.
fn tokens(line: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut rest = line.trim_start();
    while let Some(first) = rest.chars().next() {
        if rest.starts_with("//") {
            break;
        }
        let end = match first {
            '"' | '`' => {
                let (token, after) = rest.get(1..)?.split_once(first)?;
                out.push(token.to_string());
                rest = after.trim_start();
                continue;
            }
            '(' | ')' => 1,
            _ => {
                let stop = |c: char| c.is_whitespace() || matches!(c, '(' | ')');
                let end = rest.find(stop).unwrap_or(rest.len());
                rest.find("//").map_or(end, |comment| end.min(comment))
            }
        };
        let (token, after) = rest.split_at_checked(end)?;
        out.push(token.to_string());
        rest = after.trim_start();
    }
    Some(out)
}

/// `1.22`, `1.22.1` or `1.22rc1` as `(1, 22)`.
fn go_version(text: &str) -> Option<(u32, u32)> {
    let (major, rest) = text.split_once('.')?;
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    Some((major.parse().ok()?, rest.get(..digits)?.parse().ok()?))
}

/// Whether the package `path` is in the module `module`, by its path.
fn covers(module: &str, path: &str) -> bool {
    path.strip_prefix(module)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Whether the first segment of an import path has a dot. One without is
/// the standard library's (or `C`).
fn has_domain(path: &str) -> bool {
    path.split('/').next().is_some_and(|s| s.contains('.'))
}

/// The directory of a file named exactly `name`, `""` at the root.
fn dir_of<'a>(path: &'a str, name: &str) -> Option<&'a str> {
    match path.rsplit_once('/') {
        Some((dir, file)) => (file == name).then_some(dir),
        None => (path == name).then_some(""),
    }
}

/// `dir` and every directory above it, nearest first, ending with `""`.
fn upwards(dir: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(dir), |d| {
        (!d.is_empty()).then(|| d.rsplit_once('/').map_or("", |(up, _)| up))
    })
}

fn join(dir: &str, name: &str) -> String {
    match dir {
        "" => name.to_string(),
        _ => format!("{dir}/{name}"),
    }
}

/// `known` are the files of the merge and the unchanged `go.mod` files
/// around its Go files.
pub(super) fn removed_modules(
    known: &[FileVersions],
    files: &[FileAnalysis],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    for f in known {
        let Some(dir) = dir_of(f.path, "go.mod") else {
            continue;
        };
        let texts = [f.base, f.ours, f.theirs, f.merged];
        if texts.iter().any(|t| t.is_empty()) || (f.ours == f.base && f.theirs == f.base) {
            continue;
        }
        let [Some(base), Some(ours), Some(theirs), Some(merged)] = texts.map(GoMod::parse) else {
            continue;
        };
        if merged.go < COMPLETE_SINCE {
            continue;
        }
        let mods = [base, ours, theirs, merged];
        let mut found = Vec::new();
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            side_removed(dir, &mods, side, known, files, &mut found);
        }
        if !found.is_empty() && !workspace_or_vendor(dir, known, repo) {
            out.append(&mut found);
        }
    }
}

/// The findings for imports `side` added of modules the other side removed
/// from the `go.mod` in `dir`, whose versions are `mods`.
fn side_removed(
    dir: &str,
    mods: &[GoMod; 4],
    side: MergeSide,
    known: &[FileVersions],
    files: &[FileAnalysis],
    out: &mut Vec<Finding>,
) {
    let (y, x) = (side.version(), side.other().version());
    let removed: Vec<&str> = mods[BASE]
        .requires
        .iter()
        .filter(|m| {
            mods[y].requires.contains(*m)
                && !mods[x].requires.contains(*m)
                && !mods[MERGED].requires.contains(*m)
                && has_domain(m)
        })
        .map(String::as_str)
        .collect();
    if removed.is_empty() {
        return;
    }
    let module_dirs: BTreeSet<&str> = known
        .iter()
        .filter(|f| [f.base, f.ours, f.theirs, f.merged] != [""; 4])
        .filter_map(|f| dir_of(f.path, "go.mod"))
        .collect();
    let members: Vec<(&str, &FileAnalysis)> = files
        .iter()
        .filter(|f| f.lang == Language::Go)
        .filter_map(|f| Some((f.path?, f)))
        .filter(|(path, _)| in_module(path, dir, &module_dirs))
        .collect();
    // Whether a Go file that could not be analyzed names the module on the
    // other side, which may then still import it.
    let unread = |module: &str| {
        known.iter().any(|f| {
            let text = [f.base, f.ours, f.theirs, f.merged][x];
            f.path.ends_with(".go")
                && text.contains(module)
                && in_module(f.path, dir, &module_dirs)
                && !members.iter().any(|(path, _)| *path == f.path)
        })
    };
    for module in removed {
        // What each file newly imports from the module. The other side's
        // files are looked at only once there is such an import.
        let new: Vec<(&str, &str)> = members
            .iter()
            .filter_map(|(path, f)| Some((*path, new_import(f, module, mods, y, x)?)))
            .collect();
        if new.is_empty() || members.iter().any(|(_, f)| uses(f, module, mods, x)) || unread(module)
        {
            continue;
        }
        let (remover, adder) = (side.other().name(), side.name());
        for (path, import) in new {
            let import = if import == module {
                "an import of it".to_string()
            } else {
                format!("an import of `{import}`")
            };
            out.push(Finding {
                path: Some(path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: module.to_string(),
                side: Some(side.other()),
                message: format!(
                    "{remover} removed `{module}` from go.mod, but {adder} added {import} that \
                     the merge kept"
                ),
            });
        }
    }
}

/// Whether the Go file at `path` is built as part of the module in `dir`:
/// that is the nearest of `module_dirs`, and no directory on the way is one
/// the `go` command leaves out.
fn in_module(path: &str, dir: &str, module_dirs: &BTreeSet<&str>) -> bool {
    let skipped = |s: &str| matches!(s, "vendor" | "testdata") || s.starts_with(['_', '.']);
    let at = path.rsplit_once('/').map_or("", |(dir, _)| dir);
    !path.split('/').any(skipped) && upwards(at).find(|d| module_dirs.contains(d)) == Some(dir)
}

/// The first package of `module` that `f` imports more often on side `y`
/// than in base and in the merge than on side `x`, and that nothing in the
/// merge can provide.
fn new_import<'a>(
    f: &FileAnalysis<'a>,
    module: &str,
    mods: &[GoMod; 4],
    y: usize,
    x: usize,
) -> Option<&'a str> {
    if ![y, MERGED].iter().all(|&v| f.src[v].contains(module))
        || excluded(f.src[MERGED])
        || !(0..4).all(|v| f.tree_ok(v))
    {
        return None;
    }
    let (in_y, in_merged) = (imports(f, y)?, imports(f, MERGED)?);
    let mut candidates = in_y
        .iter()
        .filter(|(path, _)| {
            has_domain(path)
                && [BASE, y]
                    .iter()
                    .all(|&v| mods[v].provider(path) == Some(module))
                && ![x, MERGED].iter().any(|&v| mods[v].may_provide(path))
                && !(0..4).any(|v| covers(&mods[v].module, path))
        })
        .peekable();
    candidates.peek()?;
    let (in_base, in_x) = (imports(f, BASE)?, imports(f, x)?);
    let n = |map: &BTreeMap<&str, usize>, path: &str| map.get(path).copied().unwrap_or(0);
    candidates
        .find(|(path, &count)| count > n(&in_base, path) && n(&in_merged, path) > n(&in_x, path))
        .map(|(path, _)| *path)
}

/// Whether `f` still imports a package of `module` on side `x`, which
/// removed the module, with nothing there to provide it; also if that can't
/// be told.
fn uses(f: &FileAnalysis, module: &str, mods: &[GoMod; 4], x: usize) -> bool {
    if !f.src[x].contains(module) || excluded(f.src[x]) {
        return false;
    }
    let imports = f.tree_ok(x).then(|| imports(f, x)).flatten();
    imports.map_or(true, |imports| {
        imports
            .keys()
            .any(|path| covers(module, path) && !mods[x].may_provide(path))
    })
}

/// Whether a build constraint keeps the file out of ordinary builds: the
/// `ignore` tag, or the `tools` tag of files that only pin tools.
fn excluded(src: &str) -> bool {
    src.lines()
        .map(str::trim)
        .take_while(|line| !line.starts_with("package "))
        .filter_map(|line| line.strip_prefix("//"))
        .map(str::trim_start)
        .filter(|line| line.starts_with("go:build") || line.starts_with("+build"))
        .any(|line| line.contains("ignore") || line.contains("tool"))
}

/// How often version `v` imports each path; `None` without a tree.
fn imports<'a>(f: &FileAnalysis<'a>, v: usize) -> Option<BTreeMap<&'a str, usize>> {
    let tree = f.tree(v)?;
    let src = f.src[v];
    let mut out = BTreeMap::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for decl in root
        .named_children(&mut c)
        .filter(|n| n.kind() == "import_declaration")
    {
        let mut c = decl.walk();
        for n in decl.named_children(&mut c) {
            let mut c = n.walk();
            let specs = match n.kind() {
                "import_spec" => vec![n],
                "import_spec_list" => n.named_children(&mut c).collect(),
                _ => continue,
            };
            for spec in specs {
                let path = spec
                    .child_by_field_name("path")
                    .and_then(|p| src.get(p.byte_range()));
                if let Some(path) = path {
                    *out.entry(path.trim_matches(['"', '`'])).or_insert(0) += 1;
                }
            }
        }
    }
    Some(out)
}

/// Whether a `go.work` in `dir` or above it, or a `vendor/` in it, may
/// provide modules its `go.mod` does not list. Asks the repository once.
fn workspace_or_vendor(dir: &str, known: &[FileVersions], repo: Option<&dyn RepoFiles>) -> bool {
    let mut wanted: Vec<String> = upwards(dir).map(|d| join(d, "go.work")).collect();
    let vendor = join(dir, "vendor/");
    let in_merge = known
        .iter()
        .filter(|f| [f.base, f.ours, f.theirs, f.merged] != [""; 4])
        .any(|f| f.path.starts_with(&vendor) || wanted.iter().any(|w| w == f.path));
    if in_merge {
        return true;
    }
    wanted.push(join(dir, "vendor/modules.txt"));
    repo.is_some_and(|repo| repo.read(&wanted).iter().any(Option::is_some))
}
