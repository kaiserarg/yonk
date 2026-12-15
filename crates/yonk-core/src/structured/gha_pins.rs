//! GitHub Actions `uses:` pins bumped on both sides, in workflow files
//! (`.github/workflows/*.yml`, `*.yaml`) and action metadata (`action.yml`,
//! `action.yaml`).
//!
//! Dependabot and Renovate bump the same action on two branches, and the
//! line merge then conflicts on one line:
//!
//! ```text
//! <<<<<<< ours
//!       - uses: actions/upload-artifact@0b2256b8c012f0828dc542b3febcab082c67f72b # v4.3.4
//! =======
//!       - uses: actions/upload-artifact@834a144ee995460fba8ed112a2fc961b36a5ec5a # v4.3.6
//! >>>>>>> theirs
//! ```
//!
//! This merge runs the line merge (diff3 style, the caller's diff) and looks
//! at each conflict hunk. A hunk is resolved only when base, ours and theirs
//! hold the same number of lines, every one of them a `uses:
//! owner/repo[/path]@ref` line, and the lines at each position name the same
//! action with the same indentation and differ only in the ref and its
//! trailing comment. At each position a line changed on one side is taken
//! from that side; a line changed on both sides to two different refs is
//! decided by [`bump::pick_higher`] with [`Scheme::Tag`]:
//!
//! - tag refs (`@v4`, `@v4.1.7`) compare the refs themselves;
//! - SHA refs (40 hex digits) compare their `# vX.Y.Z` comments, and the
//!   whole line of the higher side is kept. A SHA pin without a version
//!   comment on any of the three versions cannot be ordered and conflicts.
//!
//! Anything else (a downgrade, a branch ref, mixed SHA and tag refs, a hunk
//! that also touches a `with:` line, a different action) is left to the line
//! merge: when a single hunk can't be resolved this returns
//! [`Structured::Unsupported`] and the caller's line merge writes every
//! conflict exactly as it would have. Never a guess, never a wrong clean
//! merge.

use super::bump::{self, Scheme, Side};
use super::Structured;
use crate::line::{self, ConflictStyle, Labels};
use std::path::{Component, Path};

/// Marker length used internally to find conflicts in the line merge's
/// output: no workflow line starts with it (checked).
const MARKER: usize = 43;

/// Whether `path` is a GitHub Actions workflow (`.github/workflows/*.yml`
/// or `*.yaml`, directly in that directory) or an action's metadata file
/// (`action.yml`, `action.yaml`, in any directory).
pub fn is_gha_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if name == "action.yml" || name == "action.yaml" {
        return true;
    }
    let is_yaml =
        name.len() > 4 && name.ends_with(".yml") || name.len() > 5 && name.ends_with(".yaml");
    if !is_yaml {
        return false;
    }
    let mut dirs = path.components().rev().skip(1);
    matches!(dirs.next(), Some(Component::Normal(d)) if d == "workflows")
        && matches!(dirs.next(), Some(Component::Normal(d)) if d == ".github")
}

/// Merge three versions of a workflow or action file. See the module docs.
pub fn merge_with(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: line::DiffAlgorithm,
) -> Structured {
    // A last line without its newline would be joined to a marker line.
    if [base, ours, theirs]
        .iter()
        .any(|s| !s.is_empty() && !s.ends_with('\n'))
    {
        return Structured::Unsupported;
    }
    let marks = ['<', '|', '=', '>'].map(|c| c.to_string().repeat(MARKER));
    if [base, ours, theirs]
        .iter()
        .any(|s| s.lines().any(|l| marks.iter().any(|m| l.starts_with(m))))
    {
        return Structured::Unsupported;
    }
    let opts = line::MergeOptions {
        style: ConflictStyle::Diff3,
        marker_size: MARKER,
        diff_algorithm,
        ..line::MergeOptions::default()
    };
    let labels = Labels {
        ours: String::new(),
        base: String::new(),
        theirs: String::new(),
    };
    let lm = line::merge_lines_with_options(base, ours, theirs, &labels, &opts);
    if lm.is_clean() {
        // Nothing to resolve: the caller's own line merge gives this text.
        return Structured::Unsupported;
    }
    match resolve_all(&lm.text, &marks) {
        Some(text) => Structured::Clean(text),
        None => Structured::Unsupported,
    }
}

/// Resolve every conflict in `text` (diff3 output with [`MARKER`]-long
/// markers and no labels); `None` if any one of them can't be resolved.
fn resolve_all(text: &str, marks: &[String; 4]) -> Option<String> {
    #[derive(PartialEq)]
    enum At {
        Outside,
        Ours,
        Base,
        Theirs,
    }
    let is_mark = |l: &str, i: usize| l.trim_end_matches(['\n', '\r']) == marks[i];
    let mut out = String::with_capacity(text.len());
    let (mut o, mut b, mut t) = (Vec::new(), Vec::new(), Vec::new());
    let mut at = At::Outside;
    for l in text.split_inclusive('\n') {
        match at {
            At::Outside if is_mark(l, 0) => at = At::Ours,
            At::Outside => out.push_str(l),
            At::Ours if is_mark(l, 1) => at = At::Base,
            At::Ours => o.push(l),
            At::Base if is_mark(l, 2) => at = At::Theirs,
            At::Base => b.push(l),
            At::Theirs if is_mark(l, 3) => {
                resolve_hunk(&b, &o, &t, &mut out)?;
                o.clear();
                b.clear();
                t.clear();
                at = At::Outside;
            }
            At::Theirs => t.push(l),
        }
    }
    (at == At::Outside).then_some(out)
}

/// Write the resolution of one conflict hunk to `out`, or `None` (with
/// `out` possibly half written; the caller then drops it).
fn resolve_hunk(b: &[&str], o: &[&str], t: &[&str], out: &mut String) -> Option<()> {
    if b.is_empty() || o.len() != b.len() || t.len() != b.len() {
        return None;
    }
    for ((&bl, &ol), &tl) in b.iter().zip(o).zip(t) {
        let (bu, ou, tu) = (Uses::parse(bl)?, Uses::parse(ol)?, Uses::parse(tl)?);
        if bu.head != ou.head || bu.head != tu.head || bu.eol != ou.eol || bu.eol != tu.eol {
            return None;
        }
        let line = if ol == tl || tl == bl {
            ol
        } else if ol == bl {
            tl
        } else {
            let side = pick(&bu, &ou, &tu)?;
            let (ov, tv) = match (ou.version, tu.version) {
                (Some(ov), Some(tv)) if is_sha(ou.git_ref) => (ov, tv),
                _ => (ou.git_ref, tu.git_ref),
            };
            bump::record(ou.action(), ov, tv, side);
            match side {
                Side::Ours => ol,
                Side::Theirs => tl,
            }
        };
        out.push_str(line);
    }
    Some(())
}

/// The side whose pin is the higher version, for one `uses:` line changed
/// on both sides.
fn pick(b: &Uses<'_>, o: &Uses<'_>, t: &Uses<'_>) -> Option<Side> {
    if o.git_ref == t.git_ref {
        // Same pin, different comments: nothing to order.
        return None;
    }
    let shas = [b, o, t].map(|u| is_sha(u.git_ref));
    if shas.iter().all(|s| *s) {
        let (bv, ov, tv) = (b.version?, o.version?, t.version?);
        bump::pick_higher(bv, ov, tv, Scheme::Tag)
    } else if shas.iter().any(|s| *s) {
        None
    } else {
        bump::pick_higher(b.git_ref, o.git_ref, t.git_ref, Scheme::Tag)
    }
}

/// A full commit SHA: 40 hex digits.
fn is_sha(r: &str) -> bool {
    r.len() == 40 && r.bytes().all(|c| c.is_ascii_hexdigit())
}

/// One `uses: owner/repo[/path]@ref [# comment]` line.
#[derive(Debug, PartialEq, Eq)]
struct Uses<'a> {
    /// Everything up to and including the `@`: indentation, `- `, `uses:`,
    /// an opening quote and the action.
    head: &'a str,
    /// The ref after the `@`.
    git_ref: &'a str,
    /// The first word of the trailing comment (`v4.3.6` of `# v4.3.6`).
    version: Option<&'a str>,
    /// The line terminator.
    eol: &'a str,
}

impl<'a> Uses<'a> {
    /// The action this line pins (`actions/checkout`), for reports.
    fn action(&self) -> &'a str {
        let h = self.head.strip_suffix('@').unwrap_or(self.head);
        let h = h.rsplit_once("uses:").map_or(h, |(_, a)| a);
        h.trim_start_matches([' ', '"', '\''])
    }

    fn parse(line: &'a str) -> Option<Self> {
        let body = line.trim_end_matches(['\n', '\r']);
        let eol = &line[body.len()..];
        let rest = body.trim_start_matches(' ');
        let rest = match rest.strip_prefix('-') {
            Some(r) if r.starts_with(' ') => r.trim_start_matches(' '),
            Some(_) => return None,
            None => rest,
        };
        let rest = rest.strip_prefix("uses:")?;
        if !rest.starts_with(' ') {
            return None;
        }
        let rest = rest.trim_start_matches(' ');
        let (spec, after) = match rest.as_bytes().first() {
            Some(&q @ (b'"' | b'\'')) => {
                let inner = &rest[1..];
                let end = inner.find(q as char)?;
                (&inner[..end], &inner[end + 1..])
            }
            _ => {
                let end = rest.find([' ', '\t']).unwrap_or(rest.len());
                (&rest[..end], &rest[end..])
            }
        };
        let (action, git_ref) = spec.split_once('@')?;
        let action_ok = action.contains('/')
            && !action.starts_with('.')
            && !action.starts_with('/')
            && !action.contains("://")
            && action
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_./".contains(&c));
        let ref_ok = !git_ref.is_empty()
            && git_ref
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_./+".contains(&c));
        if !action_ok || !ref_ok {
            return None;
        }
        let version = if after.trim().is_empty() {
            None
        } else {
            // YAML needs whitespace before a comment.
            if !after.starts_with([' ', '\t']) {
                return None;
            }
            let comment = after.trim_start().strip_prefix('#')?;
            comment.split_whitespace().next()
        };
        // `spec` lies inside `line`: the head ends just past the `@`.
        let head_len = git_ref.as_ptr() as usize - line.as_ptr() as usize;
        Some(Uses {
            head: &line[..head_len],
            git_ref,
            version,
            eol,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge::{merge_files_report, MergeOptions, MergeOutcome, MergeStrategy};

    const WF: &str = ".github/workflows/ci.yml";

    fn run(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
        merge_files_report(
            Path::new(path),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .unwrap()
        .outcome
    }

    fn git(base: &str, ours: &str, theirs: &str) -> line::LineMerge {
        line::merge_lines(base, ours, theirs, &Labels::default())
    }

    fn workflow(steps: &str) -> String {
        format!(
            "name: CI\non: [push]\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n{steps}      - run: make test\n"
        )
    }

    #[test]
    fn gha_sha_pins_take_higher_comment() {
        let dir = crate::test_support::manifest_dir()
            .join("../../tests/fixtures/bumps/gha/flask_4e6384da_publish");
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
        let path = read("path");
        let (base, ours, theirs) = (read("base"), read("ours"), read("theirs"));
        assert!(!git(&base, &ours, &theirs).is_clean());
        let want = MergeOutcome::Clean(read("expected"));
        assert_eq!(run(path.trim(), &base, &ours, &theirs), want);
        // Either way round, and with git merge's histogram diff.
        assert_eq!(
            run(path.trim(), &base, &theirs, &ours),
            MergeOutcome::Clean(read("expected"))
        );
        let hist = MergeOptions {
            line: line::MergeOptions {
                diff_algorithm: line::DiffAlgorithm::Histogram,
                ..line::MergeOptions::default()
            },
            ..MergeOptions::default()
        };
        let r = merge_files_report(Path::new(path.trim()), &base, &ours, &theirs, &hist).unwrap();
        assert_eq!(r.outcome, want);
        assert_eq!(r.strategy, MergeStrategy::Entity);
    }

    #[test]
    fn gha_tag_pins() {
        let base = workflow("      - uses: actions/checkout@v3\n");
        let ours = workflow("      - uses: actions/checkout@v4\n");
        let theirs = workflow("      - uses: actions/checkout@v5\n");
        assert!(!git(&base, &ours, &theirs).is_clean());
        assert_eq!(
            run(WF, &base, &ours, &theirs),
            MergeOutcome::Clean(theirs.clone())
        );
        assert_eq!(run(WF, &base, &theirs, &ours), MergeOutcome::Clean(theirs));
    }

    #[test]
    fn gha_sha_without_version_comment_conflicts() {
        let sha = |c: char| c.to_string().repeat(40);
        let cases = [
            // No comment anywhere.
            (
                format!("      - uses: actions/checkout@{}\n", sha('a')),
                format!("      - uses: actions/checkout@{}\n", sha('b')),
                format!("      - uses: actions/checkout@{}\n", sha('c')),
            ),
            // A comment on the sides but not on base.
            (
                format!("      - uses: actions/checkout@{}\n", sha('a')),
                format!("      - uses: actions/checkout@{} # v4.1.0\n", sha('b')),
                format!("      - uses: actions/checkout@{} # v4.2.0\n", sha('c')),
            ),
            // A comment on one side only.
            (
                format!("      - uses: actions/checkout@{} # v4.0.0\n", sha('a')),
                format!("      - uses: actions/checkout@{}\n", sha('b')),
                format!("      - uses: actions/checkout@{} # v4.2.0\n", sha('c')),
            ),
            // A comment that is not a version.
            (
                format!("      - uses: actions/checkout@{} # v4.0.0\n", sha('a')),
                format!("      - uses: actions/checkout@{} # main\n", sha('b')),
                format!("      - uses: actions/checkout@{} # v4.2.0\n", sha('c')),
            ),
        ];
        for (b, o, t) in cases {
            let (base, ours, theirs) = (workflow(&b), workflow(&o), workflow(&t));
            let g = git(&base, &ours, &theirs);
            assert!(!g.is_clean());
            assert_eq!(
                merge_with(&base, &ours, &theirs, Default::default()),
                Structured::Unsupported
            );
            let r = run(WF, &base, &ours, &theirs);
            assert_eq!(r.conflicts(), g.conflicts, "{o}");
            assert!(r.text().contains("<<<<<<< ours\n"));
        }
    }

    #[test]
    fn gha_mixed_hunk_conflicts() {
        // A uses: bump plus a with: edit on the next line, in one hunk.
        let base = workflow(
            "      - uses: actions/setup-python@v4\n        with:\n          python-version: '3.11'\n",
        );
        let ours = workflow(
            "      - uses: actions/setup-python@v5\n        with:\n          python-version: '3.12'\n",
        );
        let theirs = workflow(
            "      - uses: actions/setup-python@v5.1\n        with:\n          python-version: '3.13'\n",
        );
        let g = git(&base, &ours, &theirs);
        assert!(!g.is_clean());
        let r = run(WF, &base, &ours, &theirs);
        assert_eq!(
            r,
            MergeOutcome::Conflict {
                merged: g.text,
                conflicts: g.conflicts
            }
        );

        // One side bumps and adds a `with:` block right under the pin.
        let base = workflow("      - uses: actions/setup-go@v4\n");
        let ours = workflow(
            "      - uses: actions/setup-go@v5\n        with:\n          go-version: '1.22'\n",
        );
        let theirs = workflow("      - uses: actions/setup-go@v6\n");
        let g = git(&base, &ours, &theirs);
        assert!(!g.is_clean());
        let r = run(WF, &base, &ours, &theirs);
        assert_eq!(
            r,
            MergeOutcome::Conflict {
                merged: g.text,
                conflicts: g.conflicts
            }
        );

        // A `with:` edit a line away from the pin is outside the hunk: the
        // line merge takes it, and the pin hunk alone resolves.
        let base = workflow(
            "      - uses: actions/setup-python@v4\n        with:\n          python-version: '3.11'\n",
        );
        let ours = workflow(
            "      - uses: actions/setup-python@v5\n        with:\n          python-version: '3.12'\n",
        );
        let theirs = workflow(
            "      - uses: actions/setup-python@v6\n        with:\n          python-version: '3.11'\n",
        );
        assert!(!git(&base, &ours, &theirs).is_clean());
        let want = workflow(
            "      - uses: actions/setup-python@v6\n        with:\n          python-version: '3.12'\n",
        );
        assert_eq!(run(WF, &base, &ours, &theirs), MergeOutcome::Clean(want));
    }

    /// One resolvable hunk next to one that is not: the whole file is left
    /// to the line merge, exactly as git writes it.
    #[test]
    fn one_unresolvable_hunk_keeps_every_conflict() {
        let base = workflow(
            "      - uses: actions/checkout@v3\n      - run: echo a\n      - run: echo b\n      - run: echo c\n      - run: echo d\n      - uses: actions/cache@v3\n",
        );
        let ours = workflow(
            "      - uses: actions/checkout@v4\n      - run: echo a\n      - run: echo b\n      - run: echo c\n      - run: echo d\n      - uses: actions/cache@v4\n",
        );
        let theirs = workflow(
            "      - uses: actions/checkout@v5\n      - run: echo a\n      - run: echo b\n      - run: echo c\n      - run: echo d\n      - uses: actions/cache@v2\n",
        );
        let g = git(&base, &ours, &theirs);
        assert_eq!(g.conflicts, 2);
        assert_eq!(
            run(WF, &base, &ours, &theirs),
            MergeOutcome::Conflict {
                merged: g.text,
                conflicts: 2
            }
        );
    }

    #[test]
    fn hunks_resolve_line_by_line() {
        let cases: &[(&str, &str, &str, Option<&str>)] = &[
            // Several pins in one hunk, each bumped on both sides or on one.
            (
                "      - uses: actions/checkout@v3\n      - uses: actions/setup-go@v4\n",
                "      - uses: actions/checkout@v4\n      - uses: actions/setup-go@v5\n",
                "      - uses: actions/checkout@v4.1\n      - uses: actions/setup-go@v4.2\n",
                Some("      - uses: actions/checkout@v4.1\n      - uses: actions/setup-go@v5\n"),
            ),
            // Job-level reusable workflow with a path, and a quoted pin.
            (
                "    uses: org/repo/.github/workflows/w.yml@v1.0.0\n",
                "    uses: org/repo/.github/workflows/w.yml@v1.1.0\n",
                "    uses: org/repo/.github/workflows/w.yml@v1.0.5\n",
                Some("    uses: org/repo/.github/workflows/w.yml@v1.1.0\n"),
            ),
            (
                "      - uses: \"actions/checkout@v3\"\n",
                "      - uses: \"actions/checkout@v4\"\n",
                "      - uses: \"actions/checkout@v5\"\n",
                Some("      - uses: \"actions/checkout@v5\"\n"),
            ),
            // A downgrade on one side.
            (
                "      - uses: actions/checkout@v4\n",
                "      - uses: actions/checkout@v3\n",
                "      - uses: actions/checkout@v5\n",
                None,
            ),
            // A branch ref.
            (
                "      - uses: actions/checkout@v4\n",
                "      - uses: actions/checkout@main\n",
                "      - uses: actions/checkout@v5\n",
                None,
            ),
            // Different actions.
            (
                "      - uses: actions/checkout@v3\n",
                "      - uses: actions/checkout@v4\n",
                "      - uses: someone/checkout@v5\n",
                None,
            ),
            // SHA on one side, tag on the other.
            (
                "      - uses: actions/checkout@v3\n",
                "      - uses: actions/checkout@8e5e7e5ab8b370d6c329ec480221332ada57f0ab # v4.0.0\n",
                "      - uses: actions/checkout@v5\n",
                None,
            ),
            // Same SHA, different comments.
            (
                "      - uses: actions/checkout@8e5e7e5ab8b370d6c329ec480221332ada57f0ab # v4.0.0\n",
                "      - uses: actions/checkout@8e5e7e5ab8b370d6c329ec480221332ada57f0ab # v4.0.1\n",
                "      - uses: actions/checkout@8e5e7e5ab8b370d6c329ec480221332ada57f0ab # v4.0.2\n",
                None,
            ),
            // Different indentation.
            (
                "      - uses: actions/checkout@v3\n",
                "      - uses: actions/checkout@v4\n",
                "        - uses: actions/checkout@v5\n",
                None,
            ),
            // Docker and local actions are not pins.
            (
                "      - uses: docker://alpine@3.18\n",
                "      - uses: docker://alpine@3.19\n",
                "      - uses: docker://alpine@3.20\n",
                None,
            ),
            // A deletion against a bump.
            (
                "      - uses: actions/checkout@v3\n      - uses: actions/cache@v3\n",
                "      - uses: actions/checkout@v4\n",
                "      - uses: actions/checkout@v5\n      - uses: actions/cache@v4\n",
                None,
            ),
        ];
        for &(b, o, t, want) in cases {
            let (base, ours, theirs) = (workflow(b), workflow(o), workflow(t));
            assert!(!git(&base, &ours, &theirs).is_clean(), "{o}");
            let got = merge_with(&base, &ours, &theirs, Default::default());
            match want {
                Some(w) => assert_eq!(got, Structured::Clean(workflow(w)), "{o}"),
                None => assert_eq!(got, Structured::Unsupported, "{o}"),
            }
        }
    }

    #[test]
    fn action_metadata_and_crlf() {
        let base =
            "runs:\r\n  using: composite\r\n  steps:\r\n    - uses: actions/cache@v3 # cache\r\n";
        let ours = "runs:\r\n  using: composite\r\n  steps:\r\n    - uses: actions/cache@v4.0.1 # cache\r\n";
        let theirs = "runs:\r\n  using: composite\r\n  steps:\r\n    - uses: actions/cache@v4.0.2 # cache\r\n";
        assert!(!git(base, ours, theirs).is_clean());
        assert_eq!(
            run("sub/action.yml", base, ours, theirs),
            MergeOutcome::Clean(theirs.into())
        );
        assert_eq!(
            run("action.yaml", base, ours, theirs),
            MergeOutcome::Clean(theirs.into())
        );
        // The same file under another name is the line merge's.
        assert!(run("ci/build.yml", base, ours, theirs).conflicts() > 0);
    }

    #[test]
    fn marker_lines_and_missing_newlines_go_to_the_line_merge() {
        let base = workflow("      - uses: actions/checkout@v3\n");
        let ours = workflow("      - uses: actions/checkout@v4\n");
        let theirs = workflow("      - uses: actions/checkout@v5\n");
        let marked = format!("{}\n{theirs}", "<".repeat(MARKER));
        assert_eq!(
            merge_with(&base, &ours, &marked, Default::default()),
            Structured::Unsupported
        );
        let cut = theirs.trim_end_matches('\n');
        assert_eq!(
            merge_with(&base, &ours, cut, Default::default()),
            Structured::Unsupported
        );
        // A clean line merge is left to the caller.
        assert_eq!(
            merge_with(&base, &ours, &base, Default::default()),
            Structured::Unsupported
        );
    }

    #[test]
    fn gha_paths() {
        for (p, want) in [
            (".github/workflows/ci.yml", true),
            (".github/workflows/publish.yaml", true),
            ("sub/.github/workflows/ci.yml", true),
            ("action.yml", true),
            ("tools/my-action/action.yaml", true),
            (".github/workflows/sub/ci.yml", false),
            (".github/workflows/.yml", false),
            (".github/ci.yml", false),
            ("workflows/ci.yml", false),
            (".github/workflows/README.md", false),
            ("docker-compose.yml", false),
            ("action.yml.bak", false),
        ] {
            assert_eq!(is_gha_path(Path::new(p)), want, "{p}");
        }
    }

    #[test]
    fn uses_lines_parse() {
        let u = Uses::parse("      - uses: a/b@v1 # v1.2.3 pinned\n").unwrap();
        assert_eq!(u.head, "      - uses: a/b@");
        assert_eq!((u.git_ref, u.version, u.eol), ("v1", Some("v1.2.3"), "\n"));
        for bad in [
            "      - run: a/b@v1\n",
            "      -uses: a/b@v1\n",
            "      - uses:a/b@v1\n",
            "      - uses: ./local\n",
            "      - uses: ./x/y@v1\n",
            "      - uses: a/b@v1# c\n",
            "      - uses: a/b@\n",
            "      - uses: ab@v1\n",
            "      - uses: \"a/b@v1\n",
            "      - uses: a/b@v1 trailing\n",
        ] {
            assert_eq!(Uses::parse(bad), None, "{bad}");
        }
    }
}
