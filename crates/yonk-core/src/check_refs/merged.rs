//! [`check_merged`]: the semantic checks on a merge that is made already, such
//! as one that git made with yonk as the driver. So what lands is what was
//! checked: [`check_refs`](super::check_refs) would check a merge of its own.
//!
//! Its caller lets a commit through on no finding, so it differs from
//! `check_refs` where that could hide something: any git error fails the
//! check, a path that isn't UTF-8 stops nothing, and every changed file is
//! checked.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::process::{Command, Stdio};

use crate::checks::{
    check_merge_in, is_in_dir, is_under_dir, submodule_hides, FileVersions, Finding, RepoFiles,
};
use crate::gitread::{
    self, cat_blob_bytes, commit, git, list_tree_args, paths_named, GitError, Result,
};

/// Check `merged`, a merge of `theirs` into `ours`, all three commits of
/// `repo`. `then` gets the merge base, `ours` and `theirs` as commit ids, the
/// changed files that are UTF-8, by path, and the findings, in the order of
/// [`check_merge_in`].
pub fn check_merged<T>(
    repo: &Path,
    ours: &str,
    theirs: &str,
    merged: &str,
    then: impl FnOnce(&[String; 3], &[FileVersions], Vec<Finding>) -> T,
) -> Result<T> {
    let [ours, theirs, merged] = [
        commit(repo, ours)?,
        commit(repo, theirs)?,
        commit(repo, merged)?,
    ];
    let base = git(repo, &["merge-base", &ours, &theirs])?;
    let base = base.trim().to_string();

    // By raw path, as two names may look the same once decoded. The blobs
    // are those of base, ours, theirs and merged; a commit whose diff
    // doesn't list a path has the base's.
    let mut paths: BTreeMap<Vec<u8>, [Option<String>; 4]> = BTreeMap::new();
    let mut submodules: Vec<String> = Vec::new();
    for (side, commit) in [(1, &ours), (2, &theirs), (3, &merged)] {
        for change in changes(repo, &base, commit)? {
            let Change {
                path,
                old,
                new,
                submodule,
            } = change;
            if submodule {
                submodules.push(String::from_utf8_lossy(&path).into_owned());
            }
            if old.is_none() && new.is_none() {
                continue; // no file on either side
            }
            let blobs = paths
                .entry(path)
                .or_insert_with(|| std::array::from_fn(|_| old.clone()));
            blobs[side] = new;
        }
    }

    let mut ids: Vec<&str> = paths.values().flatten().flatten().map(|s| &**s).collect();
    ids.sort_unstable();
    ids.dedup();
    let mut blobs = cat_blob_bytes(repo, &ids)?;
    let mut texts: HashMap<&str, Option<String>> = HashMap::with_capacity(ids.len());
    for &id in &ids {
        let blob = blobs.remove(id).flatten();
        let blob = blob.ok_or_else(|| GitError::Message(format!("blob {id} is missing")))?;
        texts.insert(id, String::from_utf8(blob).ok());
    }
    // `None` if it isn't UTF-8.
    let text = |id: &Option<String>| match id {
        Some(id) => texts.get(id.as_str())?.as_deref(),
        None => Some(""),
    };
    let names: HashMap<String, &[Option<String>; 4]> = paths
        .iter()
        .map(|(path, blobs)| (String::from_utf8_lossy(path).into_owned(), blobs))
        .collect();
    let mut files: Vec<FileVersions> = names
        .iter()
        .filter_map(|(path, [base, ours, theirs, merged])| {
            Some(FileVersions {
                path,
                base: text(base)?,
                ours: text(ours)?,
                theirs: text(theirs)?,
                merged: text(merged)?,
            })
        })
        .collect();
    // So that the same finding is always the first.
    files.sort_unstable_by_key(|f| f.path);
    let left_out: Vec<&str> = names
        .keys()
        .map(String::as_str)
        .filter(|path| files.binary_search_by_key(path, |f| f.path).is_err())
        .collect();

    let unchanged = UnchangedFiles {
        repo,
        rev: &merged,
        skip: &|path| names.contains_key(path),
        left_out: &left_out,
        submodules: &submodules,
        error: RefCell::new(None),
    };
    let findings = check_merge_in(&files, &unchanged);
    if let Some(err) = unchanged.error.into_inner() {
        return Err(err);
    }
    Ok(then(&[base, ours, theirs], &files, findings))
}

/// A file that differs between two commits, with its blobs: `None` where it is
/// absent or a submodule, so both are for an entry that only ever was one.
#[derive(Debug, PartialEq, Eq)]
struct Change {
    path: Vec<u8>,
    old: Option<String>,
    new: Option<String>,
    /// Whether it is a submodule in either commit.
    submodule: bool,
}

/// Run git in `repo`. Unlike [`git`], it takes any output: one path that isn't
/// UTF-8 must not stop a queue.
fn git_bytes(repo: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(GitError::Message(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(out.stdout)
}

fn cut_diff() -> GitError {
    GitError::Message("cut `git diff` output".into())
}

/// The files and submodules that differ between two commits. A rename is two of
/// them.
fn changes(repo: &Path, from: &str, to: &str) -> Result<Vec<Change>> {
    let args = [
        "diff",
        "--raw",
        "-z",
        "--no-renames",
        "--no-abbrev",
        "--no-ext-diff",
        "--no-textconv",
        // Or `ignore = all` in `.gitmodules` hides a submodule.
        "--ignore-submodules=none",
        from,
        to,
        "--",
    ];
    parse_changes(&git_bytes(repo, &args)?)
}

fn parse_changes(raw: &[u8]) -> Result<Vec<Change>> {
    let mut found = Vec::new();
    if raw.is_empty() {
        return Ok(found);
    }
    let raw = raw.strip_suffix(b"\0").ok_or_else(cut_diff)?;
    let mut fields = raw.split(|&b| b == 0);
    while let Some(meta) = fields.next() {
        let meta = String::from_utf8_lossy(meta);
        let path = fields.next().ok_or_else(cut_diff)?;
        // ":<old mode> <new mode> <old id> <new id> <status>"
        let parts: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        let [old_mode, new_mode, old_id, new_id, _] = parts[..] else {
            return Err(GitError::Message(format!("odd `git diff` line: {meta:?}")));
        };
        let blob = |mode: &str, id: &str| {
            (mode.starts_with("100") || mode == "120000").then(|| id.to_string())
        };
        let (old, new) = (blob(old_mode, old_id), blob(new_mode, new_id));
        let submodule = old_mode == "160000" || new_mode == "160000";
        if old.is_some() || new.is_some() || submodule {
            found.push(Change {
                path: path.to_vec(),
                old,
                new,
                submodule,
            });
        }
    }
    Ok(found)
}

/// The files of the merged commit `rev` that the merge left alone, for
/// [`check_merge_in`]. Unlike [`TreeFiles`](crate::gitread::TreeFiles), it
/// reads the merge itself, and keeps a git error instead of reading it as an
/// absent file.
/// [`RepoFiles::in_merged_tree`] and
/// [`RepoFiles::files_named`] also see those it changed.
struct UnchangedFiles<'a> {
    repo: &'a Path,
    rev: &'a str,
    /// Whether the merge changed this path, so that it must not be read.
    skip: &'a dyn Fn(&str) -> bool,
    /// The changed files that the check isn't given, as they aren't UTF-8.
    left_out: &'a [&'a str],
    /// The submodules that a side or the merge added, changed or removed.
    submodules: &'a [String],
    /// The last failure, which [`RepoFiles`] has no way to return.
    error: RefCell<Option<GitError>>,
}

impl UnchangedFiles<'_> {
    fn or_default<T: Default>(&self, result: Result<T>) -> T {
        result.unwrap_or_else(|err| {
            self.error.replace(Some(err));
            T::default()
        })
    }

    /// [`RepoFiles::files_in`], or [`RepoFiles::files_under`] with `deep`.
    ///
    /// An error fails the whole check, so a path that a PR can choose must give
    /// `Ok(None)`: the files are unknown.
    fn list(&self, dir: &str, deep: bool) -> Result<Option<Vec<String>>> {
        // Git can't be run with a NUL or a huge argument.
        if dir.contains('\0') || dir.len() > 1024 {
            return Ok(None);
        }
        let in_left_out = |path: &&str| {
            if deep {
                is_under_dir(path, dir)
            } else {
                is_in_dir(path, dir)
            }
        };
        if self.left_out.iter().any(in_left_out)
            || self
                .submodules
                .iter()
                .any(|s| submodule_hides(s, dir, deep))
        {
            return Ok(None);
        }
        let mut failed = None;
        let ls = |args: &[&str]| {
            let tree = match git_bytes(self.repo, args) {
                Ok(tree) => String::from_utf8(tree).ok()?,
                Err(err) => {
                    failed = Some(err);
                    return None;
                }
            };
            // "<mode> <type> <id>\t<path>": anything else is no listing.
            let entry = |e: &str| {
                e.split_once('\t')
                    .is_some_and(|(meta, _)| meta.contains(' '))
            };
            if !tree.split_terminator('\0').all(entry) {
                failed = Some(GitError::Message("odd `git ls-tree` output".into()));
                return None;
            }
            Some(tree)
        };
        let files = if deep {
            gitread::files_under(dir, self.rev, self.skip, ls)
        } else {
            gitread::files_in(dir, self.rev, self.skip, ls)
        };
        match failed {
            Some(err) => Err(err),
            None => Ok(files),
        }
    }

    /// The path of everything in the commit, each followed by a NUL.
    fn all_paths(&self) -> Result<Vec<u8>> {
        git_bytes(self.repo, &list_tree_args(self.rev))
    }

    /// [`RepoFiles::files_named`]. It includes the files that `read` skips: a
    /// check takes one that is listed but can't be read as a doubt. As in
    /// `list`, a path that isn't UTF-8 gives `Ok(None)`.
    fn named(&self, names: &[String]) -> Result<Option<Vec<String>>> {
        let Ok(paths) = String::from_utf8(self.all_paths()?) else {
            return Ok(None);
        };
        Ok(Some(paths_named(&paths, names)))
    }
}

impl RepoFiles for UnchangedFiles<'_> {
    fn package_manifests(&self) -> Vec<String> {
        let listed = self.or_default(self.all_paths());
        String::from_utf8_lossy(&listed)
            .split_terminator('\0')
            .filter(|p| p.ends_with("/package.json") || *p == "package.json")
            .filter(|p| !p.split('/').any(|part| part == "node_modules") && !(self.skip)(p))
            .map(str::to_string)
            .collect()
    }

    /// `skip` and `left_out` don't matter here: the files a check asks about
    /// are those the merge changed.
    fn in_merged_tree(&self, paths: &[String]) -> Option<Vec<String>> {
        self.or_default(self.all_paths().map(|tree| {
            // Decoded like the paths of the files the check is given.
            let tree = String::from_utf8_lossy(&tree);
            let tree: HashSet<&str> = tree.split_terminator('\0').collect();
            let kept = paths.iter().filter(|p| tree.contains(p.as_str()));
            Some(kept.cloned().collect())
        }))
    }

    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        self.or_default(self.named(names))
    }

    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        self.or_default(self.list(dir, false))
    }

    fn files_under(&self, dir: &str) -> Option<Vec<String>> {
        self.or_default(self.list(dir, true))
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        // Git reads one name per line, and whitespace would blur its replies.
        let readable = |p: &&String| {
            !p.is_empty()
                && !p.contains(|c: char| c.is_whitespace() || c == '\0')
                && !(self.skip)(p)
        };
        let wanted: Vec<&String> = paths.iter().filter(readable).collect();
        let names: Vec<String> = wanted.iter().map(|p| format!("{}:{p}", self.rev)).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let blobs = self.or_default(cat_blob_bytes(self.repo, &names));
        let texts: HashMap<&String, String> = wanted
            .into_iter()
            .zip(names)
            .filter_map(|(path, name)| {
                // Not a `remove`: a path may be asked for twice.
                let blob = blobs.get(name)?.clone()?;
                Some((path, String::from_utf8(blob).ok()?))
            })
            .collect();
        paths.iter().map(|p| texts.get(p).cloned()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::Repo;
    use super::*;
    #[cfg(unix)]
    use std::ffi::OsStr;
    #[cfg(unix)]
    use std::os::unix::ffi::OsStrExt;

    /// Write `files`, empty ones too, and commit all of the work tree.
    fn all(r: &Repo, files: &[(&str, &str)]) -> String {
        for (path, text) in files {
            let path = r.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        r.git(&["add", "-A"]);
        r.git(&["commit", "-q", "--allow-empty", "-m", "c"]);
        r.git(&["rev-parse", "HEAD"]).trim().to_string()
    }

    /// The merge given is what is checked, and a commit git can't give fails.
    #[test]
    fn the_given_merge_is_checked() {
        const LIB: &str = "def foo():\n    return 1\n";
        let r = Repo::new("given");
        let base = all(&r, &[("lib.py", LIB)]);
        r.git(&["checkout", "-q", "-b", "pr"]);
        let caller = "from lib import foo\n\nfoo()\n";
        let theirs = all(&r, &[("app.py", caller)]);
        r.git(&["checkout", "-q", "main"]);
        let ours = all(&r, &[("lib.py", "def bar():\n    return 1\n")]);
        let symbols = |merged: &str| {
            check_merged(r.path(), &ours, &theirs, merged, |commits, files, found| {
                assert_eq!(commits, &[base.clone(), ours.clone(), theirs.clone()]);
                let paths: Vec<_> = files.iter().map(|f| f.path.to_string()).collect();
                let found: Vec<_> = found.into_iter().map(|f| f.symbol).collect();
                (paths, found)
            })
        };
        r.git(&["merge", "-q", "--no-edit", "pr"]);
        let merged = r.git(&["rev-parse", "HEAD"]).trim().to_string();
        let both = vec!["app.py".to_string(), "lib.py".to_string()];
        assert_eq!(
            symbols(&merged).unwrap(),
            (both.clone(), vec!["foo".to_string()])
        );
        let fixed = all(&r, &[("app.py", "from lib import bar\n\nbar()\n")]);
        assert_eq!(symbols(&fixed).unwrap(), (both, vec![]));
        assert!(symbols("no-such-commit").is_err());
        assert!(symbols("--all").is_err());

        // A blob that is gone.
        let id = r.git(&["rev-parse", &format!("{theirs}:app.py")]);
        let (fan, rest) = id.trim().split_at(2);
        std::fs::remove_file(r.path().join(".git/objects").join(fan).join(rest)).unwrap();
        let err = symbols(&merged).unwrap_err().to_string();
        assert!(err.contains("missing"), "{err}");
    }

    #[test]
    fn raw_diffs_are_parsed_or_refused() {
        let (z, a, b) = ("0".repeat(40), "a".repeat(40), "b".repeat(40));
        let mut raw = format!(
            ":100644 100755 {a} {b} M\0m\0:000000 120000 {z} {b} A\0l\0\
             :160000 160000 {a} {b} M\0sub\0:100644 160000 {a} {b} T\0t\0\
             :100644 000000 {a} {z} D\0"
        )
        .into_bytes();
        raw.extend(b"\xff\0");
        let (a, b) = (Some(a.as_str()), Some(b.as_str()));
        let got = parse_changes(&raw).unwrap();
        let got: Vec<_> = got
            .iter()
            .map(|c| {
                let (old, new) = (c.old.as_deref(), c.new.as_deref());
                (&c.path[..], old, new, c.submodule)
            })
            .collect();
        let want: [(&[u8], _, _, _); 5] = [
            (b"m", a, b, false),
            (b"l", None, b, false),
            (b"sub", None, None, true),
            (b"t", a, None, true),
            (b"\xff", a, None, false),
        ];
        assert_eq!(got, want);
        assert_eq!(parse_changes(b"").unwrap(), []);
        for bad in [&raw[..raw.len() - 1], &raw[..raw.len() - 2], b"x\0y\0"] {
            assert!(parse_changes(bad).is_err());
        }
    }

    #[test]
    fn unchanged_files_are_read_and_a_git_error_is_kept() {
        let r = Repo::new("merged");
        let files = [("package.json", "{}"), ("a", ""), ("b", "b"), ("c", "c")];
        let head = all(&r, &files);
        let files = |rev| UnchangedFiles {
            repo: r.path(),
            rev,
            skip: &|path| path == "b",
            left_out: &[],
            submodules: &[],
            error: RefCell::new(None),
        };
        let ask = ["c", "gone", "b", "with space", "a", "c"].map(String::from);

        let good = files(&head);
        let text = |s: &str| Some(s.to_string());
        assert_eq!(
            good.read(&ask),
            [text("c"), None, None, None, text(""), text("c")]
        );
        assert_eq!(good.package_manifests(), ["package.json"]);
        assert!(good.error.into_inner().is_none());

        let bad = files("no-such-commit");
        assert!(bad.package_manifests().is_empty());
        assert!(bad.error.into_inner().is_some());
    }

    type Lister = fn(&UnchangedFiles, &str) -> Option<Vec<String>>;
    const LISTERS: [Lister; 2] = [|f, dir| f.files_in(dir), |f, dir| f.files_under(dir)];

    #[test]
    fn directories_are_listed() {
        let r = Repo::new("merged");
        let files = [
            "r.txt", "s.txt", "a/x", "a/skip", "a/n m", "a/é", "a/b/y", "ab/z",
        ]
        .map(|path| (path, "text"));
        let head = all(&r, &files);
        let files = |rev| UnchangedFiles {
            repo: r.path(),
            rev,
            skip: &|path| path == "s.txt" || path == "a/skip",
            left_out: &[],
            submodules: &[],
            error: RefCell::new(None),
        };

        let long = "d".repeat(2000);
        // (directory, the files directly in it, those below it)
        type Listed<'a> = Option<&'a [&'a str]>;
        let cases: [(&str, Listed, Listed); 11] = [
            (
                "",
                Some(&["r.txt"]),
                Some(&["a/b/y", "a/n m", "a/x", "a/é", "ab/z", "r.txt"]),
            ),
            (
                "a",
                Some(&["a/n m", "a/x", "a/é"]),
                Some(&["a/b/y", "a/n m", "a/x", "a/é"]),
            ),
            ("a/b", Some(&["a/b/y"]), Some(&["a/b/y"])),
            ("nope", Some(&[]), Some(&[])),
            ("r.txt", Some(&[]), Some(&[])),
            ("a/", None, None),
            ("../a", None, None),
            ("a/./b", None, None),
            ("/", None, None),
            ("a\0b", None, None),
            (&long, None, None),
        ];
        for (dir, direct, below) in cases {
            for (list, want) in LISTERS.into_iter().zip([direct, below]) {
                let good = files(&head);
                let mut got = list(&good, dir);
                if let Some(got) = &mut got {
                    got.sort();
                }
                let want = want.map(|w| w.iter().map(|p| p.to_string()).collect::<Vec<_>>());
                assert_eq!(got, want, "{dir:?}");
                assert!(good.error.into_inner().is_none(), "{dir:?}");
            }
        }

        for list in LISTERS {
            let bad = files("no-such-commit");
            assert_eq!(list(&bad, "a"), None);
            assert!(bad.error.into_inner().is_some());
        }
    }

    #[cfg(unix)]
    #[test]
    fn files_are_listed_by_name() {
        let r = Repo::new("merged");
        let files =
            ["K.java", "a/b/K.java", "a/XK.java", "a/K.kt", "s/K.java"].map(|path| (path, "text"));
        let head = all(&r, &files);
        std::fs::write(r.path().join(OsStr::from_bytes(b"odd\xff")), "text").unwrap();
        let odd = all(&r, &[]);
        let files = |rev| UnchangedFiles {
            repo: r.path(),
            rev,
            skip: &|path| path == "s/K.java",
            left_out: &["s/K.java"],
            submodules: &[],
            error: RefCell::new(None),
        };
        let own = |paths: &[&str]| paths.iter().map(|p| p.to_string()).collect::<Vec<_>>();
        let k = own(&["K.java"]);

        // One that the merge changed is listed, though it can't be read.
        let good = files(&head);
        let mut got = good.files_named(&k).unwrap();
        got.sort();
        assert_eq!(got, ["K.java", "a/b/K.java", "s/K.java"]);
        assert_eq!(good.read(&own(&["s/K.java"])), [None]);
        let mut both = good.files_named(&own(&["K.kt", "XK.java"])).unwrap();
        both.sort();
        assert_eq!(both, ["a/K.kt", "a/XK.java"]);
        for none in [&["L.java"][..], &["b/K.java"], &[]] {
            assert_eq!(good.files_named(&own(none)), Some(vec![]), "{none:?}");
        }
        assert!(good.error.into_inner().is_none());

        // (revision, whether that is an error)
        for (rev, fails) in [("no-such-commit", true), (&odd, false)] {
            let unknown = files(rev);
            assert_eq!(unknown.files_named(&k), None, "{rev}");
            assert_eq!(unknown.error.into_inner().is_some(), fails, "{rev}");
        }
    }

    #[test]
    fn the_merged_tree_has_changed_and_empty_files() {
        let r = Repo::new("merged");
        let files = [("web/empty", ""), ("web/n m", "text"), ("web/other", "")];
        let head = all(&r, &files);
        let files = |rev| UnchangedFiles {
            repo: r.path(),
            rev,
            skip: &|_| true,
            left_out: &["web/empty"],
            submodules: &[],
            error: RefCell::new(None),
        };
        let ask = ["web/gone", "web/empty", "web", "web/n m"].map(String::from);

        let good = files(&head);
        let want = ["web/empty", "web/n m"].map(String::from).to_vec();
        assert_eq!(good.in_merged_tree(&ask), Some(want));
        assert_eq!(good.in_merged_tree(&ask[..1]), Some(vec![]));
        assert!(good.error.into_inner().is_none());

        let bad = files("no-such-commit");
        assert_eq!(bad.in_merged_tree(&ask), None);
        assert!(bad.error.into_inner().is_some());
    }

    #[test]
    fn an_incomplete_listing_is_unknown() {
        let r = Repo::new("merged");
        let head = all(&r, &[("a/x", "x"), ("a/b/y", "y")]);
        let link = format!("160000,{head},a/sub");
        r.git(&["update-index", "--add", "--cacheinfo", &link]);
        let tree = r.git(&["write-tree"]);
        let sub = ["a/sub".to_string()];
        // (what, revision, left out, submodules, a directory that is unknown)
        type Case<'a> = (&'a str, &'a str, &'a [&'a str], &'a [String], &'a str);
        let cases: [Case; 3] = [
            ("a file left out", &head, &["a/b/y"], &[], "a/b"),
            ("a changed submodule", &head, &[], &sub, "a/sub/x"),
            ("a submodule", tree.trim(), &[], &[], "a/sub/x"),
        ];
        for (name, rev, left_out, submodules, unknown) in cases {
            let files = UnchangedFiles {
                repo: r.path(),
                rev,
                skip: &|path| left_out.contains(&path),
                left_out,
                submodules,
                error: RefCell::new(None),
            };
            assert_eq!(files.files_in("a"), Some(vec!["a/x".into()]), "{name}");
            assert_eq!(files.files_under("a"), None, "{name}");
            assert_eq!(files.files_in(unknown), None, "{name}");
            assert!(files.error.into_inner().is_none(), "{name}");
        }
    }

    #[test]
    fn a_submodule_that_git_is_told_to_ignore_is_a_change() {
        let r = Repo::new("merged");
        let modules = "[submodule \"sub\"]\n\tpath = sub\n\turl = ./sub\n\tignore = all\n";
        let base = all(&r, &[(".gitmodules", modules)]);
        let link = format!("160000,{base},sub");
        r.git(&["update-index", "--add", "--cacheinfo", &link]);
        r.git(&["commit", "-q", "-m", "add"]);
        let with = r.git(&["rev-parse", "HEAD"]).trim().to_string();
        for (from, to) in [(&base, &with), (&with, &base)] {
            let sub = Change {
                path: b"sub".to_vec(),
                old: None,
                new: None,
                submodule: true,
            };
            assert_eq!(changes(r.path(), from, to).unwrap(), [sub]);
        }
    }
}
