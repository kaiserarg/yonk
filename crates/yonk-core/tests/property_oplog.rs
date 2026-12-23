//! `yonk undo` on random repositories: it restores the branch, HEAD, the
//! index and every non-ignored file exactly, an undo can be undone, `plan`
//! changes nothing, and a corrupt snapshot is an error, never a panic.
use proptest::{
    prelude::*,
    sample::Index,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::{
    cell::Cell,
    collections::BTreeMap,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU32, AtomicUsize, Ordering},
    thread,
    time::{Duration, SystemTime},
};
use yonk_core::oplog::{list, plan, record, undo, KEEP};

/// `cases` unless `PROPTEST_CASES` is set. Fewer than the usual 256: a case
/// builds a repository and spawns about 200 gits, so 256 would take minutes.
fn config(cases: u32) -> Config {
    let env = Config::default();
    Config {
        cases: match std::env::var_os("PROPTEST_CASES") {
            Some(_) => env.cases,
            None => cases,
        },
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        max_shrink_iters: 200,
        ..env
    }
}

/// Runs the property over `config.cases` cases (rounded up) in four threads,
/// as nearly all the time goes to waiting for git. Each has its own seed, so
/// the run is as deterministic as one runner's.
fn run_sharded<S: Strategy>(
    config: &Config,
    strategy: impl Fn() -> S + Sync,
    check: impl Fn(S::Value) -> Result<(), TestCaseError> + Sync,
) {
    const SHARDS: u32 = 4;
    thread::scope(|scope| {
        for i in 0..SHARDS {
            let (strategy, check) = (&strategy, &check);
            let config = Config {
                cases: config.cases.div_ceil(SHARDS),
                rng_seed: match config.rng_seed {
                    RngSeed::Fixed(seed) => RngSeed::Fixed(seed.wrapping_add(u64::from(i))),
                    random => random,
                },
                ..config.clone()
            };
            scope.spawn(move || {
                TestRunner::new(config)
                    .run(&strategy(), check)
                    .unwrap_or_else(|e| panic!("{e}"));
            });
        }
    });
}

const NAMES: [&str; 7] = [
    "a.txt",
    "d/b.txt",
    "p",
    "p/q",
    "é ü.txt",
    "日本.py",
    "-x [1].txt",
];
const IGNORED: [&str; 3] = ["ign/x", "top.ign", "d/y.ign"];
/// `one` and `two` have the same size, so only a careful stat tells them apart.
const CONTENTS: [&[u8]; 5] = [
    b"one\n",
    b"two\n",
    b"",
    b"crlf\r\nline\r\n",
    b"\0bin\xff\xfe\n\0",
];

#[derive(Clone, Debug)]
struct Body {
    content: usize,
    exec: bool,
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Tracked,
    Staged,
    StagedNew,
    Unstaged,
    StagedThenEdited,
    Untracked,
    Deleted,
    DeletedStaged,
}

#[derive(Clone, Debug)]
struct FileSpec {
    name: usize,
    kind: Kind,
    /// The base, staged and worktree versions, as far as `kind` has them.
    bodies: [Body; 3],
}

#[derive(Clone, Debug)]
enum Change {
    /// Edits the file, or adds it.
    Write(usize, Body),
    Delete(Index),
    /// Flips the executable bit.
    Chmod(Index),
    Stage(Index),
    StageAll,
    Commit {
        all: bool,
    },
    SwitchSide,
    SwitchNew,
    Detach,
    /// Same bytes, new mtime, then `git add` when tracked.
    Touch(Index),
}

#[derive(Clone, Debug)]
struct Case {
    files: Vec<FileSpec>,
    ignored: Vec<usize>,
    full_log: bool,
    changes: Vec<Change>,
    /// Record again, make these changes too, and undo both ops.
    more: Option<Vec<Change>>,
}

fn body() -> impl Strategy<Value = Body> {
    let content = prop_oneof![4 => Just(0usize), 4 => Just(1usize), 3 => 2usize..CONTENTS.len()];
    (content, prop::bool::weighted(0.4)).prop_map(|(content, exec)| Body { content, exec })
}

fn file() -> impl Strategy<Value = FileSpec> {
    let kind = prop_oneof![
        2 => Just(Kind::Tracked),
        2 => Just(Kind::Staged),
        1 => Just(Kind::StagedNew),
        4 => Just(Kind::Unstaged),
        4 => Just(Kind::StagedThenEdited),
        2 => Just(Kind::Untracked),
        1 => Just(Kind::Deleted),
        1 => Just(Kind::DeletedStaged),
    ];
    let name = prop_oneof![1 => 0..NAMES.len(), 1 => 2usize..4];
    (name, kind, [body(), body(), body()]).prop_map(|(name, kind, bodies)| FileSpec {
        name,
        kind,
        bodies,
    })
}

fn change() -> impl Strategy<Value = Change> {
    let name = prop_oneof![1 => 0..NAMES.len(), 2 => 2usize..4];
    prop_oneof![
        6 => (name, body()).prop_map(|(n, b)| Change::Write(n, b)),
        2 => any::<Index>().prop_map(Change::Delete),
        3 => any::<Index>().prop_map(Change::Chmod),
        2 => any::<Index>().prop_map(Change::Stage),
        1 => Just(Change::StageAll),
        3 => any::<bool>().prop_map(|all| Change::Commit { all }),
        2 => Just(Change::SwitchSide),
        1 => Just(Change::SwitchNew),
        1 => Just(Change::Detach),
        1 => any::<Index>().prop_map(Change::Touch),
    ]
}

fn case() -> impl Strategy<Value = Case> {
    let changes = || prop::collection::vec(change(), 1..5);
    let touches = prop::collection::vec(any::<Index>().prop_map(Change::Touch), 1..3);
    (
        prop::collection::vec(file(), 1..6),
        prop::sample::subsequence(vec![0, 1, 2], 0..=IGNORED.len()),
        prop::bool::weighted(0.25),
        prop_oneof![
            1 => touches.prop_map(|t| (t, None)),
            6 => (changes(), prop::option::weighted(0.35, changes())),
        ],
    )
        .prop_map(|(files, ignored, full_log, (changes, more))| {
            // `p` and `p/q` can't exist together; keep the first of a name.
            let mut kept: Vec<FileSpec> = Vec::new();
            for f in files {
                let clash = |g: &FileSpec| {
                    let (a, b) = (NAMES[f.name], NAMES[g.name]);
                    a == b || (a.starts_with('p') && b.starts_with('p'))
                };
                if !kept.iter().any(clash) {
                    kept.push(f);
                }
            }
            Case {
                files: kept,
                ignored,
                full_log,
                changes,
                more,
            }
        })
}

/// A repository in its own temp dir, removed on drop.
struct Repo {
    dir: PathBuf,
    /// During the setup every file and the index get this mtime, so each
    /// same-size edit is "racily clean".
    racy: Cell<Option<SystemTime>>,
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn is_exec(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::metadata(path).unwrap().permissions().mode() & 0o100 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

fn set_exec(path: &Path, exec: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = if exec { 0o755 } else { 0o644 };
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }
    #[cfg(not(unix))]
    let _ = (path, exec);
}

/// (bytes, executable).
type File = (Vec<u8>, bool);
type Files = BTreeMap<String, File>;

#[derive(Clone, Debug, PartialEq)]
struct State {
    branch: String,
    head: String,
    index: String,
    status: String,
    files: Files,
}

impl Repo {
    /// An empty repository whose local config hides the machine's: `oplog`
    /// runs its own gits, which read that config too.
    fn new() -> Repo {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("yonk-prop-oplog-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let repo = Repo {
            dir,
            racy: Cell::new(None),
        };
        repo.git(&["init", "-q", "-b", "main", "--template="]);
        let mut config = fs::File::options()
            .append(true)
            .open(repo.dir.join(".git/config"))
            .unwrap();
        config
            .write_all(
                b"[user]\n\tname = t\n\temail = t@example.invalid\n\
                  [commit]\n\tgpgsign = false\n\
                  [core]\n\tautocrlf = false\n\tfileMode = true\n\ttrustctime = false\n\
                  \tcheckStat = default\n\texcludesFile = /dev/null\n\
                  \tattributesFile = /dev/null\n\thooksPath = /dev/null\n\
                  \tfsmonitor = false\n\tuntrackedCache = false\n\
                  [gc]\n\tauto = 0\n[maintenance]\n\tauto = false\n",
            )
            .unwrap();
        fs::create_dir_all(repo.dir.join(".git/info")).unwrap();
        fs::write(repo.dir.join(".git/info/exclude"), "ign/\n*.ign\n").unwrap();
        repo
    }

    fn run(&self, args: &[&str], input: &[u8]) -> Output {
        let mut child = Command::new("git")
            .arg("--literal-pathspecs")
            .arg("-C")
            .arg(&self.dir)
            .args(args)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // A git that fails early may not read its input.
        let _ = child.stdin.take().unwrap().write_all(input);
        let out = child.wait_with_output().unwrap();
        let index = self.dir.join(".git/index");
        if let Some(t) = self.racy.get().filter(|_| index.exists()) {
            set_mtime(&index, t);
        }
        out
    }

    /// Runs a git that must succeed.
    fn git_in(&self, args: &[&str], input: &[u8]) -> String {
        let out = self.run(args, input);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "git {args:?}: {err}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn git(&self, args: &[&str]) -> String {
        self.git_in(args, b"")
    }

    /// Runs a git that may refuse (nothing to commit, a switch that would
    /// lose edits); it then changes nothing.
    fn try_git(&self, args: &[&str]) {
        self.run(args, b"");
    }

    fn write(&self, name: &str, bytes: &[u8], exec: bool) {
        let path = self.dir.join(name);
        // `p` and `p/q` replace each other.
        if path.is_dir() {
            fs::remove_dir_all(&path).unwrap();
        }
        let parent = path.parent().unwrap();
        if parent.is_file() {
            fs::remove_file(parent).unwrap();
        }
        fs::create_dir_all(parent).unwrap();
        fs::write(&path, bytes).unwrap();
        set_exec(&path, exec);
        if let Some(t) = self.racy.get() {
            set_mtime(&path, t);
        }
    }

    fn write_body(&self, name: usize, body: &Body) {
        self.write(NAMES[name], CONTENTS[body.content], body.exec);
    }

    fn state(&self) -> State {
        let branch = self.run(&["symbolic-ref", "-q", "HEAD"], b"").stdout;
        let mut files = Files::new();
        for name in self
            .git(&["ls-files", "-co", "--exclude-standard", "-z"])
            .split_terminator('\0')
        {
            let path = self.dir.join(name);
            if path.is_file() {
                files.insert(name.to_owned(), (fs::read(&path).unwrap(), is_exec(&path)));
            }
        }
        State {
            branch: String::from_utf8(branch).unwrap(),
            head: self.git(&["rev-parse", "HEAD"]),
            index: self.git(&["ls-files", "--stage", "-z"]),
            status: self.git(&["status", "--porcelain=v2", "-z", "-uall"]),
            files,
        }
    }

    /// The ignored files, with their mtimes: they are never even rewritten.
    fn ignored(&self) -> Vec<(&'static str, Vec<u8>, SystemTime)> {
        IGNORED
            .iter()
            .filter_map(|name| {
                let path = self.dir.join(name);
                let mtime = fs::metadata(&path).ok()?.modified().unwrap();
                Some((*name, fs::read(&path).unwrap(), mtime))
            })
            .collect()
    }

    /// What `plan` must leave alone besides [`State`].
    fn raw(&self) -> (Vec<u8>, String) {
        (
            fs::read(self.dir.join(".git/index")).unwrap(),
            self.git(&["for-each-ref"]),
        )
    }

    fn setup(&self, case: &Case) {
        self.racy
            .set(Some(SystemTime::now() - Duration::from_secs(100)));
        self.write("base.txt", b"base\n", false);
        for f in &case.files {
            if !matches!(f.kind, Kind::Untracked | Kind::StagedNew) {
                self.write_body(f.name, &f.bodies[0]);
            }
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "base"]);
        self.git(&["switch", "-qc", "side"]);
        self.write("base.txt", b"side\n", false);
        self.write("side.txt", b"side\n", true);
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "side"]);
        self.git(&["switch", "-q", "main"]);
        self.write("base.txt", b"base\n", false);
        self.git(&["add", "-A"]);
        for i in &case.ignored {
            self.write(IGNORED[*i], b"precious\n", false);
        }
        if case.full_log {
            let op = record(&self.dir, "old").unwrap().unwrap();
            let refs: String = (2..=KEEP)
                .map(|i| format!("create refs/yonk/oplog/main/{i:06} {}\n", op.commit))
                .collect();
            self.git_in(&["update-ref", "--stdin"], refs.as_bytes());
            assert_eq!(list(&self.dir).unwrap().len(), KEEP);
        }
        for f in &case.files {
            let name = NAMES[f.name];
            let stage = |body| {
                self.write_body(f.name, body);
                self.git(&["add", "--", name]);
            };
            match f.kind {
                Kind::Tracked => {}
                Kind::Staged | Kind::StagedNew => stage(&f.bodies[1]),
                Kind::Unstaged | Kind::Untracked => self.write_body(f.name, &f.bodies[2]),
                Kind::StagedThenEdited => {
                    stage(&f.bodies[1]);
                    self.write_body(f.name, &f.bodies[2]);
                }
                Kind::Deleted => fs::remove_file(self.dir.join(name)).unwrap(),
                Kind::DeletedStaged => drop(self.git(&["rm", "-qf", "--", name])),
            }
        }
        // From here on mtimes are real, or git itself would miss edits.
        self.racy.set(None);
    }

    /// The generated names on disk.
    fn present(&self) -> Vec<&'static str> {
        let exists = |n: &&str| self.dir.join(n).is_file();
        NAMES.into_iter().filter(exists).collect()
    }

    fn apply(&self, changes: &[Change], tag: &str) {
        for (i, change) in changes.iter().enumerate() {
            let present = self.present();
            let pick = |at: &Index| (!present.is_empty()).then(|| *at.get(&present));
            match change {
                Change::Write(name, body) => self.write_body(*name, body),
                Change::Delete(at) => {
                    if let Some(name) = pick(at) {
                        fs::remove_file(self.dir.join(name)).unwrap();
                    }
                }
                Change::Chmod(at) => {
                    let path = self.dir.join(pick(at).unwrap_or("base.txt"));
                    set_exec(&path, !is_exec(&path));
                    // A new mtime too. When git rewrites the index it doesn't
                    // mark a racily clean entry whose mode differs as well,
                    // so with `trustctime` off a bare chmod back hides the
                    // edit from git itself, and so from the op log.
                    set_mtime(&path, SystemTime::now());
                }
                Change::Stage(at) => self.try_git(&["add", "-A", "--", at.get(&NAMES)]),
                Change::StageAll => drop(self.git(&["add", "-A"])),
                Change::Commit { all } => {
                    self.try_git(&["commit", if *all { "-qam" } else { "-qm" }, "change"])
                }
                Change::SwitchSide => self.try_git(&["switch", "-q", "side"]),
                Change::SwitchNew => self.try_git(&["switch", "-qc", &format!("new-{tag}{i}")]),
                Change::Detach => self.try_git(&["switch", "-q", "--detach"]),
                Change::Touch(at) => {
                    let name = pick(at).unwrap_or("base.txt");
                    let path = self.dir.join(name);
                    // Only a file whose index entry is already current, so
                    // the state stays the same.
                    if self.git(&["status", "--porcelain", "--", name]).is_empty() {
                        fs::write(&path, fs::read(&path).unwrap()).unwrap();
                        self.git(&["add", "--", name]);
                    }
                }
            }
        }
    }
}

fn set_mtime(path: &Path, t: SystemTime) {
    // Read-only access is enough for a file's owner to set its times.
    fs::File::open(path).unwrap().set_modified(t).unwrap();
}

struct Seen(BTreeMap<&'static str, AtomicU32>);

const INTERESTING: [&str; 13] = [
    "files changed",
    "HEAD moved",
    "branch switched",
    "index changed",
    "no-op",
    "same-size racy edit",
    "p swapped",
    "exec bit changed",
    "binary",
    "non-ASCII name",
    "ignored file",
    "full log",
    "undo of two ops",
];

impl Seen {
    fn new() -> Seen {
        Seen(
            INTERESTING
                .iter()
                .map(|k| (*k, AtomicU32::new(0)))
                .collect(),
        )
    }

    fn count(&self, key: &str, hit: bool) {
        self.0[key].fetch_add(u32::from(hit), Ordering::Relaxed);
    }
}

fn check_undo(case: &Case, seen: &Seen) -> Result<(), TestCaseError> {
    let repo = Repo::new();
    let dir = repo.dir.as_path();
    repo.setup(case);
    let ignored = repo.ignored();
    let intact = |step: &str| {
        prop_assert_eq!(repo.ignored(), ignored.clone(), "ignored files, {}", step);
        let ops = list(dir).unwrap().len();
        prop_assert!(ops <= KEEP, "{} ops, {}", ops, step);
        Ok(())
    };
    // `plan` changes nothing, and is a no-op exactly when the state is `to`.
    let check_plan = |n: usize, now: &State, to: &State| {
        let raw = repo.raw();
        let p = plan(dir, n).unwrap();
        prop_assert_eq!(repo.raw(), raw, "plan changed the index or a ref");
        prop_assert_eq!(&repo.state(), now, "plan changed the state");
        prop_assert_eq!(p.is_noop(), now == to, "{:?}", p);
        intact("after plan")
    };

    let before = repo.state();
    // `None`: the state equals the full log's last op, which restores it.
    let first = record(dir, "one").unwrap();
    prop_assert!(first.is_some() || case.full_log);
    prop_assert_eq!(&repo.state(), &before, "record changed the state");
    intact("after record")?;
    repo.apply(&case.changes, "a");
    let mut n = 1;
    if let Some(more) = &case.more {
        n += usize::from(record(dir, "two").unwrap().is_some());
        intact("after the second record")?;
        repo.apply(more, "b");
    }
    let after = repo.state();

    check_plan(n, &after, &before)?;
    undo(dir, n).unwrap();
    prop_assert_eq!(&repo.state(), &before, "undo");
    intact("after undo")?;

    check_plan(1, &before, &after)?;
    undo(dir, 1).unwrap();
    prop_assert_eq!(&repo.state(), &after, "undo of the undo");
    intact("after the second undo")?;

    let any_file = |f: &dyn Fn(&str, &File) -> bool| {
        let mut all = before.files.iter().chain(&after.files);
        all.any(|(name, file)| f(name, file))
    };
    let racy = case.files.iter().any(|f| {
        let from = match f.kind {
            Kind::Unstaged => &f.bodies[0],
            Kind::StagedThenEdited => &f.bodies[1],
            _ => return false,
        };
        matches!((from.content, f.bodies[2].content), (0, 1) | (1, 0))
    });
    let has = |s: &State, name: &str| s.files.contains_key(name);
    seen.count("files changed", before.files != after.files);
    seen.count("HEAD moved", before.head != after.head);
    seen.count("branch switched", before.branch != after.branch);
    seen.count("index changed", before.index != after.index);
    seen.count("no-op", before == after);
    seen.count("same-size racy edit", racy);
    seen.count(
        "p swapped",
        (has(&before, "p") && has(&after, "p/q")) || (has(&before, "p/q") && has(&after, "p")),
    );
    seen.count(
        "exec bit changed",
        before
            .files
            .iter()
            .any(|(name, f)| after.files.get(name).is_some_and(|g| g.1 != f.1)),
    );
    seen.count("binary", any_file(&|_, f| f.0.contains(&0)));
    seen.count("non-ASCII name", any_file(&|name, _| !name.is_ascii()));
    seen.count("ignored file", !ignored.is_empty());
    seen.count("full log", case.full_log);
    seen.count("undo of two ops", n == 2);
    Ok(())
}

#[test]
fn undo_restores_the_state_and_can_be_undone() {
    let config = config(64);
    let least = config.cases / 16;
    let seen = Seen::new();
    run_sharded(&config, case, |case| check_undo(&case, &seen));
    let counts: Vec<_> = seen
        .0
        .iter()
        .map(|(k, n)| (*k, n.load(Ordering::Relaxed)))
        .collect();
    println!("{counts:?}");
    assert!(
        counts.iter().all(|(_, n)| *n >= least),
        "want at least {least} of each: {counts:?}"
    );
}

#[derive(Clone, Debug)]
enum Damage {
    Truncate(&'static str, Index),
    Replace(&'static str, Vec<u8>),
    NoWorktree,
}

fn damage() -> impl Strategy<Value = Damage> {
    let entry = || prop_oneof![Just("refs"), Just("index")];
    prop_oneof![
        4 => (entry(), any::<Index>()).prop_map(|(e, at)| Damage::Truncate(e, at)),
        4 => (entry(), prop::collection::vec(any::<u8>(), 0..200))
            .prop_map(|(e, bytes)| Damage::Replace(e, bytes)),
        1 => Just(Damage::NoWorktree),
    ]
}

impl Repo {
    /// Rewrites the op at `refname` with a damaged snapshot.
    fn damage(&self, refname: &str, damage: &Damage) {
        let mut tree = String::new();
        for line in self.git(&["ls-tree", refname]).lines() {
            let (meta, name) = line.split_once('\t').unwrap();
            let bytes = match damage {
                Damage::NoWorktree if name == "worktree" => continue,
                Damage::Truncate(entry, at) if *entry == name => {
                    let spec = format!("{refname}:{name}");
                    let mut bytes = self.run(&["cat-file", "blob", &spec], b"").stdout;
                    bytes.truncate(at.index(bytes.len()));
                    bytes
                }
                Damage::Replace(entry, bytes) if *entry == name => bytes.clone(),
                _ => {
                    tree.push_str(&format!("{meta}\t{name}\n"));
                    continue;
                }
            };
            let oid = self.git_in(&["hash-object", "-w", "--stdin"], &bytes);
            tree.push_str(&format!("100644 blob {}\t{name}\n", oid.trim()));
        }
        let tree = self.git_in(&["mktree"], tree.as_bytes());
        let commit = self.git(&["commit-tree", "-m", "yonk op: bad", tree.trim()]);
        self.git(&["update-ref", refname, commit.trim()]);
    }
}

#[test]
fn a_corrupt_snapshot_is_an_error_not_a_panic() {
    let config = config(32);
    let least = config.cases / 4;
    let refused = AtomicU32::new(0);
    run_sharded(
        &config,
        || (case(), damage()),
        |(mut case, damage)| {
            case.full_log = false;
            let repo = Repo::new();
            let dir = repo.dir.as_path();
            repo.setup(&case);
            let op = record(dir, "one").unwrap().unwrap();
            repo.damage(&op.refname, &damage);
            repo.apply(&case.changes, "a");
            let (state, raw, ignored) = (repo.state(), repo.raw(), repo.ignored());
            // 1 is last: git may still read a truncated index, so that undo
            // can go ahead and leave the repository in the damaged state.
            for n in [0, usize::MAX, 1] {
                let planned = plan(dir, n);
                prop_assert!(n == 1 || planned.is_err());
                prop_assert_eq!(&repo.raw(), &raw, "plan changed the index or a ref");
                let undone = undo(dir, n);
                prop_assert_eq!(&repo.ignored(), &ignored);
                if planned.is_err() {
                    prop_assert!(undone.is_err());
                    prop_assert_eq!(&repo.raw(), &raw, "a refused undo changed something");
                    prop_assert_eq!(&repo.state(), &state);
                    refused.fetch_add(u32::from(n == 1), Ordering::Relaxed);
                }
            }
            Ok(())
        },
    );
    let refused = refused.into_inner();
    assert!(refused >= least, "only {refused} refused");
}
