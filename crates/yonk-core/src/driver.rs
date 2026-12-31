//! What a merge driver does around [`crate::merge`] when it knows which
//! commits are being merged. Bead yonk-juq8n.
//!
//! - **Refactor replay** ([`Replay`]): the `Yonk-Refactor:` operations one side
//!   recorded since the merge base are replayed onto the other side's code
//!   before the merge ([`crate::refactor::replay`]).
//! - **The npm check** ([`npm_breaks`]): after the merge, one side's new import
//!   of a package that the merged `package.json` files no longer declare
//!   becomes a conflict ([`crate::checks::npm_deps`]).
//!
//! The commits are always arguments, never guessed from the environment: git
//! names them to a driver only under `git merge`. Everything is read with git
//! from the object database, and nothing is written.

use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use crate::checks::{npm_deps, FileVersions};
use crate::line::{self, ConflictStyle};
use crate::merge::{FallbackReason, MergeReport, MergeStrategy};
use crate::refactor::{self, replay, trailer, Manifests, Op, SourceFile};
use crate::{MergeOptions, MergeOutcome};

/// Set to `0`, `false`, `off` or `no` to disable replay.
pub const ENV_DISABLE: &str = "YONK_REPLAY";

/// The refactors each side recorded since the merge base, which the driver
/// replays onto the other side's code.
pub struct Replay {
    ours: Vec<refactor::Op>,
    theirs: Vec<refactor::Op>,
    manifests: replay::SideManifests,
}

impl Replay {
    /// `None` when there is nothing to replay, replay is turned off, or the
    /// merge isn't one that can be modelled: with several merge bases git
    /// merges a virtual one.
    pub fn read(repo: &Path, base: &str, ours: &str, theirs: &str) -> Option<Replay> {
        if replay_disabled(std::env::var(ENV_DISABLE).ok().as_deref()) {
            return None;
        }
        let recorded = |side| recorded(repo, base, side);
        let (ours_ops, theirs_ops) = (recorded(ours)?, recorded(theirs)?);
        if ours_ops.is_empty() && theirs_ops.is_empty() {
            return None;
        }
        let bases = git(repo, &["merge-base", "--all", ours, theirs])?;
        if bases.lines().count() != 1 {
            return None;
        }
        let manifests = |rev| manifests_at(repo, rev);
        Some(Replay {
            ours: ours_ops,
            theirs: theirs_ops,
            manifests: replay::SideManifests {
                base: manifests(base),
                ours: manifests(ours),
                theirs: manifests(theirs),
            },
        })
    }

    /// The versions to merge `path` from instead of these (base, ours,
    /// theirs), if any.
    pub fn prepare(&self, path: &str, b: &str, o: &str, t: &str) -> Option<replay::Prepared> {
        if b == o || b == t || !refactor::is_supported_path(path) {
            return None;
        }
        replay::prepare_in(path, b, o, t, &self.ours, &self.theirs, &self.manifests)
    }
}

/// Whether this value of [`ENV_DISABLE`] turns replay off.
pub fn replay_disabled(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        let v = v.trim().to_ascii_lowercase();
        ["0", "false", "off", "no"].contains(&v.as_str())
    })
}

/// Operations recorded by the commits in `from..to`, oldest first. `None` if
/// git fails.
pub fn recorded(dir: &Path, from: &str, to: &str) -> Option<Vec<Op>> {
    let out = git(
        dir,
        &[
            "log",
            "--reverse",
            "--no-merges",
            "--format=%(trailers:key=Yonk-Refactor,valueonly)",
            &format!("{from}..{to}"),
        ],
    )?;
    Some(out.lines().filter_map(trailer::parse_line).collect())
}

/// The operations of `ops` (one side's, oldest first) that a finding about
/// `symbol` needs: the first one on `symbol`, then each later one on the name
/// the previous left (a rename then a signature change of the new name).
pub fn chain<'a>(ops: &'a [Op], symbol: &str) -> Vec<&'a Op> {
    let mut name = symbol.to_string();
    let mut file: Option<&str> = None;
    let mut out = Vec::new();
    for op in ops {
        if op.symbol() == name && file.map_or(true, |f| f == op.file()) {
            file = Some(op.file());
            name = op.result_name().to_string();
            out.push(op);
        }
    }
    out
}

/// Rewrite `current` (the merged file at `path`) with `ops`, which one side
/// recorded; `recorder` is that side's version of the file. `Ok(None)` when
/// nothing changes; `Err` with the reason when the fix is refused, and then
/// nothing may be written.
///
/// Exact or nothing: each operation must leave the recording side's
/// version alone (its uses are already rewritten there). If it would
/// rewrite that version too, the merged file may hold uses in both the old
/// and the new form (a signature change applied twice adds an argument
/// twice), which can't be told apart, so the fix is refused.
pub fn fix_text(
    path: &str,
    current: &str,
    recorder: &str,
    ops: &[&Op],
) -> Result<Option<(String, Vec<String>)>, String> {
    let mut text: Option<String> = None;
    let mut done = Vec::new();
    for op in ops {
        match refactor::apply_to_file(op, path, recorder) {
            Ok(None) => {}
            Ok(Some(_)) => {
                return Err(format!(
                    "{}: the side that recorded it still has uses it would rewrite here, so old and new uses can't be told apart; fix by hand",
                    op.summary()
                ))
            }
            Err(e) => return Err(format!("{}: {e}", op.summary())),
        }
        let from = text.as_deref().unwrap_or(current);
        match refactor::apply_to_file(op, path, from) {
            Ok(Some(t)) => {
                text = Some(t);
                done.push(op.summary());
            }
            Ok(None) => {}
            Err(e) => return Err(format!("{}: {e}", op.summary())),
        }
    }
    Ok(text.filter(|t| t != current).map(|t| (t, done)))
}

/// The manifests of the repository at commit `rev`, read with git: every
/// manifest ([`refactor::is_manifest_path`]) with its text, and, when one
/// of them is a `tsconfig*.json`/`jsconfig*.json`, the paths of the supported
/// source files, so an alias resolves only to a file that exists. When git
/// fails, none: imports then resolve by file path alone, as before
/// manifests were read.
pub fn manifests_at(dir: &Path, rev: &str) -> Manifests {
    read_refactor_manifests(dir, rev).unwrap_or_default()
}

fn read_refactor_manifests(dir: &Path, rev: &str) -> Option<Manifests> {
    let list = git(dir, &["ls-tree", "-r", "-z", "--full-tree", rev])?;
    let mut manifests: Vec<(&str, &str)> = Vec::new(); // (path, blob oid)
    let mut sources: Vec<&str> = Vec::new();
    for entry in list.split('\0') {
        let Some((meta, path)) = entry.split_once('\t') else {
            continue;
        };
        let mut meta = meta.split(' ');
        let (Some(_mode), Some("blob"), Some(oid)) = (meta.next(), meta.next(), meta.next()) else {
            continue;
        };
        if refactor::is_manifest_path(path) {
            manifests.push((path, oid));
        } else if refactor::is_supported_path(path) {
            sources.push(path);
        }
    }
    if manifests.is_empty() {
        return Some(Manifests::default());
    }
    let texts = cat_blobs(dir, manifests.iter().map(|(_, oid)| *oid))?;
    if texts.len() != manifests.len() {
        return None;
    }
    // Every manifest that is not a `Cargo.toml` or `go.mod` is a
    // `tsconfig*.json`/`jsconfig*.json` (`tsconfig.base.json` included).
    let ts = manifests.iter().any(|(p, _)| {
        let name = p.rsplit('/').next().unwrap_or(p);
        name != "Cargo.toml" && name != "go.mod"
    });
    if !ts {
        sources.clear();
    }
    let files: Vec<SourceFile> = manifests
        .iter()
        .zip(&texts)
        .map(|((path, _), text)| SourceFile { path, text })
        .chain(sources.iter().map(|path| SourceFile { path, text: "" }))
        .collect();
    Some(Manifests::from_files(&files))
}

/// The contents of the blobs `oids`, in order, through one
/// `git cat-file --batch`. `None` if git fails or a blob is missing.
fn cat_blobs<'a>(dir: &Path, oids: impl Iterator<Item = &'a str>) -> Option<Vec<String>> {
    let mut input = String::new();
    let mut n = 0;
    for oid in oids {
        input.push_str(oid);
        input.push('\n');
        n += 1;
    }
    parse_batch(&cat_file_batch(dir, &input)?, n)
}

/// Parse `git cat-file --batch` output for `n` objects: per object a header
/// `<oid> <type> <size>`, then `size` bytes and a newline. All `n` contents,
/// in order, or `None` when the output is anything else (an object is
/// missing, or the output is cut short, too long or out of step): never a
/// partial or shifted list.
fn parse_batch(mut out: &[u8], n: usize) -> Option<Vec<String>> {
    let mut texts = Vec::new();
    for _ in 0..n {
        let nl = out.iter().position(|&b| b == b'\n')?;
        let header = std::str::from_utf8(&out[..nl]).ok()?;
        let size: usize = header.rsplit(' ').next()?.parse().ok()?;
        let start = nl + 1;
        let end = start.checked_add(size)?;
        let body = out.get(start..end)?;
        texts.push(String::from_utf8_lossy(body).into_owned());
        out = out.get(end..)?.strip_prefix(b"\n")?;
    }
    out.is_empty().then_some(texts)
}

/// A `package.json`: its path, and its text in the base, ours, theirs and
/// the merge (empty where it is absent).
pub type Manifest = (String, [String; 4]);

/// Apply the npm dependency check to `report`, the merge of the file at `path`
/// from `versions` (base, ours, theirs): a clean merge that keeps a side's new
/// import of a package the merged `manifests` ([`npm_manifests`]) no longer
/// declare gets the import put in a conflict, written in `style`. True when it
/// did.
///
/// What can't be checked (`manifests` is `None`, or the file can't be
/// analyzed) gets git's line merge in place of a clean entity merge. Ask
/// [`npm_deps::may_add_package_import`] first: without a new import there is
/// nothing to check, and no manifest to read.
pub fn npm_breaks(
    manifests: Option<&[Manifest]>,
    path: &str,
    versions: [&str; 3],
    report: &mut MergeReport,
    style: impl FnOnce() -> ConflictStyle,
    opts: &MergeOptions,
) -> bool {
    let check = npm_check(manifests, path, versions, report, style, opts);
    matches!(check, NpmCheck::Broke(_))
}

/// What [`npm_check`] did to a report.
pub enum NpmCheck {
    /// Nothing: no break, or nothing for the check to do.
    Passed,
    /// These imports were put in a conflict.
    Broke(Vec<npm_deps::MissingImport>),
    /// The check couldn't be made, and git's line merge (written in
    /// `opts.line.style`) replaced a clean entity merge.
    Unchecked,
}

/// [`npm_breaks`], for a caller that reports what it did.
pub fn npm_check(
    manifests: Option<&[Manifest]>,
    path: &str,
    versions: [&str; 3],
    report: &mut MergeReport,
    style: impl FnOnce() -> ConflictStyle,
    opts: &MergeOptions,
) -> NpmCheck {
    let MergeOutcome::Clean(merged) = &report.outcome else {
        return NpmCheck::Passed;
    };
    let [base, ours, theirs] = versions;
    let found = manifests.and_then(|manifests| {
        let files: Vec<FileVersions> = manifests
            .iter()
            .map(|(path, [base, ours, theirs, merged])| FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            })
            .collect();
        let script = FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        };
        npm_deps::script_missing_imports(&script, &files)
    });
    let Some(found) = found else {
        if matches!(report.strategy, MergeStrategy::Entity) {
            *report = git_line_report(versions, opts);
            return NpmCheck::Unchecked;
        }
        return NpmCheck::Passed;
    };
    if found.is_empty() {
        return NpmCheck::Passed;
    }
    let (merged, blocks) =
        npm_deps::conflict_imports(merged, &found, style(), opts.line.marker_size);
    report.outcome = MergeOutcome::Conflict {
        merged,
        conflicts: blocks.max(1),
    };
    NpmCheck::Broke(found)
}

/// git's line merge, for a file the npm check can't decide.
fn git_line_report([base, ours, theirs]: [&str; 3], opts: &MergeOptions) -> MergeReport {
    let line::LineMerge { text, conflicts } =
        line::merge_lines_with_options(base, ours, theirs, &Default::default(), &opts.line);
    MergeReport {
        outcome: if conflicts == 0 {
            MergeOutcome::Clean(text)
        } else {
            MergeOutcome::Conflict {
                merged: text,
                conflicts,
            }
        },
        strategy: MergeStrategy::Line(FallbackReason::Ambiguous),
        entities: None,
        import_sets: 0,
        line_conflicts: Some(conflicts),
        breaks: 0,
        refused_clean: false,
        config_clash: None,
        config_break: None,
        git_text_taken: false,
    }
}

/// The `package.json` files that govern the script at `path`: those above it
/// and the members of their workspaces, read from `commits` (base, ours,
/// theirs). `None` when they can't be read.
pub fn npm_manifests(repo: &Path, path: &str, commits: &[String; 3]) -> Option<Vec<Manifest>> {
    let mut out = manifest_batch(repo, npm_deps::manifest_paths(path), commits)?;
    let roots: Vec<(&str, npm_deps::Workspace)> = out
        .iter()
        .flat_map(|(path, [base, ours, theirs, _])| {
            [base, ours, theirs]
                .into_iter()
                .filter_map(|text| npm_deps::Workspace::from_manifest(text))
                .map(|workspace| (path.as_str(), workspace))
        })
        .collect();
    if roots.is_empty() {
        return Some(out);
    }
    let mut members = BTreeSet::new();
    for commit in commits {
        for path in package_manifests(repo, commit)? {
            if !out.iter().any(|(p, _)| *p == path)
                && roots.iter().any(|(root, w)| w.includes(root, &path))
            {
                members.insert(path);
            }
        }
    }
    if !members.is_empty() {
        out.extend(manifest_batch(
            repo,
            members.into_iter().collect(),
            commits,
        )?);
    }
    Some(out)
}

/// The manifests at `paths` in one `git cat-file --batch`; one absent from
/// all three commits is left out.
fn manifest_batch(repo: &Path, paths: Vec<String>, commits: &[String; 3]) -> Option<Vec<Manifest>> {
    let specs: Vec<String> = paths
        .iter()
        .flat_map(|p| commits.each_ref().map(|commit| format!("{commit}:{p}")))
        .collect();
    // A name that git cat-file can't read back from one line of input.
    if specs.iter().any(|s| s.contains(char::is_whitespace)) {
        return None;
    }
    let blobs = named_blobs(repo, &specs)?;
    let mut out = Vec::new();
    for (path, specs) in paths.into_iter().zip(specs.chunks_exact(3)) {
        // Not a `remove`: two of the commits can be the same one.
        let text = |i: usize| blobs.get(specs[i].as_str()).cloned().flatten();
        let versions = [text(0), text(1), text(2)];
        if versions.iter().all(Option::is_none) {
            continue;
        }
        let [base, ours, theirs] = versions.map(Option::unwrap_or_default);
        let merged = merged_manifest(&base, &ours, &theirs);
        out.push((path, [base, ours, theirs, merged]));
    }
    Some(out)
}

/// A `package.json` as a merge driver merges it; markers when it conflicts,
/// and `npm_deps` then takes its packages as unknown.
pub fn merged_manifest(base: &str, ours: &str, theirs: &str) -> String {
    if ours == theirs || base == theirs {
        return ours.to_owned();
    }
    if base == ours {
        return theirs.to_owned();
    }
    let opts = MergeOptions::default();
    match crate::merge_files(Path::new("package.json"), base, ours, theirs, &opts) {
        Ok(outcome) => outcome.text().to_owned(),
        Err(_) => {
            line::merge_lines_with_options(base, ours, theirs, &Default::default(), &opts.line).text
        }
    }
}

/// The `package.json` files of commit `rev`, outside `node_modules`. `None` if
/// git fails or a path isn't UTF-8.
fn package_manifests(repo: &Path, rev: &str) -> Option<Vec<String>> {
    let tree = git_bytes(
        repo,
        &[
            "ls-tree",
            "-r",
            "-z",
            "--full-tree",
            "--name-only",
            rev,
            "--",
        ],
    )?;
    Some(
        std::str::from_utf8(&tree)
            .ok()?
            .split_terminator('\0')
            .filter(|p| p.ends_with("/package.json") || *p == "package.json")
            .filter(|p| !p.split('/').any(|part| part == "node_modules"))
            .map(str::to_owned)
            .collect(),
    )
}

/// The blobs that `names` (without whitespace) name, through one
/// `git cat-file --batch`. One that is missing or not UTF-8 maps to `None`,
/// unlike in [`cat_blobs`]; the result is `None` if git fails.
fn named_blobs<'a>(repo: &Path, names: &'a [String]) -> Option<HashMap<&'a str, Option<String>>> {
    let input: String = names.iter().map(|name| format!("{name}\n")).collect();
    let out = cat_file_batch(repo, &input)?;
    let mut rest = &out[..];
    let mut blobs = HashMap::with_capacity(names.len());
    for name in names {
        let nl = rest.iter().position(|&b| b == b'\n')?;
        let header = std::str::from_utf8(rest.get(..nl)?).ok()?;
        rest = rest.get(nl + 1..)?;
        let mut fields = header.split(' ');
        let (Some(_), Some(kind), Some(size)) = (fields.next(), fields.next(), fields.next())
        else {
            blobs.insert(name.as_str(), None); // "<name> missing"
            continue;
        };
        let size: usize = size.parse().ok()?;
        let body = rest.get(..size)?;
        rest = rest.get(size..)?.strip_prefix(b"\n")?;
        let text = std::str::from_utf8(body).ok().filter(|_| kind == "blob");
        blobs.insert(name.as_str(), text.map(str::to_owned));
    }
    Some(blobs)
}

/// The output of `git cat-file --batch` for `input`, one object name a line.
fn cat_file_batch(dir: &Path, input: &str) -> Option<Vec<u8>> {
    let mut child = Command::new("git")
        .current_dir(dir)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let mut stdout = child.stdout.take()?;
    // Write on another thread: git answers as it reads, and a full pipe
    // would otherwise block both sides.
    let (wrote, out) = std::thread::scope(|s| {
        let writer = s.spawn(move || stdin.write_all(input.as_bytes()).is_ok());
        let mut out = Vec::new();
        let read = stdout.read_to_end(&mut out).is_ok();
        (writer.join().unwrap_or(false), read.then_some(out))
    });
    let status = child.wait().ok()?;
    out.filter(|_| wrote && status.success())
}

/// The output of a git command that must succeed.
fn git_bytes(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

/// [`git_bytes`] as text, whatever isn't UTF-8 replaced.
fn git(dir: &Path, args: &[&str]) -> Option<String> {
    git_bytes(dir, args).map(|out| String::from_utf8_lossy(&out).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::refactor::SigChange;

    fn rename(symbol: &str, to: &str) -> Op {
        Op::Rename {
            file: "src/lib.ts".into(),
            symbol: symbol.into(),
            to: to.into(),
            via: Vec::new(),
        }
    }

    fn add_ctx(symbol: &str) -> Op {
        Op::Signature {
            file: "src/lib.ts".into(),
            symbol: symbol.into(),
            changes: vec![SigChange::Add {
                index: 0,
                param: "ctx: Ctx".into(),
                arg: "ctx".into(),
            }],
            via: Vec::new(),
        }
    }

    #[test]
    fn parse_batch_reads_each_blob() {
        let out = b"aaa blob 5\nhello\nbbb blob 0\n\nccc blob 3\na\nb\n";
        assert_eq!(
            parse_batch(out, 3),
            Some(vec!["hello".to_string(), String::new(), "a\nb".to_string()])
        );
        assert_eq!(parse_batch(b"", 0), Some(Vec::new()));
        // A missing object, or output cut short: nothing.
        assert_eq!(parse_batch(b"aaa missing\n", 1), None);
        assert_eq!(parse_batch(b"aaa blob 9\nshort\n", 1), None);
    }

    #[test]
    fn parse_batch_rejects_shifted_cut_and_huge() {
        let cases: [(&str, &[u8], usize); 3] = [
            ("size overflows", b"aaa blob 18446744073709551615\nx\n", 1),
            ("size one too big", b"aaa blob 6\nhello\nbbb blob 0\n\n", 2),
            ("cut between two objects", b"aaa blob 1\nx\n", 2),
        ];
        for (name, out, n) in cases {
            assert_eq!(parse_batch(out, n), None, "{name}");
        }
    }

    #[test]
    fn reads_the_replay_switch() {
        for off in ["0", "false", "off", "no", " OFF\n", "False"] {
            assert!(replay_disabled(Some(off)), "{off:?}");
        }
        for on in [None, Some(""), Some("1"), Some("true"), Some("00")] {
            assert!(!replay_disabled(on), "{on:?}");
        }
    }

    /// Outside a repository git fails: no manifests, never an error.
    #[test]
    fn manifests_at_falls_back_to_none() {
        let dir = std::env::temp_dir();
        let m = manifests_at(&dir, "0000000000000000000000000000000000000000");
        let op = rename("foo", "bar");
        // Behaves as no manifests: a relative import is still followed.
        let src = "import { foo } from './lib';\nfoo(1);\n";
        assert_eq!(
            refactor::apply_to_file_in(&op, "src/app.ts", src, &m).unwrap(),
            refactor::apply_to_file(&op, "src/app.ts", src).unwrap()
        );
    }

    #[test]
    fn chain_follows_the_name_through_renames() {
        let ops = [
            add_ctx("other"),
            rename("foo", "bar"),
            add_ctx("bar"),
            rename("baz", "qux"),
        ];
        let got: Vec<String> = chain(&ops, "foo").iter().map(|o| o.summary()).collect();
        assert_eq!(got, [ops[1].summary(), ops[2].summary()]);
        assert!(chain(&ops, "nope").is_empty());
    }

    /// (case, current, recording side's version, op, Ok(new text) or Err).
    type Case<'a> = (
        &'a str,
        &'a str,
        &'a str,
        &'a Op,
        Result<Option<&'a str>, ()>,
    );

    #[test]
    fn fix_text_is_exact_or_refuses() {
        const NEW_CALLER: &str = "import { foo } from './lib';\nfoo(1);\n";
        const ADAPTED: &str = "import { foo } from './lib';\nfoo(ctx, 1);\n";
        const SHADOW: &str =
            "import { foo } from './lib';\nfoo(1);\nfunction g(foo: number) {\n  return foo;\n}\n";
        let r = rename("foo", "bar");
        let s = add_ctx("foo");
        let cases: &[Case] = &[
            (
                "rename onto a new caller",
                NEW_CALLER,
                "",
                &r,
                Ok(Some("import { bar } from './lib';\nbar(1);\n")),
            ),
            (
                "signature onto a file the recorder never had",
                NEW_CALLER,
                "",
                &s,
                Ok(Some(ADAPTED)),
            ),
            // The recorder already adapted calls in this file: the merged
            // file may mix old and new calls, so refuse.
            (
                "signature where the recorder has calls",
                ADAPTED,
                ADAPTED,
                &s,
                Err(()),
            ),
            ("the op refuses (shadowed)", SHADOW, "", &r, Err(())),
            (
                "nothing to rewrite",
                "export const x = 1;\n",
                "",
                &r,
                Ok(None),
            ),
        ];
        for (name, current, recorder, op, want) in cases {
            let got = fix_text("src/app.ts", current, recorder, &[*op]);
            match (want, got) {
                (Ok(w), Ok(g)) => assert_eq!(g.map(|(t, _)| t).as_deref(), *w, "{name}"),
                (Err(()), Err(_)) => {}
                (_, g) => panic!("{name}: {g:?}"),
            }
        }
    }
}

/// Property tests. The expected results come from the generator's own model
/// (the blobs it encoded, the symbol behind each operation), never from the
/// code under test.
#[cfg(test)]
mod proptests {
    use super::*;
    use crate::refactor::SigChange;
    use proptest::{
        collection::vec,
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: env.cases.max(256),
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    /// How often each interesting case came up, so no test passes vacuously.
    #[derive(Default)]
    struct Counts(RefCell<BTreeMap<String, usize>>);

    impl Counts {
        fn hit_if(&self, cond: bool, name: &str) {
            if cond {
                *self.0.borrow_mut().entry(name.to_string()).or_default() += 1;
            }
        }

        fn at_least(&self, floor: usize, names: &[&str]) {
            let counts = self.0.borrow();
            for name in names {
                let n = counts.get(*name).copied().unwrap_or(0);
                assert!(n >= floor, "{name}: {n} < {floor} in {counts:?}");
            }
        }
    }

    // --- `git cat-file --batch` output ---

    const OID: &str = "0123456789abcdef0123456789abcdef01234567";

    /// A blob's bytes; `None` for a missing object.
    type Entry = Option<Vec<u8>>;

    fn blob() -> impl Strategy<Value = Vec<u8>> {
        let piece = prop_oneof![
            Just(b"\n".to_vec()),
            Just(b"\0".to_vec()),
            Just(b"{ \"paths\": {} }".to_vec()),
            Just(vec![0xff, 0xc3]),
            Just(format!("{OID} blob 3\nabc\n").into_bytes()),
            Just(format!("{OID} missing\n").into_bytes()),
            vec(any::<u8>(), 1..8),
        ];
        vec(piece, 0..6).prop_map(|p| p.concat())
    }

    fn batch() -> impl Strategy<Value = Vec<Entry>> {
        vec(
            prop_oneof![9 => blob().prop_map(Some), 1 => Just(None)],
            0..6,
        )
    }

    /// One object as git prints it, with `size` in the header.
    fn encode_sized(blob: &[u8], size: usize) -> Vec<u8> {
        [format!("{OID} blob {size}\n").as_bytes(), blob, b"\n"].concat()
    }

    fn encode(entry: &Entry) -> Vec<u8> {
        match entry {
            Some(b) => encode_sized(b, b.len()),
            None => format!("{OID} missing\n").into_bytes(),
        }
    }

    #[test]
    fn parse_batch_is_exact_or_nothing() {
        let counts = Counts::default();
        let input = (
            batch(),
            any::<Index>(),
            any::<Index>(),
            vec(any::<u8>(), 1..12),
        );
        TestRunner::new(config())
            .run(&input, |(entries, cut, which, tail)| {
                let n = entries.len();
                let parts: Vec<Vec<u8>> = entries.iter().map(encode).collect();
                let out = parts.concat();
                // Lossy decoding is intended.
                let want: Option<Vec<String>> = entries
                    .iter()
                    .map(|e| e.as_ref().map(|b| String::from_utf8_lossy(b).into_owned()))
                    .collect();
                prop_assert_eq!(parse_batch(&out, n), want);

                let blobs: Vec<&Vec<u8>> = entries.iter().flatten().collect();
                counts.hit_if(blobs.len() < n, "missing");
                let has = |f: &dyn Fn(&[u8]) -> bool| blobs.iter().any(|b| f(b));
                counts.hit_if(has(&|b| b.is_empty()), "empty");
                counts.hit_if(has(&|b| b.contains(&b'\n')), "newline");
                counts.hit_if(has(&|b| b.contains(&0)), "NUL");
                counts.hit_if(
                    has(&|b| b.windows(OID.len()).any(|w| w == OID.as_bytes())),
                    "look-alike",
                );
                counts.hit_if(has(&|b| std::str::from_utf8(b).is_err()), "invalid UTF-8");
                if n == 0 || blobs.len() < n {
                    return Ok(());
                }
                counts.hit_if(n >= 2, "2+ blobs");

                let cut = cut.index(out.len());
                prop_assert_eq!(parse_batch(&out[..cut], n), None, "cut at {}", cut);
                let mut end = 0;
                for part in &parts {
                    prop_assert_eq!(parse_batch(&out[..end], n), None, "cut at {}", end);
                    counts.hit_if(end > 0, "boundary cut");
                    end += part.len();
                }
                let long = [&out[..], &tail].concat();
                prop_assert_eq!(parse_batch(&long, n), None, "tail");
                prop_assert_eq!(parse_batch(&[&out[..], &parts[0]].concat(), n), None);

                // Other wrong sizes may line up with a header look-alike.
                let i = which.index(n);
                let len = blobs[i].len();
                for size in [Some(len + 1), len.checked_sub(1), Some(usize::MAX)] {
                    let Some(size) = size else { continue };
                    let mut parts = parts.clone();
                    parts[i] = encode_sized(blobs[i], size);
                    prop_assert_eq!(parse_batch(&parts.concat(), n), None, "size {}", size);
                }
                Ok(())
            })
            .unwrap();
        counts.at_least(
            20,
            &[
                "empty",
                "newline",
                "NUL",
                "look-alike",
                "invalid UTF-8",
                "missing",
                "boundary cut",
                "2+ blobs",
            ],
        );
    }

    // --- Operations on symbols whose names change ---

    /// The symbols by id: file and first name.
    const SYMBOLS: [(&str, &str); 5] = [
        ("src/lib.ts", "alpha"),
        ("src/lib.ts", "beta"),
        ("src/lib.ts", "gamma"),
        ("src/util.ts", "alpha"),
        ("src/util.ts", "beta"),
    ];
    const NAMES: [&str; 5] = ["alpha", "beta", "gamma", "delta", "eps"];
    /// Only a swap uses it, and gives it up again, so it is always free. A swap
    /// also keeps it out of `Sim::before`, so `Step::Back` can't return to it.
    const SWAP_NAME: &str = "swap_tmp";

    #[derive(Debug, Clone)]
    enum Step {
        Sig(usize),
        Rename(usize, &'static str),
        /// Back to the name before the last rename.
        Back(usize),
        Swap(usize, usize),
    }

    fn steps() -> impl Strategy<Value = Vec<Step>> {
        let id = 0..SYMBOLS.len();
        let step = prop_oneof![
            2 => id.clone().prop_map(Step::Sig),
            4 => (id.clone(), select(&NAMES[..])).prop_map(|(i, n)| Step::Rename(i, n)),
            2 => id.clone().prop_map(Step::Back),
            1 => (id.clone(), id).prop_map(|(i, j)| Step::Swap(i, j)),
        ];
        vec(step, 0..14)
    }

    fn rename(file: &str, symbol: &str, to: &str) -> Op {
        Op::Rename {
            file: file.into(),
            symbol: symbol.into(),
            to: to.into(),
            via: Vec::new(),
        }
    }

    /// Plays steps on the symbols. Two symbols of one file never share a name.
    struct Sim {
        name: [&'static str; 5],
        before: [Option<&'static str>; 5],
        ops: Vec<Op>,
        /// Per operation, the symbol's id and its name at that time.
        log: Vec<(usize, &'static str)>,
        went_back: bool,
        swapped: bool,
    }

    impl Sim {
        fn run(steps: &[Step]) -> Sim {
            let mut sim = Sim {
                name: SYMBOLS.map(|(_, name)| name),
                before: [None; 5],
                ops: Vec::new(),
                log: Vec::new(),
                went_back: false,
                swapped: false,
            };
            for step in steps {
                match *step {
                    Step::Sig(id) => sim.sig(id),
                    Step::Rename(id, to) => {
                        sim.rename_or_sig(id, to);
                    }
                    Step::Back(id) => match sim.before[id] {
                        Some(to) => sim.went_back |= sim.rename_or_sig(id, to),
                        None => sim.sig(id),
                    },
                    Step::Swap(i, j) if i != j && SYMBOLS[i].0 == SYMBOLS[j].0 => {
                        let (a, b) = (sim.name[i], sim.name[j]);
                        sim.rename(i, SWAP_NAME);
                        sim.rename(j, a);
                        sim.rename(i, b);
                        sim.before[i] = Some(a);
                        sim.swapped = true;
                    }
                    Step::Swap(i, _) => sim.sig(i),
                }
            }
            sim
        }

        fn sig(&mut self, id: usize) {
            self.log.push((id, self.name[id]));
            self.ops.push(Op::Signature {
                file: SYMBOLS[id].0.into(),
                symbol: self.name[id].into(),
                changes: vec![SigChange::Add {
                    index: 0,
                    param: "ctx: Ctx".into(),
                    arg: "ctx".into(),
                }],
                via: Vec::new(),
            });
        }

        fn rename(&mut self, id: usize, to: &'static str) {
            assert!(!self.taken(id, to), "{to} is taken: {:?}", self.ops);
            let from = self.name[id];
            self.log.push((id, from));
            self.ops.push(rename(SYMBOLS[id].0, from, to));
            self.before[id] = Some(from);
            self.name[id] = to;
        }

        /// Whether it renamed: a name taken in the file gives a signature
        /// change instead.
        fn rename_or_sig(&mut self, id: usize, to: &'static str) -> bool {
            let taken = self.taken(id, to);
            if taken {
                self.sig(id);
            } else {
                self.rename(id, to);
            }
            !taken
        }

        /// Whether a symbol in `id`'s file, itself included, has this name.
        fn taken(&self, id: usize, name: &str) -> bool {
            let file = SYMBOLS[id].0;
            (0..SYMBOLS.len()).any(|o| SYMBOLS[o].0 == file && self.name[o] == name)
        }
    }

    #[test]
    fn back_after_a_swap_returns_to_the_name_before_it() {
        // Shrunk cases where the simulator went back to `SWAP_NAME`.
        for (i, j, k) in [(1, 2, 0), (2, 0, 0)] {
            let mut steps = vec![Step::Swap(i, j), Step::Back(i)];
            assert_eq!(Sim::run(&steps).name[i], SYMBOLS[j].1);
            steps.extend([Step::Swap(i, k), Step::Swap(k, i)]);
            assert!(!Sim::run(&steps).name.contains(&SWAP_NAME));
        }
    }

    /// Where each operation of a chain is in `ops`: by address, since equal
    /// operations can repeat.
    fn indices(ops: &[Op], chain: &[&Op]) -> Vec<usize> {
        chain
            .iter()
            .map(|c| ops.iter().position(|o| std::ptr::eq(o, *c)).unwrap())
            .collect()
    }

    #[test]
    fn chain_equals_name_model() {
        let counts = Counts::default();
        TestRunner::new(config())
            .run(&steps(), |steps| {
                let sim = Sim::run(&steps);
                counts.hit_if(sim.went_back, "return to an old name");
                counts.hit_if(sim.swapped, "swap");
                for name in NAMES.into_iter().chain([SWAP_NAME, "absent"]) {
                    // The first operation on the name picks the symbol, and
                    // with it the file.
                    let first = sim.log.iter().position(|(_, n)| *n == name);
                    let want: Vec<usize> = match first {
                        Some(f) => (f..sim.log.len())
                            .filter(|&i| sim.log[i].0 == sim.log[f].0)
                            .collect(),
                        None => Vec::new(),
                    };
                    let got = indices(&sim.ops, &chain(&sim.ops, name));
                    prop_assert_eq!(&got, &want, "{} in {:?}", name, sim.ops);

                    let renames = want
                        .iter()
                        .filter(|&&i| matches!(sim.ops[i], Op::Rename { .. }))
                        .count();
                    counts.hit_if(renames >= 2, "chain of 2+ renames");
                    counts.hit_if(want.is_empty() && !sim.ops.is_empty(), "empty result");
                    let in_file = |file| {
                        let mut log = sim.log.iter();
                        log.any(|(id, n)| *n == name && SYMBOLS[*id].0 == file)
                    };
                    counts.hit_if(
                        in_file("src/lib.ts") && in_file("src/util.ts"),
                        "same name in both files",
                    );
                }
                Ok(())
            })
            .unwrap();
        counts.at_least(
            20,
            &[
                "chain of 2+ renames",
                "return to an old name",
                "swap",
                "same name in both files",
                "empty result",
            ],
        );
    }

    // --- Rewriting text ---

    /// Text that names symbols but never imports them from `./lib` or
    /// `./util`.
    fn unrelated_text() -> impl Strategy<Value = String> {
        let snippet = (0..7usize, select(&NAMES[..])).prop_map(|(kind, name)| match kind {
            0 => format!("import {{ {name} }} from './other';\n{name}(1);\n"),
            1 => format!("// {name} comes from './lib'\n"),
            2 => format!("log(\"import {{ {name} }} from './lib'\");\n"),
            3 => format!("function {name}(a: number) {{\n  return a;\n}}\n"),
            4 => format!("log('{name}');\r\nlog(2);\r\n"),
            5 => format!("const é = '日本 {name}';\n"),
            _ => "export const x = 1;\n".to_string(),
        });
        (vec(snippet, 0..5), any::<bool>()).prop_map(|(snippets, newline)| {
            let text = snippets.concat();
            match newline {
                true => text,
                false => text.trim_end().to_string(),
            }
        })
    }

    #[test]
    fn fix_text_without_a_match_changes_nothing() {
        let counts = Counts::default();
        let input = (
            steps(),
            unrelated_text(),
            unrelated_text(),
            select(&NAMES[..]),
        );
        TestRunner::new(config())
            .run(&input, |(steps, current, recorder, name)| {
                let ops = Sim::run(&steps).ops;
                let refs: Vec<&Op> = ops.iter().collect();
                let caller = |n: &str| format!("import {{ {n} }} from './lib';\n{n}(1);\n");

                let got = fix_text("src/app.ts", &current, &recorder, &refs);
                prop_assert_eq!(got, Ok(None), "{:?}", ops);
                let got = fix_text("src/app.ts", &caller(name), &recorder, &[]);
                prop_assert_eq!(got, Ok(None), "no operations");
                let got = fix_text("README.md", &caller(name), &recorder, &refs);
                prop_assert_eq!(got, Ok(None), "not a source file");

                // Control: one that matches does rewrite.
                let op = rename("src/lib.ts", name, "fresh");
                let got = fix_text("src/app.ts", &caller(name), "", &[&op]);
                let want = (caller("fresh"), vec![op.summary()]);
                prop_assert_eq!(got, Ok(Some(want)), "control");

                counts.hit_if(!ops.is_empty(), "operations");
                counts.hit_if(
                    ops.iter().any(|o| current.contains(o.symbol())),
                    "text names a symbol",
                );
                counts.hit_if(true, "control rewritten");
                Ok(())
            })
            .unwrap();
        counts.at_least(
            20,
            &["operations", "text names a symbol", "control rewritten"],
        );
    }

    // --- Garbage ---

    /// Damage to a text or to batch output.
    #[derive(Debug, Clone)]
    enum Damage {
        Cut(Index),
        Insert(Index, Vec<u8>),
        Replace(Vec<u8>),
    }

    fn damage() -> impl Strategy<Value = Damage> {
        prop_oneof![
            any::<Index>().prop_map(Damage::Cut),
            (any::<Index>(), vec(any::<u8>(), 1..8)).prop_map(|(i, b)| Damage::Insert(i, b)),
            vec(any::<u8>(), 0..60).prop_map(Damage::Replace),
        ]
    }

    impl Damage {
        fn apply(&self, bytes: &[u8]) -> Vec<u8> {
            let at = |i: &Index| i.index(bytes.len() + 1);
            match self {
                Damage::Cut(i) => bytes[..at(i)].to_vec(),
                Damage::Insert(i, new) => {
                    let (a, b) = bytes.split_at(at(i));
                    [a, new, b].concat()
                }
                Damage::Replace(new) => new.clone(),
            }
        }
    }

    fn garbage_op() -> impl Strategy<Value = Op> {
        let name = || {
            prop_oneof![
                4 => select(&["foo", "bar", "baz"][..]).prop_map(str::to_string),
                1 => select(&["", "a b", "é", "1x", "foo("][..]).prop_map(str::to_string),
            ]
        };
        let file = select(
            &[
                "src/lib.ts",
                "pkg/lib.py",
                "pkg/lib.go",
                "src/lib.rs",
                "",
                "../up.ts",
            ][..],
        );
        let change = prop_oneof![
            (0..4usize, select(&["ctx", "ctx: Ctx", "c int", ")"][..])).prop_map(|(index, p)| {
                SigChange::Add {
                    index,
                    param: p.into(),
                    arg: "ctx".into(),
                }
            }),
            (0..4usize).prop_map(|index| SigChange::Remove { index, name: None }),
            (0..4usize, 0..4usize).prop_map(|(from, to)| SigChange::Move { from, to }),
        ];
        (file, name(), name(), vec(change, 0..3), any::<bool>()).prop_map(
            |(file, symbol, to, changes, is_rename)| match is_rename {
                true => rename(file, &symbol, &to),
                false => Op::Signature {
                    file: file.into(),
                    symbol,
                    changes,
                    via: Vec::new(),
                },
            },
        )
    }

    /// A path, and a text there that calls `foo` from the `lib` next to it.
    const CALLERS: [(&str, &str); 5] = [
        (
            "src/app.ts",
            "import { foo } from './lib';\nexport function k() {\n  return foo(1, foo(2, 3));\n}\n",
        ),
        (
            "pkg/app.py",
            "from .lib import foo\n\ndef k():\n    return foo(1, foo(2, 3))\n",
        ),
        (
            "pkg/app.go",
            "package pkg\n\nfunc k() int {\n\treturn foo(1, foo(2, 3))\n}\n",
        ),
        (
            "src/app.rs",
            "use crate::foo;\n\nfn k() -> u8 {\n    foo(1, foo(2, 3))\n}\n",
        ),
        ("README.md", "Call `foo(1)`.\n"),
    ];

    #[test]
    fn garbage_never_panics() {
        let counts = Counts::default();
        let input = (
            (batch(), damage(), 0..6usize),
            vec(garbage_op(), 0..6),
            select(&CALLERS[..]),
            proptest::option::of(damage()),
            proptest::option::of(damage()),
        );
        TestRunner::new(config())
            .run(&input, |((entries, hurt, n), ops, caller, cur, rec)| {
                let whole: Vec<u8> = entries.iter().flat_map(encode).collect();
                let bad = hurt.apply(&whole);
                counts.hit_if(bad != whole, "damaged batches");
                for n in [n, entries.len()] {
                    if let Some(texts) = parse_batch(&bad, n) {
                        prop_assert_eq!(texts.len(), n);
                    }
                }

                for symbol in ["foo", "bar", "", "absent"] {
                    let got = chain(&ops, symbol);
                    let at = indices(&ops, &got);
                    prop_assert!(at.windows(2).all(|w| w[0] < w[1]), "{:?}", at);
                    let mut name = symbol;
                    for op in got {
                        prop_assert_eq!(op.symbol(), name);
                        name = op.result_name();
                    }
                }

                let (path, text) = caller;
                let hurt = |d: &Option<Damage>, text: &str| match d {
                    Some(d) => String::from_utf8_lossy(&d.apply(text.as_bytes())).into_owned(),
                    None => text.to_string(),
                };
                let current = hurt(&cur, text);
                let refs: Vec<&Op> = ops.iter().collect();
                // An empty recorder refuses nothing, so operations get to
                // `current` too.
                for recorder in [String::new(), hurt(&rec, text)] {
                    let got = fix_text(path, &current, &recorder, &refs);
                    if let Ok(Some((t, _))) = &got {
                        prop_assert_ne!(t, &current);
                    }
                    counts.hit_if(matches!(got, Ok(Some(_))), "rewritten");
                }
                counts.hit_if(
                    refactor::is_supported_path(path) && !ops.is_empty(),
                    "fix_text with operations",
                );
                Ok(())
            })
            .unwrap();
        counts.at_least(20, &["damaged batches", "fix_text with operations"]);
        counts.at_least(1, &["rewritten"]);
    }
}

/// The parts that read commits, on real repositories.
#[cfg(test)]
mod repo_tests {
    use super::*;
    use crate::merge::merge_files_report;
    use crate::queue::git::Git;
    use crate::refactor::SigChange;
    use crate::test_support::TempDir;

    type Files<'a> = &'a [(&'a str, &'a [u8])];

    struct Repo {
        dir: TempDir,
        git: Git,
    }

    impl Repo {
        fn new() -> Repo {
            let dir = TempDir::new("driver");
            let git = Git {
                repo: dir.path().to_path_buf(),
            };
            git.run(&["init", "-q", "-b", "main"]).unwrap();
            Repo { dir, git }
        }

        /// A commit on `parent` that writes `files`.
        fn commit(&self, parent: Option<&str>, files: Files, message: &str) -> String {
            if let Some(parent) = parent {
                self.git
                    .run(&["checkout", "-q", "--detach", parent])
                    .unwrap();
            }
            for (path, text) in files {
                let path = self.dir.path().join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            self.git.run(&["add", "-A"]).unwrap();
            self.git
                .run(&["commit", "-q", "--allow-empty", "-m", message])
                .unwrap();
            self.git.commit("HEAD").unwrap()
        }
    }

    const WITH: &[u8] = b"{\n  \"dependencies\": {\n    \"left-pad\": \"1.0.0\"\n  }\n}\n";
    const WITHOUT: &[u8] = b"{\n  \"dependencies\": {}\n}\n";
    const APP: &str = "export function a() {\n  return 1;\n}\n";

    #[test]
    fn npm_breaks_reads_the_commits() {
        const ROOT_WITH: &[u8] =
            b"{\"workspaces\": [\"pkg\"], \"dependencies\": {\"left-pad\": \"1.0.0\"}}\n";
        #[derive(Debug, PartialEq)]
        enum Want {
            Clean,
            ImportConflict,
            LineMerge,
        }
        use Want::*;
        // (name, script, manifests of the base, those that theirs changes)
        let cases: [(&str, &str, Files, Files, Want); 6] = [
            (
                "the dependency is removed",
                "src/app.ts",
                &[("package.json", WITH)],
                &[("package.json", WITHOUT)],
                ImportConflict,
            ),
            (
                "it is still declared",
                "src/app.ts",
                &[("package.json", WITH)],
                &[],
                Clean,
            ),
            (
                "a workspace root declares it",
                "pkg/app.ts",
                &[("package.json", ROOT_WITH), ("pkg/package.json", WITH)],
                &[("pkg/package.json", WITHOUT)],
                Clean,
            ),
            (
                "git cat-file can't name the manifest",
                "a b/app.ts",
                &[("package.json", WITH)],
                &[],
                LineMerge,
            ),
            (
                "a manifest that isn't UTF-8 declares nothing",
                "src/app.ts",
                &[("package.json", WITH)],
                &[(
                    "package.json",
                    b"{\"dependencies\": {\"left-pad\": \"\xff\"}}\n",
                )],
                ImportConflict,
            ),
            ("no manifest at all", "src/app.ts", &[], &[], Clean),
        ];
        // Both sides add a function in one place: only an entity merge is clean.
        let ours_text = format!(
            "import pad from 'left-pad';\n\n{APP}\nexport function b() {{\n  return pad(1);\n}}\n"
        );
        let theirs_text = format!("{APP}\nexport function c() {{\n  return 3;\n}}\n");
        for (name, path, base_manifests, theirs_manifests, want) in cases {
            let repo = Repo::new();
            let with = |text: &'static str, more: Files<'static>| {
                [&[(path, text.as_bytes())], more].concat()
            };
            let base = repo.commit(None, &with(APP, base_manifests), "base");
            let ours = repo.commit(Some(&base), &[(path, ours_text.as_bytes())], "ours");
            let theirs = repo.commit(Some(&base), theirs_manifests, "theirs");
            let commits = [base, ours, theirs];

            let versions = [APP, &ours_text, &theirs_text];
            let opts = MergeOptions::default();
            let [b, o, t] = versions;
            assert!(npm_deps::may_add_package_import(path, b, o, t), "{name}");
            let mut report = merge_files_report(Path::new(path), b, o, t, &opts).unwrap();
            assert_eq!(report.outcome.conflicts(), 0, "{name}");
            let manifests = npm_manifests(&repo.dir, path, &commits);
            assert_eq!(manifests.is_none(), want == LineMerge, "{name}");
            let style = ConflictStyle::default;
            let broke = npm_breaks(
                manifests.as_deref(),
                path,
                versions,
                &mut report,
                style,
                &opts,
            );

            assert_eq!(broke, want == ImportConflict, "{name}: {report:#?}");
            let line = matches!(report.strategy, MergeStrategy::Line(_));
            assert_eq!(line, want == LineMerge, "{name}: {report:#?}");
            let clean = matches!(report.outcome, MergeOutcome::Clean(_));
            assert_eq!(clean, want == Clean, "{name}: {report:#?}");
            let text = report.outcome.text();
            let marked = text.contains("<<<<<<< ours\nimport pad from 'left-pad';\n=======");
            assert_eq!(marked, want == ImportConflict, "{name}: {text}");
        }
    }

    #[test]
    fn npm_breaks_leaves_a_conflict_alone() {
        for conflicts in [0, 2] {
            let mut report = git_line_report(["", "", ""], &MergeOptions::default());
            report.strategy = MergeStrategy::Entity;
            report.outcome = MergeOutcome::Conflict {
                merged: "as it was".into(),
                conflicts,
            };
            let style = || panic!("not needed");
            let opts = MergeOptions::default();
            let versions = ["", "import a from 'a';\n", ""];
            assert!(!npm_breaks(
                None,
                "a.ts",
                versions,
                &mut report,
                style,
                &opts
            ));
            assert_eq!(report.outcome.text(), "as it was");
            assert_eq!(report.outcome.conflicts(), conflicts);
        }
    }

    const LIB: &str = "export function foo(x: number) {\n  return x;\n}\n";

    fn op(signature: bool) -> Op {
        let (file, symbol, via) = ("src/lib.ts".into(), "foo".into(), Vec::new());
        if signature {
            let changes = vec![SigChange::Add {
                index: 0,
                param: "ctx: number".into(),
                arg: "0".into(),
            }];
            Op::Signature {
                file,
                symbol,
                changes,
                via,
            }
        } else {
            let to = "bar".into();
            Op::Rename {
                file,
                symbol,
                to,
                via,
            }
        }
    }

    #[test]
    fn replays_what_either_side_recorded() {
        const PATH: &str = "src/app.ts";
        let app = "import { foo } from './lib';\n\nexport function a() {\n  return foo(1);\n}\n";
        let more = format!("{app}\nexport function b() {{\n  return foo(2);\n}}\n");
        let edit = |signature, text: &str| match signature {
            true => text
                .replace("foo(x", "foo(ctx: number, x")
                .replace("foo(1", "foo(0, 1")
                .replace("foo(2", "foo(0, 2"),
            false => text.replace("foo", "bar"),
        };
        for signature in [false, true] {
            for ours_records in [false, true] {
                let name = format!("signature: {signature}, ours records: {ours_records}");
                let repo = Repo::new();
                let files = [("src/lib.ts", LIB.as_bytes()), (PATH, app.as_bytes())];
                let base = repo.commit(None, &files, "base");
                let (lib, changed) = (edit(signature, LIB), edit(signature, app));
                let message = format!("refactor\n\n{}\n", trailer::format(&op(signature)));
                let files = [("src/lib.ts", lib.as_bytes()), (PATH, changed.as_bytes())];
                let recorder = repo.commit(Some(&base), &files, &message);
                let caller = repo.commit(Some(&base), &[(PATH, more.as_bytes())], "caller");

                let mut commits = [&caller, &recorder];
                let mut texts = [more.as_str(), &changed];
                if ours_records {
                    commits.reverse();
                    texts.reverse();
                }
                let replay = Replay::read(&repo.dir, &base, commits[0], commits[1]);
                let replay = replay.unwrap_or_else(|| panic!("{name}"));
                let p = replay.prepare(PATH, app, texts[0], texts[1]);
                let p = p.unwrap_or_else(|| panic!("{name}"));
                assert_eq!(p.replayed.len(), 1, "{name}");
                let opts = MergeOptions::default();
                let merged =
                    crate::merge_files(Path::new(PATH), &p.base, &p.ours, &p.theirs, &opts);
                let want = MergeOutcome::Clean(edit(signature, &more));
                assert_eq!(merged.unwrap(), want, "{name}");

                // Nothing to replay: no difference, or no source file.
                assert!(replay.prepare(PATH, app, app, texts[1]).is_none());
                assert!(replay.prepare("a.txt", app, texts[0], texts[1]).is_none());
                assert!(Replay::read(&repo.dir, &base, &caller, &caller).is_none());
            }
        }
    }

    #[test]
    fn no_replay_with_two_merge_bases() {
        let repo = Repo::new();
        let base = repo.commit(None, &[("src/lib.ts", LIB.as_bytes())], "base");
        let message = format!("refactor\n\n{}\n", trailer::format(&op(false)));
        let (one, two) = (
            repo.commit(Some(&base), &[], &message),
            repo.commit(Some(&base), &[], "two"),
        );
        assert!(Replay::read(&repo.dir, &base, &one, &two).is_some());
        let cross = |p: &str, q: &str| {
            let tree = format!("{p}^{{tree}}");
            let args = ["commit-tree", &tree, "-p", p, "-p", q, "-m", "cross"];
            repo.git.run(&args).unwrap().trim().to_string()
        };
        let sides = [cross(&one, &two), cross(&two, &one)];
        let [a, b] = sides
            .each_ref()
            .map(|c| repo.commit(Some(c), &[], &message));
        // Both recorded something since either base.
        assert!(!recorded(&repo.dir, &one, &a).unwrap().is_empty());
        assert!(Replay::read(&repo.dir, &one, &a, &b).is_none());
    }
}
