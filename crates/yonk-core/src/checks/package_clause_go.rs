//! A new Go file whose `package` clause is the directory's old name after the
//! other side renamed the package: one side changes `package a` to
//! `package apple` in every file of `a/`, the other adds `a/b.go` with
//! `package a`. The edits are in different files, so the merge is clean, but a
//! directory holds one package, so the result does not build. It is reported
//! as a [`FindingKind::BrokenReference`].
//!
//! # What counts
//!
//! Of the directory's files in the merge, all are in one package in base and
//! on the side that adds the file, and all are in another one on the renaming
//! side. At least one file was renamed and still is in the merge. Reported is
//! each file that only the other side adds and the merge leaves in the old
//! package.
//!
//! A new external test under the old name (`package a_test` in `a/x_test.go`)
//! is reported too, when the merge has every other file of the directory in
//! the new package and the renaming side has no `package a_test` left. Go
//! reads it as a test of package `a`, which the directory no longer holds.
//!
//! # What is left out
//!
//! - files that some builds leave out: by a build constraint
//!   (`//go:build ignore`), by name (`x_linux.go`, `_x.go`), or in
//!   `package documentation`;
//! - an external test next to a file that the merge keeps in the old package,
//!   or when the renaming side has an external test under the old name;
//! - an in-package test (`package a`) that the other side turns into an
//!   external one (`package a_test`);
//! - directories that `./...` skips (`testdata`, `vendor`, `_x`, `.x`);
//! - a directory with a file that can't be read with certainty, and any merge
//!   where a file that could not be analyzed has the old clause, or a conflict
//!   between the new one and another: its directory is unknown.
//!
//! Files the merge didn't change are not seen: a rename that forgot one of
//! them (an external test still under the old name, say), or a second package
//! that only they hold, is unknown here.
//!
//! # Cost
//!
//! Only text up to the `package` clause is read, never a tree. When neither
//! side changed a clause, that is all: the clauses of the Go files it changed.

use super::{go_dir, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED};
use crate::Language;
use std::collections::BTreeSet;

/// `GOOS` and `GOARCH` values that constrain a file by its name
/// (`x_linux.go`), from Go's `internal/syslist`.
const PLATFORMS: &str = "aix android darwin dragonfly freebsd hurd illumos ios js linux nacl \
    netbsd openbsd plan9 solaris wasip1 windows zos 386 amd64 amd64p32 arm armbe arm64 arm64be \
    loong64 mips mipsle mips64 mips64le mips64p32 mips64p32le ppc ppc64 ppc64le riscv riscv64 \
    s390 s390x sparc sparc64 wasm";

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let mut renames: BTreeSet<(&str, MergeSide)> = BTreeSet::new();
    for (path, f) in go_files(files) {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            if renamed(f, side) {
                renames.insert((go_dir(path), side));
            }
        }
    }
    for (dir, side) in renames {
        if !skipped_dir(dir) {
            judge(files, opaque, dir, side, out);
        }
    }
}

/// The Go files with a path.
fn go_files<'f, 'a>(
    files: &'f [FileAnalysis<'a>],
) -> impl Iterator<Item = (&'a str, &'f FileAnalysis<'a>)> {
    files
        .iter()
        .filter(|f| f.lang == Language::Go)
        .filter_map(|f| Some((f.path?, f)))
}

/// Whether `side` changed the name in the file's `package` clause.
fn renamed(f: &FileAnalysis, side: MergeSide) -> bool {
    let (base, new) = (f.src[BASE], f.src[side.version()]);
    if base == new {
        return false;
    }
    match (header(base), header(new)) {
        (Header::Package { name: old, .. }, Header::Package { name: new, .. }) => old != new,
        _ => false,
    }
}

/// Report the files of `dir` that the other side added under the name that
/// `side` changed.
fn judge(
    files: &[FileAnalysis],
    opaque: &[&str],
    dir: &str,
    side: MergeSide,
    out: &mut Vec<Finding>,
) {
    let mut members = Vec::new();
    let mut externals = Vec::new();
    let mut externals_unsure = false;
    let mut skipped = Vec::new();
    for (path, f) in go_files(files).filter(|(path, _)| go_dir(path) == dir) {
        let headers = f.src.map(header);
        if some_builds_skip(path, &headers) {
            skipped.push(headers);
            continue;
        }
        let unsure = |(v, h): (usize, &Header)| {
            *h != Header::Absent && (h.name().is_none() || !f.tree_ok(v))
        };
        let unsure = headers.iter().enumerate().any(unsure);
        let names = headers.map(|h| h.name());
        if external_test(path, &headers) {
            externals_unsure |= unsure;
            externals.push((path, names));
        } else if unsure {
            return;
        } else {
            members.push((path, names));
        }
    }

    let (r, a) = (side.version(), side.other().version());
    // The one package that the files are in, in version `v`.
    let only = |v: usize| {
        let mut names = members.iter().filter_map(|(_, names)| names[v]);
        let first = names.next()?;
        names.all(|n| n == first).then_some(first)
    };
    let (Some(old), Some(new)) = (only(BASE), only(r)) else {
        return;
    };
    let kept = |names: &[Option<&str>; 4]| {
        names[BASE] == Some(old) && names[r] == Some(new) && names[MERGED] == Some(new)
    };
    if old == new
        || only(a) != Some(old)
        || !members.iter().any(|(_, names)| kept(names))
        || opaque.iter().any(|text| may_differ(text, old, new))
    {
        return;
    }

    // Whether only the other side adds the file, and the merge has it in `name`.
    let added = |names: &[Option<&str>; 4], name: &str| {
        names[BASE].is_none()
            && names[r].is_none()
            && names[a] == Some(name)
            && names[MERGED] == Some(name)
    };
    for (path, names) in &members {
        if added(names, old) {
            out.push(finding(dir, side, (old, new), path, old));
        }
    }

    if externals.is_empty() || externals_unsure {
        return;
    }
    let (old_ext, new_ext) = (format!("{old}_test"), format!("{new}_test"));
    // An external test that is not in its side's package. A name without
    // `_test` is of a version where the file was a test in the package.
    let astray = |names: &[Option<&str>; 4]| {
        [(BASE, &old_ext), (a, &old_ext), (r, &new_ext)]
            .iter()
            .any(|(v, want)| names[*v].is_some_and(|n| n.ends_with("_test") && n != *want))
    };
    // A file only some builds have that may still need the old name.
    let holds_old = |headers: &[Header; 4]| {
        headers.contains(&Header::Unknown)
            || headers[MERGED].name() == Some(old)
            || headers[r].name() == Some(&old_ext)
    };
    // Renamed to `a_test`, the package may take the new file as its own.
    if new == old_ext
        || members
            .iter()
            .any(|(_, names)| names[MERGED].is_some_and(|n| n != new))
        || skipped.iter().any(holds_old)
        || externals.iter().any(|(_, names)| astray(names))
        || opaque
            .iter()
            .any(|text| may_differ(text, &old_ext, &new_ext))
    {
        return;
    }
    for (path, names) in &externals {
        if added(names, &old_ext) {
            out.push(finding(dir, side, (old, new), path, &old_ext));
        }
    }
}

/// `side` renamed the package of `dir` from `old` to `new`, and the other side
/// added `path` with `package <clause>`.
fn finding(
    dir: &str,
    side: MergeSide,
    (old, new): (&str, &str),
    path: &str,
    clause: &str,
) -> Finding {
    let place = match dir {
        "" => "the root directory".to_string(),
        _ => format!("`{dir}/`"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::BrokenReference,
        symbol: old.to_string(),
        side: Some(side),
        message: format!(
            "{} renamed the package in {place} to `{new}`, but {} added `{path}` with \
             `package {clause}`",
            side.name(),
            side.other().name(),
        ),
    }
}

/// Whether `text`, a file that could not be analyzed, may be one of the
/// renamed package's that is not simply in `new`: a line of it is the clause
/// of `old`, or its clauses disagree on `new` (a conflict).
fn may_differ(text: &str, old: &str, new: &str) -> bool {
    let names: BTreeSet<&str> = text.lines().filter_map(|l| header(l).name()).collect();
    names.contains(old) || (names.contains(new) && names.len() > 1)
}

/// Whether `./...` leaves the directory out, or it holds others' code.
fn skipped_dir(dir: &str) -> bool {
    dir.split('/')
        .any(|d| matches!(d, "testdata" | "vendor") || d.starts_with(['_', '.']))
}

/// Whether some builds leave the file out, so it need not be in its
/// directory's package.
fn some_builds_skip(path: &str, headers: &[Header; 4]) -> bool {
    let name = path.rsplit_once('/').map_or(path, |(_, n)| n);
    let stem = name.strip_suffix(".go").unwrap_or(name);
    let stem = stem.strip_suffix("_test").unwrap_or(stem);
    name.starts_with(['_', '.'])
        || stem
            .rsplit_once('_')
            .is_some_and(|(_, last)| PLATFORMS.split(' ').any(|p| p == last))
        || headers.iter().any(|h| match h {
            Header::Package { name, constrained } => *constrained || *name == "documentation",
            _ => false,
        })
}

/// Whether the file is an external test (`package a_test`) in any version.
fn external_test(path: &str, headers: &[Header; 4]) -> bool {
    path.ends_with("_test.go")
        && headers
            .iter()
            .any(|h| h.name().is_some_and(|n| n.ends_with("_test")))
}

/// What a Go file's text says up to its `package` clause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Header<'a> {
    /// No text: the version doesn't have the file.
    Absent,
    /// Not read with certainty.
    Unknown,
    Package {
        name: &'a str,
        /// A build constraint comes before the clause.
        constrained: bool,
    },
}

impl<'a> Header<'a> {
    fn name(&self) -> Option<&'a str> {
        match self {
            Header::Package { name, .. } => Some(name),
            _ => None,
        }
    }
}

/// Read `src` up to its `package` clause.
fn header(src: &str) -> Header<'_> {
    let mut rest = src.strip_prefix('\u{feff}').unwrap_or(src).trim_start();
    if rest.is_empty() {
        return Header::Absent;
    }
    let mut constrained = false;
    loop {
        if let Some(comment) = rest.strip_prefix("//") {
            let (line, after) = comment.split_once('\n').unwrap_or((comment, ""));
            constrained |= line.starts_with("go:build") || line.trim_start().starts_with("+build");
            rest = after.trim_start();
        } else if let Some(comment) = rest.strip_prefix("/*") {
            let Some((_, after)) = comment.split_once("*/") else {
                return Header::Unknown;
            };
            rest = after.trim_start();
        } else {
            break;
        }
    }
    package_name(rest).map_or(Header::Unknown, |name| Header::Package {
        name,
        constrained,
    })
}

/// The name in the `package` clause that `text` starts with.
fn package_name(text: &str) -> Option<&str> {
    let text = text.strip_prefix("package")?;
    let clause = text.trim_start_matches([' ', '\t']);
    if clause.len() == text.len() {
        return None;
    }
    let after = clause.trim_start_matches(|c: char| c.is_alphanumeric() || c == '_');
    let name = clause.strip_suffix(after)?;
    let after = after.trim_start_matches([' ', '\t', '\r']);
    let ends = after.is_empty()
        || after.starts_with(['\n', ';'])
        || after.starts_with("//")
        || after.starts_with("/*");
    (ends && !name.is_empty() && !name.starts_with(char::is_numeric)).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_package_clause() {
        let package = |name, constrained| Header::Package { name, constrained };
        let cases = [
            ("", Header::Absent),
            (" \r\n\t", Header::Absent),
            ("\u{feff}", Header::Absent),
            ("package a", package("a", false)),
            ("package a\n\nfunc A() {}\n", package("a", false)),
            ("package\t a ; import \"b\"\n", package("a", false)),
            ("package a // import \"x/a\"\n", package("a", false)),
            ("package a/* c */\n", package("a", false)),
            ("\u{feff}package a\r\n", package("a", false)),
            ("// c\r\n\r\npackage a_test\r\n", package("a_test", false)),
            ("/* package b\n */ package a\n", package("a", false)),
            ("package é1\n", package("é1", false)),
            ("//go:build ignore\n\npackage main\n", package("main", true)),
            ("// +build ignore\n\npackage main\n", package("main", true)),
            ("//+build ignore\n\npackage main\n", package("main", true)),
            ("// go:build ignore\npackage a\n", package("a", false)),
            ("package a\n//go:build ignore\n", package("a", false)),
            ("// only a comment", Header::Unknown),
            ("/* package a\n", Header::Unknown),
            ("package", Header::Unknown),
            ("package \n", Header::Unknown),
            ("package\na\n", Header::Unknown),
            ("packagea\n", Header::Unknown),
            ("package 1a\n", Header::Unknown),
            ("package a.b\n", Header::Unknown),
            ("package a b\n", Header::Unknown),
            ("package a€\n", Header::Unknown),
            ("é package a\n", Header::Unknown),
            ("func A() {}\n", Header::Unknown),
            ("<<<<<<< ours\npackage a\n", Header::Unknown),
        ];
        for (src, want) in cases {
            assert_eq!(header(src), want, "{src:?}");
        }
    }
}
