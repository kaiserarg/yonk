//! Which functions of this worktree its branch added or changed since the
//! merge base with the main line (`yonk dupes --check`).
//!
//! A worktree holds every function of `main` too. When another branch adds
//! a copy of an old `main` function, the group "old function here + new copy
//! there" is that other branch's drift, not this one's, so `--check` should
//! only fail on groups whose member here is one this branch added. This
//! module computes that set with the same rules [`super::scan`] uses for
//! other sources:
//!
//! * The base is the merge base of `HEAD` and the first of [`DEFAULT_BASES`]
//!   that exists (`origin/main`, `main`, `master`, as `yonk verify`).
//! * Only files changed since the base count: committed, staged, unstaged
//!   and untracked, read from disk.
//! * Of those, a function is added when it is not unchanged (same name and
//!   exact fingerprint in the base version of its file) and not moved. A
//!   base function is gone when that name with that body left its file, and
//!   it excuses one function with its exact fingerprint in any changed file
//!   (a rename in place, or a move to another file); a second copy is new
//!   code. A function with a gone function's name and a similar fingerprint
//!   (moved and lightly edited, [`MOVE_SIMILARITY`]) is not new either,
//!   unless the old name is still in its file or an exact copy is the move.
//!
//! Base blobs and clean tracked files go through the fingerprint cache.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::cache::{Cache, CachedFn, Prints};
use super::scan::{git, prints_of, read_blobs, split_z, ScanError, MAX_FILE_BYTES};
use crate::Language;

/// Base refs tried in order.
pub const DEFAULT_BASES: &[&str] = &["origin/main", "main", "master"];

/// The functions this worktree added or changed since its merge base.
#[derive(Debug, Clone, Default)]
pub struct Added {
    /// The ref the merge base was taken with (`main`).
    pub base_ref: String,
    /// The merge base commit.
    pub merge_base: String,
    /// `(path, name, start_line)` of each added or changed function, as in
    /// [`super::scan::Loc`].
    pub fns: HashSet<(String, String, u32)>,
}

impl Added {
    /// Whether the function at `path::name` starting at `start_line` (in
    /// this worktree) was added or changed since the merge base.
    pub fn contains(&self, path: &str, name: &str, start_line: u32) -> bool {
        self.fns
            .contains(&(path.to_string(), name.to_string(), start_line))
    }
}

/// The functions the worktree at `repo` added or changed since its merge
/// base with the first existing ref of `bases` (see the module docs).
/// `Ok(None)` when none of `bases` exists. With `cache`, uses the per-blob
/// fingerprint cache under the git common dir.
pub fn added_since_base(
    repo: &Path,
    bases: &[&str],
    cache: bool,
) -> Result<Option<Added>, ScanError> {
    let info = git(
        repo,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
        ],
        None,
    )?;
    let info = String::from_utf8_lossy(&info);
    let mut lines = info.lines();
    let (Some(top), Some(common)) = (lines.next(), lines.next()) else {
        return Err(ScanError::Parse("rev-parse".to_string()));
    };
    let top = PathBuf::from(top);
    let Some(base_ref) = bases.iter().find(|r| {
        let spec = format!("{r}^{{commit}}");
        git(&top, &["rev-parse", "--verify", "-q", &spec], None).is_ok()
    }) else {
        return Ok(None);
    };
    let merge_base = git(&top, &["merge-base", base_ref, "HEAD"], None)?;
    let merge_base = String::from_utf8_lossy(&merge_base).trim().to_string();
    if merge_base.is_empty() {
        return Err(ScanError::Parse("merge-base".to_string()));
    }
    let cache = if cache {
        Cache::load(Cache::path_for(Path::new(common)))
    } else {
        Cache::disabled()
    };
    let files = changed_files(&top, &merge_base, &cache)?;
    cache.save();
    Ok(Some(Added {
        base_ref: base_ref.to_string(),
        merge_base,
        fns: added_fns(&files),
    }))
}

/// One file changed since the merge base: its functions there and here
/// (`None` when the file is missing on that side, too big or unreadable).
pub struct ChangedFile {
    pub path: String,
    pub base: Option<Prints>,
    pub here: Option<Prints>,
}

/// The base and current functions of every supported file of the worktree
/// at `top` that differs from `merge_base`.
fn changed_files(
    top: &Path,
    merge_base: &str,
    cache: &Cache,
) -> Result<Vec<ChangedFile>, ScanError> {
    let diff = git(
        top,
        &["diff", "--name-only", "--no-renames", "-z", merge_base],
        None,
    )?;
    let untracked = git(
        top,
        &["ls-files", "-z", "--others", "--exclude-standard"],
        None,
    )?;
    let dirty = git(top, &["diff-files", "--name-only", "-z"], None)?;
    let uncached: HashSet<&[u8]> = split_z(&dirty).chain(split_z(&untracked)).collect();

    let mut paths: Vec<String> = Vec::new();
    let mut seen: HashSet<&[u8]> = HashSet::new();
    for raw in split_z(&diff).chain(split_z(&untracked)) {
        let Ok(p) = std::str::from_utf8(raw) else {
            continue;
        };
        if !p.contains('\n') && Language::from_path(Path::new(p)).is_some() && seen.insert(raw) {
            paths.push(p.to_string());
        }
    }
    if paths.is_empty() {
        return Ok(Vec::new());
    }

    // Base blobs of every path, then index blobs of clean tracked paths
    // (cache hits after the scan); `langs[i]` is the path of `specs[i]`.
    let mut specs: Vec<String> = paths.iter().map(|p| format!("{merge_base}:{p}")).collect();
    let mut langs: Vec<String> = paths.clone();
    let mut clean_at: HashMap<usize, usize> = HashMap::new();
    for (i, p) in paths.iter().enumerate() {
        if !uncached.contains(p.as_bytes()) {
            clean_at.insert(i, specs.len());
            specs.push(format!(":{p}"));
            langs.push(p.clone());
        }
    }
    let blobs = read_blobs(top, &specs, &langs, cache)?;

    Ok(paths
        .iter()
        .enumerate()
        .map(|(i, path)| {
            let here = clean_at
                .get(&i)
                .and_then(|&j| blobs[j].clone())
                .or_else(|| from_disk(top, path));
            ChangedFile {
                path: path.clone(),
                base: blobs[i].clone(),
                here,
            }
        })
        .collect())
}

/// The functions of `top/path` on disk; `None` when gone, too big or
/// unreadable (as the scan of this worktree skips it).
fn from_disk(top: &Path, path: &str) -> Option<Prints> {
    let file = top.join(path);
    let meta = std::fs::symlink_metadata(&file).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(&file).ok()?;
    Some(Arc::new(prints_of(path, &bytes)))
}

/// Similarity at or above which a function is the moved copy of a base
/// function of the same name that left its file: edited on the way, not new
/// code (bead yonk-sakw). Lower than the duplicate bar
/// ([`super::DEFAULT_THRESHOLD`]): the same name, and the original gone
/// from its file, are evidence already, and in a small function one edited
/// line drops the shingle overlap to about 0.7. A rewrite under the old
/// name shares far less (about 0.05 in the tests) and stays new code.
pub const MOVE_SIMILARITY: f64 = 0.5;

/// What makes two functions exact copies: [`super::Fingerprint::exact`] and
/// the token count.
type Key = (u64, u32);

fn key(f: &CachedFn) -> Key {
    (f.print.exact, f.print.tokens)
}

/// `(path, name, start_line)` of the functions of `files` that are new or
/// changed. A function the base version of its file has under the same name
/// with the same exact fingerprint is unchanged. A base function left over
/// is "gone": that name with that body left the file. It moved or was
/// renamed, possibly across files, when a changed function has its exact
/// fingerprint; it excuses one such function, so any further copy is new.
/// When no function of its name is left in its file and no exact copy used
/// it up, it also excuses functions of its name with a similarity of at
/// least [`MOVE_SIMILARITY`] (moved and lightly edited).
///
/// The answer does not depend on the order of `files`.
pub fn added_fns(files: &[ChangedFile]) -> HashSet<(String, String, u32)> {
    let mut candidates: HashMap<Key, Vec<(&str, &CachedFn)>> = HashMap::new();
    let mut gone: HashMap<Key, Vec<(&str, &str)>> = HashMap::new();
    let mut gone_by_name: HashMap<&str, Vec<&super::Fingerprint>> = HashMap::new();
    for f in files {
        let path = f.path.as_str();
        let base = f.base.as_deref().map_or(&[][..], Vec::as_slice);
        let here = f.here.as_deref().map_or(&[][..], Vec::as_slice);
        let mut left: HashMap<(&str, Key), usize> = HashMap::new();
        for g in base {
            *left.entry((g.name.as_str(), key(g))).or_default() += 1;
        }
        let mut here_names: HashSet<&str> = HashSet::new();
        for g in here {
            here_names.insert(g.name.as_str());
            match left.get_mut(&(g.name.as_str(), key(g))) {
                Some(n) if *n > 0 => *n -= 1,
                _ => candidates.entry(key(g)).or_default().push((path, g)),
            }
        }
        for g in base {
            let name = g.name.as_str();
            match left.get_mut(&(name, key(g))) {
                Some(n) if *n > 0 => *n -= 1,
                _ => continue,
            }
            gone.entry(key(g)).or_default().push((path, name));
            if !here_names.contains(name) {
                gone_by_name.entry(name).or_default().push(&g.print);
            }
        }
    }

    // Exact moves and renames: each gone function excuses one, the likeliest
    // first (still in its file, then still under its name).
    let mut spent: HashSet<Key> = HashSet::new();
    let mut rest: Vec<(&str, &CachedFn)> = Vec::new();
    for (k, mut group) in candidates {
        if let Some(from) = gone.get(&k) {
            group.sort_by_key(|&(path, g)| {
                let name = g.name.as_str();
                (
                    !from.iter().any(|&(p, _)| p == path),
                    !from.iter().any(|&(_, n)| n == name),
                    path,
                    g.lines.0,
                    name,
                )
            });
            if group.len() >= from.len() {
                spent.insert(k);
            }
            rest.extend(group.into_iter().skip(from.len()));
        } else {
            rest.extend(group);
        }
    }

    // Moves with light edits, then what is left is new.
    let edited_move = |g: &CachedFn| {
        gone_by_name.get(g.name.as_str()).is_some_and(|olds| {
            olds.iter().any(|old| {
                !spent.contains(&(old.exact, old.tokens))
                    && super::similarity(old, &g.print) >= MOVE_SIMILARITY
            })
        })
    };
    rest.into_iter()
        .filter(|(_, g)| !edited_move(g))
        .map(|(path, g)| (path.to_string(), g.name.clone(), g.lines.0))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::cache::fingerprint_all;
    use super::*;

    const CHUNK: &str = "export function chunk(items, size) {\n  const out = [];\n  for (let i = 0; i < items.length; i += size) {\n    out.push(items.slice(i, i + size));\n  }\n  return out;\n}\n";
    const SUM: &str = "export function sum(xs) {\n  let t = 0;\n  for (const x of xs) {\n    t += x;\n  }\n  return t;\n}\n";
    /// `sum` by name, but rewritten: little in common with [`SUM`].
    const REWRITTEN: &str = "export function sum(xs) {\n  if (!xs) {\n    throw new Error('none');\n  }\n  return xs.reduce((a, b) => a + b, 0);\n}\n";

    fn file(path: &str, base: Option<&str>, here: Option<&str>) -> ChangedFile {
        let p = |s: &str| Arc::new(fingerprint_all(Language::TypeScript, s));
        ChangedFile {
            path: path.to_string(),
            base: base.map(p),
            here: here.map(p),
        }
    }

    fn names(files: &[ChangedFile]) -> Vec<String> {
        let mut v: Vec<String> = added_fns(files)
            .into_iter()
            .map(|(p, n, _)| format!("{p}::{n}"))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn added_functions_since_the_merge_base() {
        let both = format!("{CHUNK}\n{SUM}");
        let edited = SUM.replace("t += x;", "t += x * 2;");
        // One statement added to the larger `chunk`.
        let tweaked = CHUNK.replace("  return out;", "  out.reverse();\n  return out;");
        let chain = format!(
            "{}\n{}",
            CHUNK.replace("chunk", "sum"),
            SUM.replace("sum", "total")
        );
        let above = format!("{REWRITTEN}\n{SUM}");
        let twice = format!("{SUM}\n{SUM}");
        // (files changed since the base, functions added)
        let cases: Vec<(Vec<ChangedFile>, Vec<&str>)> = vec![
            // Nothing changed.
            (vec![], vec![]),
            // A new file: all of it.
            (
                vec![file("b.ts", None, Some(&both))],
                vec!["b.ts::chunk", "b.ts::sum"],
            ),
            // One function added to an existing file.
            (
                vec![file("a.ts", Some(CHUNK), Some(&both))],
                vec!["a.ts::sum"],
            ),
            // A function edited.
            (
                vec![file("a.ts", Some(SUM), Some(&edited))],
                vec!["a.ts::sum"],
            ),
            // A file deleted: nothing added.
            (vec![file("a.ts", Some(&both), None)], vec![]),
            // A function moved to another file: not new code.
            (
                vec![
                    file("a.ts", Some(&both), Some(SUM)),
                    file("b.ts", None, Some(CHUNK)),
                ],
                vec![],
            ),
            // A whole file moved (delete + add).
            (
                vec![
                    file("a.ts", Some(&both), None),
                    file("b.ts", None, Some(&both)),
                ],
                vec![],
            ),
            // A copy to another file while the original stays: added.
            (vec![file("b.ts", None, Some(CHUNK))], vec!["b.ts::chunk"]),
            // Moved and lightly edited, same name: a move (yonk-sakw).
            (
                vec![
                    file("a.ts", Some(&both), Some(SUM)),
                    file("b.ts", None, Some(&tweaked)),
                ],
                vec![],
            ),
            // Moved and rewritten (same name, little left in common): new code.
            (
                vec![
                    file("a.ts", Some(&both), Some(CHUNK)),
                    file("b.ts", None, Some(REWRITTEN)),
                ],
                vec!["b.ts::sum"],
            ),
            // Moved with one line changed (similarity about 0.68): a move.
            (
                vec![
                    file("a.ts", Some(&both), Some(CHUNK)),
                    file("b.ts", None, Some(&edited)),
                ],
                vec![],
            ),
            // Moved, lightly edited and renamed: no name to match, new code.
            (
                vec![
                    file("a.ts", Some(&both), Some(SUM)),
                    file("b.ts", None, Some(&tweaked.replace("chunk", "pieces"))),
                ],
                vec!["b.ts::pieces"],
            ),
            // Lightly edited copy while the original stays: new code.
            (
                vec![
                    file("a.ts", Some(&both), Some(&both)),
                    file("b.ts", None, Some(&tweaked)),
                ],
                vec!["b.ts::chunk"],
            ),
            // A chain of renames in place: `sum` still exists by name, but
            // its body is now called `total` (yonk-ht72o).
            (vec![file("a.ts", Some(&both), Some(&chain))], vec![]),
            // New code above an old function of the same name, which the
            // parser now calls `sum#2` (yonk-ht72o).
            (
                vec![file("a.ts", Some(SUM), Some(&above))],
                vec!["a.ts::sum"],
            ),
            // Moved and copied: one of the two is new (yonk-ht72o).
            (
                vec![
                    file("a.ts", Some(SUM), None),
                    file("b.ts", None, Some(SUM)),
                    file("c.ts", None, Some(SUM)),
                ],
                vec!["c.ts::sum"],
            ),
            // The same within one file.
            (
                vec![
                    file("a.ts", Some(SUM), None),
                    file("b.ts", None, Some(&twice)),
                ],
                vec!["b.ts::sum#2"],
            ),
            // Moved, and an edited copy of it elsewhere: the copy is new.
            (
                vec![
                    file("a.ts", Some(CHUNK), None),
                    file("b.ts", None, Some(&tweaked)),
                    file("c.ts", None, Some(CHUNK)),
                ],
                vec!["b.ts::chunk"],
            ),
        ];
        for (files, want) in cases {
            let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
            assert_eq!(names(&files), want, "files {paths:?}");
        }
    }

    #[test]
    fn added_records_the_start_line() {
        let both = format!("{CHUNK}\n{SUM}");
        let got = added_fns(&[file("a.ts", Some(CHUNK), Some(&both))]);
        let added = Added {
            fns: got,
            ..Added::default()
        };
        assert!(added.contains("a.ts", "sum", 9));
        assert!(!added.contains("a.ts", "sum", 1));
        assert!(!added.contains("a.ts", "chunk", 1));
    }
}
