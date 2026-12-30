//! The merge queue's git backend (`queue/git.rs`) on generated histories: a
//! clean build must be the tree plain `git merge` gives when the same
//! branches are merged in queue order, a conflict must be one for git too,
//! and nothing the user owns may change.
//!
//! The merge driver is a script around `git merge-file`, so the backend and
//! the oracle merge file contents with the same algorithm and every
//! difference comes from the backend's plumbing.
#![cfg(unix)]

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};

use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed, TestCaseResult, TestRunner},
};
use yonk_core::queue::engine::{Backend, Build, Entry, Touch, Verdict};
use yonk_core::queue::git::{sh_quote, touches, Git, GitBackend};

#[path = "../src/test_support.rs"]
mod test_support;
use test_support::TempDir;

/// Cases of the history property, about 60 git processes each: 64 take about
/// 17 seconds in a debug build, 256 over a minute. `PROPTEST_CASES` raises it.
const HISTORY_CASES: u32 = 64;

/// At least `min` cases, more if `PROPTEST_CASES` asks for it.
fn config(min: u32) -> Config {
    let env = Config::default();
    let cases = match std::env::var_os("PROPTEST_CASES") {
        Some(_) => env.cases.max(min),
        None => min,
    };
    Config {
        cases,
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    }
}

/// Held by every test that uses the backend: the leftover check lists the
/// temp dir, which all of them share.
fn lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

// --- running git -----------------------------------------------------------

fn git_out(dir: &Path, args: &[&str], stdin: Option<&[u8]>) -> Output {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        // `Snapshot` reads the ref files.
        .env("GIT_DEFAULT_REF_FORMAT", "files")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(match stdin {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("git runs");
    if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
        pipe.write_all(input).expect("git reads its input");
    }
    child.wait_with_output().expect("git exits")
}

fn git_bytes(dir: &Path, args: &[&str], stdin: Option<&[u8]>) -> Vec<u8> {
    let out = git_out(dir, args, stdin);
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

fn git(dir: &Path, args: &[&str]) -> String {
    String::from_utf8(git_bytes(dir, args, None)).unwrap()
}

/// Writes an executable script from a child process: a file this process
/// had open for writing could still be "busy" when another thread's fork
/// tries to run it.
fn script(path: &Path, text: &str) {
    let mut child = Command::new("sh")
        .args(["-c", r#"cat > "$1" && chmod +x "$1""#, "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .expect("sh runs");
    let mut pipe = child.stdin.take().unwrap();
    pipe.write_all(text.as_bytes()).unwrap();
    drop(pipe);
    assert!(child.wait().unwrap().success());
}

/// The merge driver and the hook, shared by all cases of a test.
struct Tools {
    dir: TempDir,
}

impl Tools {
    fn new() -> Tools {
        let dir = TempDir::new("qgit-tools");
        let tools = Tools { dir };
        std::fs::create_dir_all(tools.driver().parent().unwrap()).unwrap();
        std::fs::create_dir_all(tools.hooks()).unwrap();
        // `merge %O %A %B %P`. merge-file exits 255 on binary files, which
        // git would take for a crashed driver instead of a conflict.
        script(
            &tools.driver(),
            "#!/bin/sh\necho \"$5\" >> \"$0.log\"\n\
             git merge-file -q \"$3\" \"$2\" \"$4\" || exit 1\n",
        );
        script(
            &tools.hooks().join("post-checkout"),
            "#!/bin/sh\ntest ! -e \"$(dirname \"$0\")/fail\"\n",
        );
        tools
    }

    /// A path with everything that needs quoting in a driver command.
    fn driver(&self) -> PathBuf {
        self.dir.join("it's 100%A/driver")
    }

    fn hooks(&self) -> PathBuf {
        self.dir.join("hooks")
    }

    fn driver_runs(&self) -> usize {
        std::fs::read_to_string(self.dir.join("it's 100%A/driver.log"))
            .map_or(0, |log| log.lines().count())
    }

    /// Run `f` while every `post-checkout` hook fails.
    fn with_failing_hook<T>(&self, f: impl FnOnce() -> T) -> T {
        let flag = self.hooks().join("fail");
        std::fs::write(&flag, "").unwrap();
        let out = f();
        std::fs::remove_file(&flag).unwrap();
        out
    }

    fn init(&self, dir: &Path) {
        git(dir, &["init", "-q", "-b", "main"]);
        let mut config = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join(".git/config"))
            .unwrap();
        write!(
            config,
            "[core]\n\tautocrlf = false\n\thooksPath = {}\n\
             [diff]\n\talgorithm = myers\n[gc]\n\tauto = 0\n",
            self.hooks().display()
        )
        .unwrap();
    }

    fn backend<'a>(&self, git: &'a Git, test_cmd: &str) -> GitBackend<'a> {
        GitBackend {
            git,
            remote: None,
            main: "main".into(),
            test_cmd: test_cmd.into(),
            yonk: self.driver(),
            strict_check: None,
            slots: Default::default(),
        }
    }
}

// --- generated histories ---------------------------------------------------

/// Path to (executable, content).
type Tree = BTreeMap<String, (bool, Vec<u8>)>;

/// Indexes are taken modulo what they index, so every plan is valid.
#[derive(Debug, Clone)]
enum Op {
    Edit {
        file: usize,
        line: usize,
    },
    Add {
        name: usize,
    },
    Delete {
        file: usize,
    },
    Rename {
        file: usize,
        name: usize,
    },
    Chmod {
        file: usize,
    },
    BlankLine {
        file: usize,
    },
    Truncate {
        file: usize,
        at: usize,
    },
    Garbage {
        file: usize,
        at: usize,
        bytes: Vec<u8>,
    },
}

#[derive(Debug, Clone)]
struct Branch {
    ops: Vec<Op>,
    /// Fork from this earlier branch instead of the base.
    stacked_on: Option<usize>,
}

#[derive(Debug, Clone)]
struct Plan {
    /// What main changed after the branches forked.
    main: Vec<Op>,
    branches: Vec<Branch>,
    /// Queue the branches last to first.
    reverse: bool,
    batch_sizes: Vec<usize>,
}

fn op() -> impl Strategy<Value = Op> {
    let i = || 0usize..64;
    let byte = prop_oneof![1 => Just(0u8), 2 => Just(0xffu8), 2 => any::<u8>()];
    prop_oneof![
        10 => (i(), i()).prop_map(|(file, line)| Op::Edit { file, line }),
        2 => i().prop_map(|name| Op::Add { name }),
        1 => i().prop_map(|file| Op::Delete { file }),
        3 => (i(), i()).prop_map(|(file, name)| Op::Rename { file, name }),
        1 => i().prop_map(|file| Op::Chmod { file }),
        1 => i().prop_map(|file| Op::BlankLine { file }),
        1 => (i(), 0usize..400).prop_map(|(file, at)| Op::Truncate { file, at }),
        1 => (i(), 0usize..400, prop::collection::vec(byte, 1..6))
            .prop_map(|(file, at, bytes)| Op::Garbage { file, at, bytes }),
    ]
}

fn plan() -> impl Strategy<Value = Plan> {
    let branch = (
        prop::collection::vec(op(), 1..4),
        prop::option::weighted(0.25, 0usize..8),
    )
        .prop_map(|(ops, stacked_on)| Branch { ops, stacked_on });
    (
        prop::collection::vec(op(), 0..3),
        prop::collection::vec(branch, 2..6),
        prop::bool::weighted(0.3),
        prop::collection::vec(1usize..4, 5),
    )
        .prop_map(|(main, branches, reverse, batch_sizes)| Plan {
            main,
            branches,
            reverse,
            batch_sizes,
        })
}

const NEW_NAMES: [&str; 6] = [
    "new.txt",
    "new.py",
    "lib/new.ts",
    "docs/a b.txt",
    "über.txt",
    "src/moved.py",
];

fn base_tree() -> Tree {
    let lines = |tag: &str| -> String { (0..12).map(|i| format!("{tag} line {i}\n")).collect() };
    let py: String = ["alpha", "beta"]
        .iter()
        .map(|f| {
            let body: String = (0..5).map(|i| format!("    {f}{i} = {i}\n")).collect();
            format!("def {f}():\n{body}    return {f}0\n\n\n")
        })
        .collect();
    let ts: String = ["gamma", "delta"]
        .iter()
        .map(|f| {
            let body: String = (0..5).map(|i| format!("  let {f}{i} = {i};\n")).collect();
            format!("export function {f}() {{\n{body}  return {f}0;\n}}\n\n")
        })
        .collect();
    let mut bin = b"\x00\x01\xff\n".to_vec();
    bin.extend(lines("bin").bytes());
    [
        ("notes.txt", lines("notes").into_bytes()),
        ("src/app.py", py.into_bytes()),
        ("src/util.ts", ts.into_bytes()),
        ("with space.txt", lines("space").into_bytes()),
        ("naïve.txt", lines("accent").into_bytes()),
        ("logo.bin", bin),
    ]
    .into_iter()
    .map(|(path, bytes)| (path.to_string(), (false, bytes)))
    .collect()
}

fn mark(author: &str) -> String {
    format!("mark-{author}-")
}

/// A line by `author`, valid inside a function of `path`'s language.
fn marked_line(path: &str, author: &str, n: usize) -> String {
    let mark = mark(author);
    match path.rsplit('.').next() {
        Some("py") => format!("    v{n} = \"{mark}{n}\"\n"),
        Some("ts") => format!("  let v{n} = \"{mark}{n}\";\n"),
        _ => format!("{mark}{n}\n"),
    }
}

/// Applies `op`; false if there was nothing to apply it to.
fn apply(tree: &mut Tree, op: &Op, author: &str) -> bool {
    let nth = |i: usize| tree.keys().nth(i % tree.len().max(1)).cloned();
    match op {
        Op::Add { name } => {
            let path = NEW_NAMES[name % NEW_NAMES.len()];
            if tree.contains_key(path) {
                return false;
            }
            let text: String = (0..8).map(|n| marked_line(path, author, n)).collect();
            tree.insert(path.into(), (false, text.into_bytes()));
        }
        Op::Delete { file } => {
            let Some(path) = nth(*file) else { return false };
            tree.remove(&path);
        }
        Op::Rename { file, name } => {
            let to = NEW_NAMES[name % NEW_NAMES.len()];
            let Some(path) = nth(*file).filter(|_| !tree.contains_key(to)) else {
                return false;
            };
            let entry = tree.remove(&path).unwrap();
            tree.insert(to.into(), entry);
        }
        Op::Edit { file, .. }
        | Op::Chmod { file }
        | Op::BlankLine { file }
        | Op::Truncate { file, .. }
        | Op::Garbage { file, .. } => {
            let Some(path) = nth(*file) else { return false };
            let (exec, bytes) = tree.get_mut(&path).unwrap();
            match op {
                Op::Edit { line, .. } => {
                    let mut lines: Vec<Vec<u8>> = bytes
                        .split_inclusive(|b| *b == b'\n')
                        .map(Into::into)
                        .collect();
                    let n = line % lines.len().max(1);
                    let new = marked_line(&path, author, n).into_bytes();
                    match lines.get_mut(n) {
                        Some(old) => *old = new,
                        None => lines.push(new),
                    }
                    *bytes = lines.concat();
                }
                Op::Chmod { .. } => *exec = !*exec,
                Op::BlankLine { .. } => {
                    let at = bytes.windows(2).position(|w| w == b"\n\n");
                    bytes.insert(at.map_or(0, |at| at + 1), b'\n');
                }
                Op::Truncate { at, .. } => bytes.truncate(at % (bytes.len() + 1)),
                Op::Garbage { at, bytes: new, .. } => {
                    let at = at % (bytes.len() + 1);
                    bytes.splice(at..at, new.iter().copied());
                }
                _ => unreachable!(),
            }
        }
    }
    true
}

/// A plan with its trees worked out.
struct History {
    base: Tree,
    main: Tree,
    heads: Vec<Tree>,
    parents: Vec<Option<usize>>,
    /// Which branches renamed a file.
    renames: Vec<bool>,
}

impl History {
    fn new(plan: &Plan) -> History {
        let base = base_tree();
        let mut main = base.clone();
        for op in &plan.main {
            apply(&mut main, op, "main");
        }
        let mut h = History {
            base,
            main,
            heads: Vec::new(),
            parents: Vec::new(),
            renames: Vec::new(),
        };
        for (i, branch) in plan.branches.iter().enumerate() {
            let parent = branch.stacked_on.filter(|_| i > 0).map(|p| p % i);
            let mut tree = parent.map_or(&h.base, |p| &h.heads[p]).clone();
            let mut renamed = false;
            for op in &branch.ops {
                let applied = apply(&mut tree, op, &i.to_string());
                renamed |= applied && matches!(op, Op::Rename { .. });
            }
            h.heads.push(tree);
            h.parents.push(parent);
            h.renames.push(renamed);
        }
        h
    }

    /// `i` and every branch below it.
    fn lineage(&self, i: usize) -> BTreeSet<usize> {
        std::iter::successors(Some(i), |i| self.parents[*i]).collect()
    }

    /// The history for `git fast-import`: `main~1` is the base and `pr-<i>`
    /// the branches.
    fn stream(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut commit = |name: &str, mark: usize, from: Option<usize>, tree: &Tree| {
            let msg = format!("{name} {mark}");
            write!(
                out,
                "commit refs/heads/{name}\nmark :{mark}\n\
                 committer t <t@example.com> {} +0000\ndata {}\n{msg}\n",
                1_700_000_000 + mark,
                msg.len()
            )
            .unwrap();
            if let Some(from) = from {
                writeln!(out, "from :{from}").unwrap();
            }
            out.extend(b"deleteall\n");
            for (path, (exec, bytes)) in tree {
                let mode = if *exec { "100755" } else { "100644" };
                writeln!(out, "M {mode} inline {path}\ndata {}", bytes.len()).unwrap();
                out.extend(bytes);
                out.push(b'\n');
            }
            out.push(b'\n');
        };
        commit("main", 1, None, &self.base);
        commit("main", 2, Some(1), &self.main);
        for (i, tree) in self.heads.iter().enumerate() {
            let from = self.parents[i].map_or(1, |p| p + 3);
            commit(&format!("pr-{i}"), i + 3, Some(from), tree);
        }
        out
    }
}

fn changed(a: &Tree, b: &Tree) -> BTreeSet<String> {
    a.keys()
        .chain(b.keys())
        .filter(|p| a.get(*p) != b.get(*p))
        .cloned()
        .collect()
}

// --- what must not change --------------------------------------------------

/// Path to (mode, content).
type Files = BTreeMap<PathBuf, (u32, Vec<u8>)>;

/// Everything of the user's that the queue must leave alone.
struct Snapshot {
    head: Vec<u8>,
    index: Vec<u8>,
    files: Files,
    refs: BTreeMap<String, String>,
    /// The files of `.git/worktrees`, where git registers them.
    worktrees: BTreeSet<PathBuf>,
    leftovers: BTreeSet<String>,
}

impl Snapshot {
    fn take(dir: &Path) -> Snapshot {
        // All read from disk: a git command may refresh the index, and two
        // more processes per snapshot would add half to the test's time.
        let dot_git = dir.join(".git");
        let packed = std::fs::read_to_string(dot_git.join("packed-refs")).unwrap_or_default();
        let mut refs: BTreeMap<String, String> = packed
            .lines()
            .filter(|l| !l.starts_with(['#', '^']))
            .filter_map(|l| l.split_once(' '))
            .map(|(id, name)| (name.to_string(), id.to_string()))
            .collect();
        for (path, (_, id)) in files_in(&dot_git.join("refs"), None) {
            let name = path.strip_prefix(&dot_git).unwrap().to_str().unwrap();
            refs.insert(name.into(), String::from_utf8(id).unwrap().trim().into());
        }
        Snapshot {
            head: std::fs::read(dot_git.join("HEAD")).unwrap(),
            index: std::fs::read(dot_git.join("index")).unwrap(),
            files: files_in(dir, Some(&dot_git)),
            refs,
            worktrees: files_in(&dot_git.join("worktrees"), None)
                .into_keys()
                .collect(),
            leftovers: leftovers(),
        }
    }
}

/// Every file under `dir` (none if it doesn't exist) but those in `skip`.
fn files_in(dir: &Path, skip: Option<&Path>) -> Files {
    let mut files = Files::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).into_iter().flatten() {
            let path = entry.unwrap().path();
            if Some(path.as_path()) == skip {
                continue;
            }
            let meta = std::fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                stack.push(path);
            } else {
                let bytes = std::fs::read(&path).unwrap();
                files.insert(path, (meta.permissions().mode(), bytes));
            }
        }
    }
    files
}

impl Snapshot {
    /// Fails, naming what differs, unless the repository still looks so.
    fn check(&self, dir: &Path, when: &str) -> TestCaseResult {
        let now = Snapshot::take(dir);
        prop_assert_eq!(&now.leftovers, &self.leftovers, "left behind {}", when);
        prop_assert_eq!(&now.worktrees, &self.worktrees, "worktrees {}", when);
        prop_assert_eq!(&now.refs, &self.refs, "refs {}", when);
        prop_assert!(now.head == self.head, "HEAD changed {}", when);
        prop_assert!(now.index == self.index, "the index changed {}", when);
        prop_assert!(now.files == self.files, "the checkout changed {}", when);
        Ok(())
    }
}

/// The backend's temp files and worktrees of this process that still exist.
fn leftovers() -> BTreeSet<String> {
    let pid = format!("-{}-", std::process::id());
    std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("yonk-queue-") && name.contains(&pid))
        .collect()
}

/// The user's repository: on `scratch` (at the base), with one staged, one
/// unstaged and one untracked change.
fn user_repo(tools: &Tools, history: &History) -> (TempDir, Git) {
    let dir = TempDir::new("qgit-user");
    tools.init(&dir);
    git_bytes(&dir, &["fast-import", "--quiet"], Some(&history.stream()));
    git(&dir, &["checkout", "-q", "-b", "scratch", "main~1"]);
    std::fs::write(dir.join("staged.txt"), "staged\n").unwrap();
    git(&dir, &["add", "staged.txt"]);
    std::fs::write(dir.join("notes.txt"), "unstaged\n").unwrap();
    std::fs::write(dir.join("untracked.txt"), "untracked\n").unwrap();
    let repo = Git {
        repo: dir.path().to_path_buf(),
    };
    (dir, repo)
}

/// The same commits (and ids), for plain `git merge` in a detached checkout.
fn oracle_repo(tools: &Tools, history: &History) -> TempDir {
    let dir = TempDir::new("qgit-oracle");
    tools.init(&dir);
    git_bytes(&dir, &["fast-import", "--quiet"], Some(&history.stream()));
    git(&dir, &["checkout", "-q", "--detach", "main"]);
    dir
}

// --- the history property --------------------------------------------------

/// Proof that the generator reaches the code under test.
#[derive(Default, Debug)]
struct Reach {
    clean_multi: Cell<usize>,
    conflicts: Cell<usize>,
    rejects: Cell<usize>,
    clean_renames: Cell<usize>,
    clean_stacked: Cell<usize>,
    clean_binary: Cell<usize>,
    entity_touches: Cell<usize>,
}

fn bump(cell: &Cell<usize>, by: usize) {
    cell.set(cell.get() + by);
}

/// Merge `head` into the oracle's checkout: `false` on a conflict.
fn oracle_merge(oracle: &Path, head: &str) -> bool {
    // ort defaults to histogram diffs, `git merge-file` to myers.
    let args = [
        "merge",
        "--no-ff",
        "--no-edit",
        "-q",
        "-s",
        "ort",
        "-X",
        "diff-algorithm=myers",
        head,
    ];
    let out = git_out(oracle, &args, None);
    match out.status.code() {
        Some(0) => true,
        Some(1) => false,
        _ => panic!("git merge: {}", String::from_utf8_lossy(&out.stderr)),
    }
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

fn check_history(tools: &Tools, reach: &Reach, plan: &Plan) -> TestCaseResult {
    let history = History::new(plan);
    let ((user, repo), oracle) = std::thread::scope(|s| {
        let user = s.spawn(|| user_repo(tools, &history));
        let oracle = oracle_repo(tools, &history);
        (user.join().unwrap(), oracle)
    });

    let n = history.heads.len();
    let mut names = vec!["main".to_string(), "main~1".into()];
    names.extend((0..n).map(|i| format!("pr-{i}")));
    let mut args = vec!["rev-parse"];
    args.extend(names.iter().map(String::as_str));
    let ids: Vec<String> = git(&user, &args).lines().map(Into::into).collect();
    let [main, base] = [ids[0].clone(), ids[1].clone()];
    let heads = &ids[2..];
    let mut expected = Snapshot::take(&user);

    // Touches: exactly the files the branch changed since it left main.
    let mut entries = Vec::new();
    for (i, head) in heads.iter().enumerate() {
        let touches = touches(&repo, &main, head).unwrap();
        let named: BTreeSet<String> = touches.iter().map(|t| t.path.clone()).collect();
        prop_assert_eq!(
            &named,
            &changed(&history.base, &history.heads[i]),
            "pr {}",
            i
        );
        bump(
            &reach.entity_touches,
            touches.iter().filter(|t| t.entity.is_some()).count(),
        );
        entries.push(Entry {
            pr: i as u64 + 1,
            head: head.clone(),
            touches,
        });
    }
    expected.check(&user, "after touches")?;

    let pass_cmd = r#"test "$(git rev-parse HEAD)" = "$YONK_QUEUE_CANDIDATE" &&
        test -z "$(git status --porcelain)""#;
    let mut backend = tools.backend(&repo, pass_cmd);
    let mut order: Vec<usize> = (0..n).collect();
    if plan.reverse {
        order.reverse();
    }
    let mut tip = main;
    let mut on_main: BTreeSet<usize> = BTreeSet::new();
    let mut tested = false;
    let mut sizes = plan.batch_sizes.iter().cycle();
    while !order.is_empty() {
        let size = (*sizes.next().unwrap()).min(order.len());
        let mut batch: Vec<usize> = order.drain(..size).collect();
        while !batch.is_empty() {
            let refs: Vec<&Entry> = batch.iter().map(|i| &entries[*i]).collect();
            let built = backend.build(&tip, &refs).unwrap();
            expected.check(&user, "after build")?;

            if let Some(k) = batch.iter().position(|i| on_main.contains(i)) {
                let reason = "already on main".to_string();
                prop_assert_eq!(
                    built,
                    Build::Reject {
                        pr: refs[k].pr,
                        reason
                    }
                );
                bump(&reach.rejects, 1);
                batch.remove(k);
                continue;
            }
            let start = git(&oracle, &["rev-parse", "HEAD"]);
            let clash = batch
                .iter()
                .position(|i| !oracle_merge(&oracle, &heads[*i]));
            if let Some(k) = clash {
                let Build::Conflict(why) = &built else {
                    return Err(TestCaseError::fail(format!(
                        "git merge conflicts on PR #{}, the queue says {built:?}",
                        refs[k].pr
                    )));
                };
                // It names the PRs merged before it, and only those.
                let ahead: Vec<String> = refs[..k].iter().map(|e| format!("#{}", e.pr)).collect();
                let with = match k {
                    0 => "main".to_string(),
                    _ => format!("main + {}", ahead.join(" ")),
                };
                let want = format!("PR #{} conflicts with {with}: ", refs[k].pr);
                prop_assert!(why.starts_with(&want), "{} / {}", why, want);
                bump(&reach.conflicts, 1);
                git(&oracle, &["reset", "-q", "--hard", start.trim()]);
                git(&oracle, &["clean", "-fdxq"]);
                batch.remove(k);
                continue;
            }
            let Build::Merged(candidate) = built else {
                return Err(TestCaseError::fail(format!(
                    "git merge is clean, the queue says {built:?}"
                )));
            };

            // The same tree, through one merge commit per PR in queue order.
            let range = format!("{tip}..{candidate}");
            let log = git(
                &user,
                &[
                    "log",
                    "--first-parent",
                    "--reverse",
                    "--format=%H %T %P",
                    &range,
                ],
            );
            let commits: Vec<Vec<&str>> = log.lines().map(|l| l.split(' ').collect()).collect();
            let mut parent = tip.as_str();
            prop_assert_eq!(commits.len(), batch.len());
            for (commit, i) in commits.iter().zip(&batch) {
                prop_assert_eq!(&commit[2..], &[parent, heads[*i].as_str()][..]);
                parent = commit[0];
            }
            let tree = git(&oracle, &["rev-parse", "HEAD^{tree}"]);
            prop_assert_eq!(commits[batch.len() - 1][1], tree.trim());

            if !tested {
                tested = true;
                let verdict = backend.test(&tip, &candidate, &refs).unwrap();
                prop_assert_eq!(verdict, Verdict::Pass);
                expected.check(&user, "after a passing test")?;
                backend.test_cmd = "exit 1".into();
                let verdict = backend.test(&tip, &candidate, &refs).unwrap();
                prop_assert!(matches!(verdict, Verdict::Fail(_)), "{:?}", verdict);
                expected.check(&user, "after a failing test")?;
                backend.test_cmd = pass_cmd.into();
                let res = tools.with_failing_hook(|| backend.test(&tip, &candidate, &refs));
                prop_assert!(res.is_err(), "{:?}", res);
                expected.check(&user, "after a failing hook")?;
            }

            // `base` is never main's tip.
            prop_assert!(!backend.land(&base, &candidate).unwrap());
            expected.check(&user, "after a stale land")?;
            prop_assert!(backend.land(&tip, &candidate).unwrap());
            expected
                .refs
                .insert("refs/heads/main".into(), candidate.clone());
            expected.check(&user, "after landing")?;
            prop_assert_eq!(&backend.tip().unwrap(), &candidate);
            tip = candidate;

            if batch.len() > 1 {
                bump(&reach.clean_multi, 1);
            }
            for i in &batch {
                let odd = |p: &String| {
                    history.heads[*i]
                        .get(p)
                        .is_some_and(|(_, b)| b.contains(&0) || std::str::from_utf8(b).is_err())
                };
                let files = changed(&history.base, &history.heads[*i]);
                bump(&reach.clean_renames, history.renames[*i].into());
                bump(&reach.clean_stacked, history.parents[*i].is_some().into());
                bump(&reach.clean_binary, files.iter().any(odd).into());
                on_main.extend(history.lineage(*i));
            }
            break;
        }
    }

    // Nothing of a dropped branch is on main, by content or by name.
    let tar = git_bytes(&user, &["archive", "--format=tar", &tip], None);
    for i in (0..n).filter(|i| !on_main.contains(i)) {
        prop_assert!(!contains(&tar, &mark(&i.to_string())), "pr {} leaked", i);
    }
    Ok(())
}

#[test]
fn builds_what_git_merge_builds() {
    let _lock = lock();
    let tools = Tools::new();
    let reach = Reach::default();
    let config = config(HISTORY_CASES);
    TestRunner::new(config)
        .run(&plan(), |plan| check_history(&tools, &reach, &plan))
        .unwrap_or_else(|e| panic!("{e}"));
    let driver = tools.driver_runs();
    println!("driver runs: {driver}, {reach:?}");
    // About a third of what 64 cases reach.
    for (what, seen, min) in [
        ("driver runs", driver, 35),
        ("clean batches of 2 or more", reach.clean_multi.get(), 15),
        ("conflicts", reach.conflicts.get(), 20),
        ("rejects", reach.rejects.get(), 1),
        ("clean renames", reach.clean_renames.get(), 15),
        ("clean stacked branches", reach.clean_stacked.get(), 11),
        ("clean binary files", reach.clean_binary.get(), 17),
        ("entity touches", reach.entity_touches.get(), 30),
    ] {
        assert!(seen >= min, "only {seen} {what}, want {min}: {reach:?}");
    }
}

// --- garbage input ---------------------------------------------------------

fn fixed_history(branches: Vec<Vec<Op>>) -> History {
    History::new(&Plan {
        main: Vec::new(),
        branches: branches
            .into_iter()
            .map(|ops| Branch {
                ops,
                stacked_on: None,
            })
            .collect(),
        reverse: false,
        batch_sizes: vec![1],
    })
}

#[test]
fn garbage_heads() {
    let _lock = lock();
    let tools = Tools::new();
    let (user, repo) = user_repo(
        &tools,
        &fixed_history(vec![vec![Op::Edit { file: 2, line: 2 }]]),
    );
    let main = git(&user, &["rev-parse", "main"]).trim().to_string();
    let real = git(&user, &["rev-parse", "pr-0"]).trim().to_string();
    let expected = Snapshot::take(&user);
    let garbage = prop_oneof![
        4 => any::<String>(),
        2 => "[-:^~@{}/.*?\\[ \\n\u{0}a-z0-9]{0,12}",
        1 => "-{1,2}[a-z]{1,8}(=[a-z]{0,4})?",
        1 => Just(String::new()),
        1 => (0usize..40).prop_map({
            let real = real.clone();
            move |n| real[..n].to_string()
        }),
        1 => (0usize..40, "[g-z\u{0} é]").prop_map({
            let real = real.clone();
            move |(n, c)| format!("{}{c}{}", &real[..n], &real[n + 1..])
        }),
    ];
    let (unknown, known) = (Cell::new(0), Cell::new(0));
    TestRunner::new(config(256))
        .run(&garbage, |head| {
            let resolved = repo.rev_parse(&head);
            let _ = touches(&repo, &main, &head);
            let _ = touches(&repo, &head, &real);
            let entry = Entry {
                pr: 1,
                head: head.clone(),
                touches: Vec::new(),
            };
            let built = tools.backend(&repo, "true").build(&main, &[&entry]);
            if matches!(resolved, Ok(Some(_))) {
                bump(&known, 1);
            } else {
                bump(&unknown, 1);
                prop_assert!(!matches!(built, Ok(Build::Merged(_))), "{:?}", built);
            }
            expected.check(&user, "after garbage")?;
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    // Id prefixes of four digits or more may resolve.
    assert!(
        unknown.get() >= 150 && known.get() >= 1,
        "{unknown:?} {known:?}"
    );
}

#[test]
fn sh_quote_round_trips() {
    let text = prop_oneof![
        1 => any::<String>(),
        3 => "-?['\"\\\\$`%\n\r\t !*~#&;|<>(){}a-zé]{0,24}",
    ]
    .prop_map(|s| s.replace('\0', ""));
    let quotes = Cell::new(0);
    TestRunner::new(config(256))
        .run(&text, |text| {
            bump(&quotes, text.contains('\'').into());
            let out = Command::new("sh")
                .arg("-c")
                .arg(format!("printf %s {}", sh_quote(&text)))
                .output()
                .unwrap();
            prop_assert!(out.status.success() && out.stderr.is_empty(), "{:?}", out);
            prop_assert_eq!(OsStr::from_bytes(&out.stdout), OsStr::new(&text));
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(quotes.get() >= 30, "only {quotes:?} texts with a quote");
}

// --- regressions -----------------------------------------------------------

/// Git expands `%A` in a driver command even inside quotes, so a driver
/// under a path with a `%` was never found.
#[test]
fn driver_path_with_a_percent_sign() {
    let _lock = lock();
    let tools = Tools::new();
    let edit = |line| vec![Op::Edit { file: 2, line }];
    let (user, repo) = user_repo(&tools, &fixed_history(vec![edit(1), edit(9)]));
    let main = git(&user, &["rev-parse", "main"]).trim().to_string();
    let entries: Vec<Entry> = (0..2)
        .map(|i| Entry {
            pr: i + 1,
            head: git(&user, &["rev-parse", &format!("pr-{i}")]).trim().into(),
            touches: Vec::new(),
        })
        .collect();
    let refs: Vec<&Entry> = entries.iter().collect();
    let built = tools.backend(&repo, "true").build(&main, &refs).unwrap();
    assert!(matches!(built, Build::Merged(_)), "{built:?}");
    assert_eq!(tools.driver_runs(), 1);
}

/// A failing `post-checkout` hook makes `git worktree add` exit non-zero but
/// keep the worktree, which then leaked.
#[test]
fn failed_worktree_add_leaves_nothing() {
    let _lock = lock();
    let tools = Tools::new();
    let (user, repo) = user_repo(&tools, &fixed_history(Vec::new()));
    let main = git(&user, &["rev-parse", "main"]).trim().to_string();
    let before = Snapshot::take(&user);
    let ran = tools.dir.join("ran");
    let mut backend = tools.backend(&repo, &format!("touch '{}'", ran.display()));
    let res = tools.with_failing_hook(|| backend.test(&main, &main, &[]));
    let err = res.unwrap_err().to_string();
    assert!(err.contains("worktree add"), "{err}");
    assert!(!ran.exists(), "the tests ran in a half-made worktree");
    before.check(&user, "after a failing hook").unwrap();
}

/// A change no entity shows (only the mode, only blank lines between
/// functions) still touches the file.
#[test]
fn touches_changes_outside_every_entity() {
    let _lock = lock();
    let tools = Tools::new();
    let base = base_tree();
    for path in ["src/app.py", "src/util.ts"] {
        let file = base.keys().position(|p| p == path).unwrap();
        for op in [Op::Chmod { file }, Op::BlankLine { file }] {
            let what = format!("{op:?} on {path}");
            let (_user, repo) = user_repo(&tools, &fixed_history(vec![vec![op]]));
            let got = touches(&repo, "main", "pr-0").unwrap();
            assert_eq!(got, [Touch::file(path)], "{what}");
        }
    }
}
