//! Merge-driver side of refactor replay: find the `Yonk-Refactor:`
//! operations each side of the merge in progress recorded since the merge
//! base, and hand them to [`yonk_core::refactor::replay`].
//!
//! Best effort and cheap: only `git merge` (which names the commit it merges
//! in a `GITHEAD_<oid>` variable) replays; a rebase, cherry-pick or forge
//! merge doesn't, and `yonk check` still flags what's left, which
//! `yonk check --fix` repairs ([`chain`], [`fix_text`]). The operations
//! are read with git (a `merge-base` and two `log`s, which walk history and
//! can take most of a driver call in a large repository), once per merge:
//! the first file's call saves the answers for the others
//! ([`MergeFacts`]; not in a dry run). When either side recorded operations,
//! the manifests of the base, ours and theirs (`tsconfig.json`,
//! `Cargo.toml`, `go.mod`; [`manifests_at`]) are read from their commits too,
//! so callers that import through a path alias, a crate name or a Go module
//! path are rewritten as `yonk refactor` would have.
//! `YONK_REPLAY=0` turns replay off.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use yonk_core::refactor::{self, replay, trailer, Manifests, Op, SourceFile};
use yonk_core::{provenance, stats};

use crate::merge_facts::MergeFacts;

/// Set to `0`, `false`, `off` or `no` to disable replay.
pub const ENV_DISABLE: &str = "YONK_REPLAY";

/// Recorded operations of both sides, oldest first.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SideOps {
    pub ours: Vec<Op>,
    pub theirs: Vec<Op>,
}

/// The texts to merge for `logical` (repo-relative path), replaying what
/// the other side recorded; `None` to merge the originals. `write`: save
/// what git answered for the merge's other files (not in a dry run).
pub fn prepare(logical: &Path, b: &str, o: &str, t: &str, write: bool) -> Option<replay::Prepared> {
    let path = logical.to_str()?.replace('\\', "/");
    if b == o || b == t || !refactor::is_supported_path(&path) || disabled() {
        return None;
    }
    let (dir, ours, theirs) = merge_in_progress()?;
    let mut facts = MergeFacts::open(write);
    let base = facts.base(|| merge_base(&dir, &ours, &theirs))?;
    let revs = Revs { base, ours, theirs };
    let ops = facts.ops(|| collect_from(&dir, &revs))?;
    if ops.ours.is_empty() && ops.theirs.is_empty() {
        return None;
    }
    let manifests = replay::SideManifests {
        base: manifests_at(&dir, &revs.base),
        ours: manifests_at(&dir, &revs.ours),
        theirs: manifests_at(&dir, &revs.theirs),
    };
    let p = replay::prepare_in(&path, b, o, t, &ops.ours, &ops.theirs, &manifests)?;
    for s in &p.replayed {
        eprintln!("yonk merge: {path}: replayed recorded refactor ({s})");
    }
    Some(p)
}

fn disabled() -> bool {
    std::env::var(ENV_DISABLE)
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "off" | "no"
            )
        })
        .unwrap_or(false)
}

/// The commits of a merge: the merge base and both sides.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Revs {
    base: String,
    ours: String,
    theirs: String,
}

/// The repository directory of the `git merge` in progress, and the commits
/// of ours and theirs.
fn merge_in_progress() -> Option<(PathBuf, String, String)> {
    let theirs = merging_from_env()?;
    let cwd = std::env::current_dir().ok()?;
    let env = |k| std::env::var_os(k).map(PathBuf::from);
    let git_dir_env = env("GIT_DIR");
    let common = stats::find_git_common_dir(
        &cwd,
        env("GIT_COMMON_DIR").as_deref(),
        git_dir_env.as_deref(),
    )?;
    let ours = provenance::find_git_dir(&cwd, git_dir_env.as_deref())
        .and_then(|gd| provenance::read_head(&gd, &common))?;
    Some((cwd, ours, theirs))
}

fn merge_base(dir: &Path, ours: &str, theirs: &str) -> Option<String> {
    let base = git(dir, &["merge-base", ours, theirs])?;
    Some(base.trim().to_string())
}

/// Ask git for both sides' recorded operations since their merge base.
fn collect_from(dir: &Path, revs: &Revs) -> Option<SideOps> {
    Some(SideOps {
        ours: ops_between(dir, &revs.base, &revs.ours)?,
        theirs: ops_between(dir, &revs.base, &revs.theirs)?,
    })
}

/// The manifests of the repository at commit `rev`, read with git: every
/// manifest ([`refactor::is_manifest_path`]) with its text, and, when one
/// of them is a `tsconfig*.json`/`jsconfig*.json`, the paths of the supported
/// source files, so an alias resolves only to a file that exists. When git
/// fails, none: imports then resolve by file path alone, as before
/// manifests were read.
pub fn manifests_at(dir: &Path, rev: &str) -> Manifests {
    read_manifests(dir, rev).unwrap_or_default()
}

fn read_manifests(dir: &Path, rev: &str) -> Option<Manifests> {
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
    if !wrote || !status.success() {
        return None;
    }
    parse_batch(&out?, n)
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

/// Operations recorded by the commits in `from..to`, oldest first
/// (`yonk check --fix`). `None` if git fails.
pub fn recorded(dir: &Path, from: &str, to: &str) -> Option<Vec<Op>> {
    ops_between(dir, from, to)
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
/// Operations recorded by the commits in `from..to`, oldest first.
fn ops_between(dir: &Path, from: &str, to: &str) -> Option<Vec<Op>> {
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
    Ok::<_, ()>(out.lines().filter_map(trailer::parse_line).collect()).ok()
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The commit `git merge` is merging, from the `GITHEAD_<oid>` variable;
/// `None` unless there is exactly one.
fn merging_from_env() -> Option<String> {
    let mut oids = std::env::vars_os().filter_map(|(k, _)| {
        let k = k.into_string().ok()?;
        let oid = k.strip_prefix("GITHEAD_")?;
        (oid.len() >= 40 && oid.bytes().all(|b| b.is_ascii_hexdigit())).then(|| oid.to_owned())
    });
    let first = oids.next()?;
    oids.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use yonk_core::refactor::SigChange;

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
    use proptest::{
        collection::vec,
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use yonk_core::refactor::SigChange;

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
