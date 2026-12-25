//! Part of check 2, [`FindingKind::DuplicateDefinition`]: both sides add a Go
//! function with the same name, a test or a helper such as `setup`, in two
//! `_test.go` files of one package.
//! Git merges the two files cleanly, but `go test` and `go vet` fail to build
//! the package: the function is redeclared. The cross-file check for Go
//! ([`super::go_cross_file_duplicates`]) skips `_test.go` files.
//!
//! # What counts
//!
//! A top-level function, test and helper alike, that ours added to one file and
//! theirs to another of the same directory and `package` clause, and that the
//! merged text of both has once.
//!
//! Left out: `TestMain`, `init`, the blank name `_`, methods
//! (`func (s *Suite) TestLoad()`), packages `a` and `a_test` next to each
//! other, files that some builds leave out (a build tag, `x_linux_test.go`,
//! `_x_test.go`), directories that `./...` skips (`testdata`, `vendor`), and a
//! side that declared the name twice itself, be it as a function, a type, a
//! variable or a constant. So is a pair when a file of the merge that can't be
//! read may hold the name in the same package.
//!
//! Missed on purpose: types, variables and constants that both sides added to
//! test files, and a name in both `a.go` and `a_test.go`. Files that the merge
//! did not change are not seen, so a side that already repeated a name of one
//! of those is still reported.
//!
//! # Cost
//!
//! A look at the entity names of the `_test.go` files a side changed. Trees are
//! read only when both sides added one function name in one directory; then only
//! those of its files that mention the name, for their `package` clause and
//! grouped declarations.

use super::{
    count, go_dir, may_repeat, mentions, strip_dup_suffix, FileAnalysis, Finding, FindingKind,
    BASE, MERGED, OURS, THEIRS,
};
use crate::entity::EntityKind;
use crate::Language;
use std::collections::BTreeMap;
use tree_sitter::Node;

/// `GOOS` and `GOARCH` values that constrain a file by its name
/// (`x_linux.go`), from Go's `internal/syslist`.
const PLATFORMS: &str = "aix android darwin dragonfly freebsd hurd illumos ios js linux nacl \
    netbsd openbsd plan9 solaris wasip1 windows zos 386 amd64 amd64p32 arm armbe arm64 arm64be \
    loong64 mips mipsle mips64 mips64le mips64p32 mips64p32le ppc ppc64 ppc64le riscv riscv64 \
    s390 s390x sparc sparc64 wasm";

/// The files each side added one name to: ours, theirs.
type Added<'f, 'a> = [Vec<&'f FileAnalysis<'a>>; 2];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    for ((dir, name), [ours, theirs]) in candidates(files) {
        for x in &ours {
            for y in &theirs {
                out.extend(judge(files, opaque, dir, name, x, y));
            }
        }
    }
}

/// By directory and name, the `_test.go` files that each side added a
/// function to, a test or a helper. Reads no tree.
fn candidates<'f, 'a>(
    files: &'f [FileAnalysis<'a>],
) -> BTreeMap<(&'a str, &'f str), Added<'f, 'a>> {
    let mut found: BTreeMap<(&str, &str), Added> = BTreeMap::new();
    for f in files.iter().filter(|f| f.lang == Language::Go) {
        let Some(path) = f.path.filter(|p| is_test(p)) else {
            continue;
        };
        for (side, v) in [OURS, THEIRS].into_iter().enumerate() {
            if f.src[v] == f.src[BASE] {
                continue;
            }
            for e in f.entities[v].iter() {
                let name = strip_dup_suffix(&e.name);
                if e.kind == EntityKind::Function
                    && is_reported(name)
                    && count(&f.defs[BASE], name) == 0
                    && count(&f.defs[v], name) == 1
                    && count(&f.defs[MERGED], name) == 1
                {
                    found.entry((go_dir(path), name)).or_default()[side].push(f);
                }
            }
        }
    }
    found
}

/// Whether the file at `path` is one of Go's test files.
fn is_test(path: &str) -> bool {
    path.ends_with("_test.go")
}

/// Whether a package may declare a function of this name only once: not `init`
/// or `_`. `TestMain` is set up by hand, often once per build tag.
fn is_reported(name: &str) -> bool {
    name != "TestMain" && !may_repeat(Language::Go, name)
}

/// The finding for `name`, which ours added to `x` and theirs to `y`, if the
/// merge is what declares it twice in one package.
fn judge<'a>(
    files: &[FileAnalysis],
    opaque: &[&str],
    dir: &str,
    name: &str,
    x: &FileAnalysis<'a>,
    y: &FileAnalysis<'a>,
) -> Option<Finding> {
    // Both sides added it to one file: `duplicate_definitions` covers that.
    if x.path == y.path || skipped_dir(dir) || constrained(x) || constrained(y) {
        return None;
    }
    let pkg = package(x, MERGED)?;
    for (f, v) in [(x, OURS), (y, THEIRS), (y, MERGED)] {
        if package(f, v)? != pkg {
            return None;
        }
    }
    // The side had the name twice itself, or may have.
    let repeated = |own: &FileAnalysis, v: usize| {
        files.iter().any(|f| {
            f.lang == Language::Go
                && f.path.is_some_and(|p| go_dir(p) == dir)
                && ((f.path != own.path && count(&f.defs[v], name) > 0)
                    || spec_declares(f, v, name))
                && package(f, v).map_or(true, |p| p == pkg)
        })
    };
    if repeated(x, OURS) || repeated(y, THEIRS) {
        return None;
    }
    if opaque
        .iter()
        .any(|text| in_package(text, &pkg) && mentions(text, name))
    {
        return None;
    }
    // The same finding in both side orders.
    let (first, last) = (x.path?.min(y.path?), x.path?.max(y.path?));
    Some(Finding {
        path: Some(last.to_string()),
        kind: FindingKind::DuplicateDefinition,
        symbol: name.to_string(),
        side: None,
        message: format!(
            "both sides added `{name}` to package `{pkg}`, in `{}` and `{}`",
            file_name(first),
            file_name(last),
        ),
    })
}

/// Whether version `v` declares `name` at the top level as a type, a variable
/// or a constant, or may do so. Unlike `defs`, this sees every name of
/// `var a, b int` and of a group. Reads the tree only if the text has the name.
fn spec_declares(f: &FileAnalysis, v: usize, name: &str) -> bool {
    let src = f.src[v];
    if !mentions(src, name) {
        return false;
    }
    let Some(tree) = f.tree(v) else {
        return true;
    };
    let declares = |spec: Node| {
        let mut c = spec.walk();
        let mut names = spec.children_by_field_name("name", &mut c);
        names.any(|n| src.get(n.byte_range()) == Some(name))
    };
    let root = tree.root_node();
    let mut c = root.walk();
    let mut decls = root.named_children(&mut c).filter(|n| {
        matches!(
            n.kind(),
            "const_declaration" | "var_declaration" | "type_declaration"
        )
    });
    decls.any(|decl| {
        let mut c = decl.walk();
        let mut specs = decl.named_children(&mut c);
        specs.any(|spec| {
            if spec.kind() != "var_spec_list" {
                return declares(spec);
            }
            let mut c = spec.walk();
            let mut grouped = spec.named_children(&mut c);
            grouped.any(declares)
        })
    })
}

/// The name in the `package` clause of version `v`; `None` if it can't be
/// read.
fn package(f: &FileAnalysis, v: usize) -> Option<String> {
    let tree = f.tree(v)?;
    let root = tree.root_node();
    let mut c = root.walk();
    let clause = root
        .named_children(&mut c)
        .find(|n| n.kind() == "package_clause")?;
    let mut c = clause.walk();
    let name = clause
        .named_children(&mut c)
        .find(|n| n.kind() == "package_identifier")?;
    f.src[v].get(name.byte_range()).map(str::to_string)
}

/// Whether a line of `text` starts with the clause `package <name>`.
fn in_package(text: &str, name: &str) -> bool {
    text.lines().any(|l| {
        l.trim_start()
            .strip_prefix("package")
            .is_some_and(|rest| rest.starts_with([' ', '\t']) && mentions(rest, name))
    })
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// Whether `./...` leaves the directory out, or it holds others' code.
fn skipped_dir(dir: &str) -> bool {
    dir.split('/')
        .any(|d| matches!(d, "testdata" | "vendor") || d.starts_with(['_', '.']))
}

/// Whether some builds may leave the file out, in any version: by a build
/// constraint, or by its name (`x_linux_test.go`, `_x_test.go`).
fn constrained(f: &FileAnalysis) -> bool {
    let Some(name) = f.path.map(file_name) else {
        return true;
    };
    // Go looks at the name up to the first dot.
    let stem = name.split('.').next().unwrap_or(name);
    let stem = stem.strip_suffix("_test").unwrap_or(stem);
    name.starts_with(['_', '.'])
        || stem
            .rsplit_once('_')
            .is_some_and(|(_, last)| PLATFORMS.split(' ').any(|p| p == last))
        // Anywhere in the text, so that no odd spacing hides a tag.
        || f.src
            .iter()
            .any(|s| s.contains("go:build") || s.contains("+build"))
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[[&str; 4]]) -> (usize, bool) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .zip(["a/x_test.go", "a/y_test.go"])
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
    fn trees_are_read_only_when_both_sides_added_the_name() {
        const LOAD: &str = "package a\n\nfunc TestLoad() {}\n";
        const EDITED: &str = "package a\n\nfunc TestLoad() { load() }\n";
        const SAVE: &str = "package a\n\nfunc TestSave() {}\n";
        const HELPER: &str = "package a\n\nfunc load() {}\n";
        const HELPER_EDITED: &str = "package a\n\nfunc load() { save() }\n";
        const OTHER_HELPER: &str = "package a\n\nfunc save() {}\n";
        const INIT: &str = "package a\n\nfunc init() {}\n";
        let ours = ["", LOAD, "", LOAD];
        assert_eq!(cost(&[ours, ["", "", LOAD, LOAD]]), (1, true));
        let helper = ["", HELPER, "", HELPER];
        assert_eq!(cost(&[helper, ["", "", HELPER, HELPER]]), (1, true));
        for (name, files) in [
            ("another name", [ours, ["", "", SAVE, SAVE]]),
            ("one side", [ours, ["", LOAD, "", LOAD]]),
            ("an edited body", [ours, [LOAD, LOAD, EDITED, EDITED]]),
            ("a helper on one side", [helper, ["", HELPER, "", HELPER]]),
            (
                "two helpers",
                [helper, ["", "", OTHER_HELPER, OTHER_HELPER]],
            ),
            (
                "an edited helper",
                [helper, [HELPER, HELPER, HELPER_EDITED, HELPER_EDITED]],
            ),
            ("init", [["", INIT, "", INIT], ["", "", INIT, INIT]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }
}
