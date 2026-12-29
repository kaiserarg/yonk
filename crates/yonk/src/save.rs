//! `yonk save "why"`: an intent commit. Bead yonk-5ns.6.
//!
//! Stages the tracked changes (`git add -u`; with `--staged`, the index as
//! it is), then commits with machine-readable trailers
//! ([`yonk_core::trailers`]):
//!
//! ```text
//! fix: cap the cart total
//!
//! Yonk-Entities: src/cart.ts::total, src/cart.ts::Cart.add
//! Yonk-Intent: fix: cap the cart total
//! Bead: yonk-42
//! ```
//!
//! `Yonk-Entities` lists what `yonk diff --staged` lists (each changed
//! entity as `path::name`); `Yonk-Intent` is the message's first line, or
//! `--intent`; `Bead` is `--bead`. Conflict packets show each side's
//! `Yonk-Intent` instead of its subject. `--dry-run` prints the message
//! without staging or committing. Exit 1 when there is nothing to save. A save
//! that commits nothing, refused or failed, leaves the index as it was.

use std::fs::{File, Metadata};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{anyhow, bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::entity_diff::FileDiff;
use yonk_core::trailers::{self, Trailers};

use crate::gitread;

#[derive(Args, Debug)]
pub struct SaveArgs {
    /// The commit message; its first line is the subject and, without
    /// `--intent`, the `Yonk-Intent:` trailer.
    pub message: String,
    /// The bead this commit belongs to (`Bead:` trailer).
    #[arg(long, value_name = "ID")]
    pub bead: Option<String>,
    /// The `Yonk-Intent:` line, when it should differ from the subject.
    #[arg(long, value_name = "LINE")]
    pub intent: Option<String>,
    /// Commit the index as it is instead of staging every tracked change.
    #[arg(long)]
    pub staged: bool,
    /// Print the result as JSON.
    #[arg(long)]
    pub json: bool,
    /// Set by the global `--dry-run`: print the message, stage and commit nothing.
    #[arg(skip)]
    pub(crate) dry_run: bool,
}

/// What a save did, or for a dry run would do.
#[derive(Debug)]
struct Saved {
    /// The new commit; `None` for a dry run or when nothing changed.
    commit: Option<String>,
    /// Whether there is anything to commit.
    changed: bool,
    subject: String,
    trailers: Trailers,
    /// The whole commit message, byte for byte.
    message: String,
}

pub fn run(args: SaveArgs) -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let saved = save(&cwd, &args)?;
    if args.json {
        crate::json_out::print(&document(&args, &saved));
    } else if !saved.changed {
        eprintln!(
            "yonk save: nothing to save ({})",
            if args.staged {
                "nothing staged"
            } else {
                "no tracked changes"
            }
        );
    } else {
        let mut out = String::new();
        match &saved.commit {
            Some(c) => out.push_str(&format!("saved {}: {}\n", short(c), saved.subject)),
            None => out.push_str("would commit (dry run):\n"),
        }
        for line in trailers::format(&saved.trailers).lines() {
            out.push_str(&format!("  {line}\n"));
        }
        let _ = std::io::stdout().lock().write_all(out.as_bytes());
    }
    Ok(ExitCode::from(u8::from(!saved.changed)))
}

/// Stage and commit in the repository around `cwd`; prints nothing. Unless
/// it commits, the index ends up as it was.
fn save(cwd: &Path, args: &SaveArgs) -> Result<Saved> {
    let subject = args.message.lines().map(str::trim).find(|l| !l.is_empty());
    let Some(subject) = subject else {
        bail!("the commit message is empty");
    };
    if let Some(b) = &args.bead {
        if b.trim().is_empty() || b.chars().any(char::is_whitespace) {
            bail!("invalid bead id `{b}`");
        }
    }
    let top = gitread::git(cwd, &["rev-parse", "--show-toplevel"])
        .context("not inside a git repository")?;
    let top = PathBuf::from(top.trim());
    if args.dry_run {
        return prepare(&top, args, subject);
    }

    // Also with `--staged`: a hook of a failing commit can stage files.
    let index = IndexSnapshot::take(&top)?;
    let done = prepare(&top, args, subject).and_then(|saved| {
        let written = match saved.changed {
            true => Some(commit(&top, &saved.message)?),
            false => None,
        };
        Ok((saved, written))
    });
    match done {
        // Committed: from here on the index must stay, whatever fails.
        Ok((mut saved, Some(written))) => {
            written.context("writing the commit message to git")?;
            let head = gitread::git(&top, &["rev-parse", "HEAD"])?;
            saved.commit = Some(head.trim().to_owned());
            Ok(saved)
        }
        Ok((saved, None)) => {
            index.restore().context("restoring the index")?;
            Ok(saved)
        }
        Err(e) => Err(match index.restore() {
            Ok(()) => e,
            Err(r) => anyhow!("{e:#}; restoring the index failed too: {r:#}"),
        }),
    }
}

/// Stage what `args` asks for (nothing for a dry run) and describe the commit.
fn prepare(top: &Path, args: &SaveArgs, subject: &str) -> Result<Saved> {
    // What the commit will record: the index after `git add -u` (or as it
    // is), i.e. HEAD against the worktree's tracked files for a dry run.
    let diffs = if args.staged {
        crate::diff_cmd::entity_diffs(top, top, None, true)?
    } else if args.dry_run {
        // On an unborn branch, compare the worktree with the empty tree.
        let base = match gitread::git(top, &["rev-parse", "--verify", "--quiet", "HEAD"]) {
            Ok(_) => "HEAD".to_owned(),
            Err(_) => gitread::git(top, &["hash-object", "-t", "tree", "--stdin"])?
                .trim()
                .to_owned(),
        };
        crate::diff_cmd::entity_diffs(top, top, Some(&base), false)?
    } else {
        gitread::git(top, &["add", "-u", "--", "."]).context("staging tracked changes")?;
        crate::diff_cmd::entity_diffs(top, top, None, true)?
    };
    let intent = args.intent.as_deref().filter(|i| !i.trim().is_empty());
    let mut trailers = Trailers {
        entities: entity_names(&diffs),
        intent: Some(intent.unwrap_or(subject).to_owned()),
        bead: args.bead.clone(),
    };
    let message = build_message(&args.message, &mut trailers);
    Ok(Saved {
        commit: None,
        changed: !diffs.is_empty(),
        subject: subject.to_owned(),
        trailers,
        message,
    })
}

/// `message` with `t`'s trailers. When it already ends in a block that names
/// entities (a reused message), joining that block would add the old names to
/// this commit's, so `t` gets a paragraph of its own; readers only look at
/// the last one, so the old block's bead is carried over into `t`.
fn build_message(message: &str, t: &mut Trailers) -> String {
    let old = trailers::parse(message);
    if old.entities.is_empty() {
        return trailers::append(message, t);
    }
    if t.bead.is_none() {
        t.bead = old.bead;
    }
    format!("{}\n\n{}", message.trim_end(), trailers::format(t))
}

/// The index file as it was before staging.
struct IndexSnapshot {
    path: PathBuf,
    /// Its bytes and metadata; `None` when there was no index yet.
    file: Option<(Vec<u8>, Metadata)>,
}

impl IndexSnapshot {
    fn take(top: &Path) -> Result<Self> {
        let path = gitread::git(top, &["rev-parse", "--git-path", "index"])?;
        let path = top.join(path.trim_end_matches(['\r', '\n']));
        let file = match std::fs::metadata(&path) {
            Ok(meta) => Some((std::fs::read(&path).context("reading the index")?, meta)),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e).context("reading the index"),
        };
        Ok(IndexSnapshot { path, file })
    }

    /// Put the index back, under git's own `index.lock`. Does nothing, and
    /// needs no lock, when the index did not change.
    fn restore(&self) -> Result<()> {
        let now = match std::fs::read(&self.path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        if now.as_ref() == self.file.as_ref().map(|(bytes, _)| bytes) {
            return Ok(());
        }
        let mut lock = self.path.clone().into_os_string();
        lock.push(".lock");
        let lock = PathBuf::from(lock);
        let file = File::options()
            .write(true)
            .create_new(true)
            .open(&lock)
            .with_context(|| format!("creating {}", lock.display()))?;
        let res = self.replace(file, &lock);
        if res.is_err() || self.file.is_none() {
            let _ = std::fs::remove_file(&lock);
        }
        Ok(res?)
    }

    fn replace(&self, mut file: File, lock: &Path) -> std::io::Result<()> {
        let Some((bytes, meta)) = &self.file else {
            return std::fs::remove_file(&self.path);
        };
        file.write_all(bytes)?;
        file.set_permissions(meta.permissions())?;
        // Git compares contents only for files at least as new as the index:
        // with a newer time it could miss an edit that kept a file's size.
        file.set_modified(meta.modified()?)?;
        drop(file);
        std::fs::rename(lock, &self.path)
    }
}

/// Each changed entity as `path::name`, in diff order, without duplicates.
fn entity_names(diffs: &[(String, FileDiff)]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (path, diff) in diffs {
        for d in &diff.entities {
            let name = format!("{path}::{}", d.name);
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

/// `git commit` with exactly `message` (hooks run). `Err` means that git did
/// not commit; the inner result is that of sending it the message.
fn commit(top: &Path, message: &str) -> Result<std::io::Result<()>> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(top)
        .args(["commit", "-q", "--cleanup=verbatim", "-F", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("running git (is it installed?)")?;
    // A failing hook ends git before it reads the message: git's own error
    // says more than the broken pipe.
    let written = match child.stdin.take() {
        Some(mut stdin) => stdin.write_all(message.as_bytes()),
        None => Ok(()),
    };
    let out = child.wait_with_output().context("waiting for git commit")?;
    if !out.status.success() {
        bail!(
            "git commit failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(written)
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn document(args: &SaveArgs, saved: &Saved) -> Value {
    let mut v = json!({
        "schema": "yonk/save",
        "schema_version": crate::json_out::SCHEMA_VERSION,
        "saved": saved.commit.is_some(),
        "dry_run": args.dry_run,
        "commit": saved.commit,
        "subject": saved.subject,
        "intent": saved.trailers.intent,
        "bead": saved.trailers.bead,
        "entities": saved.trailers.entities,
        "message": saved.message,
    });
    v.sort_all_objects();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use yonk_core::entity_diff::diff_file;

    #[test]
    fn entity_names_are_path_qualified_and_deduplicated() {
        let old = "def a():\n    return 1\n\n\ndef b():\n    return 2\n";
        let new = "def a():\n    return 10\n\n\ndef c():\n    return 3\n";
        let d = diff_file("src/m.py", Some(old.as_bytes()), Some(new.as_bytes()));
        let diffs = vec![
            ("src/m.py".to_string(), d.clone()),
            ("src/m.py".to_string(), d),
        ];
        let names = entity_names(&diffs);
        assert!(names.contains(&"src/m.py::a".to_string()), "{names:?}");
        assert!(names.contains(&"src/m.py::b".to_string()), "{names:?}");
        assert!(names.contains(&"src/m.py::c".to_string()), "{names:?}");
        assert_eq!(names.len(), 3, "{names:?}");
    }

    #[test]
    fn short_never_panics() {
        assert_eq!(short("abcdef0123"), "abcdef0");
        assert_eq!(short("ab"), "ab");
    }
}

/// Saves in real repositories, compared with a model of their files.
#[cfg(test)]
mod property {
    use super::*;
    use crate::test_support::TempDir;
    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestCaseResult, TestRunner},
    };
    use std::cell::RefCell;
    use std::collections::{BTreeMap, BTreeSet};
    use yonk_core::entity_diff::diff_file;

    /// Cases of the two properties on real repositories, 40 to 60 git
    /// processes each: 256 would take over 20 seconds in a debug build.
    /// `PROPTEST_CASES` raises it.
    const REPO_CASES: u32 = 48;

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

    /// How often the generator reached each kind of input.
    #[derive(Debug, Default)]
    struct Reach(RefCell<BTreeMap<&'static str, usize>>);

    impl Reach {
        fn hit(&self, what: &'static str, when: bool) {
            *self.0.borrow_mut().entry(what).or_default() += usize::from(when);
        }
        fn check(&self, minimums: &[(&'static str, usize)]) {
            let seen = self.0.borrow();
            println!("reached: {seen:?}");
            for (what, min) in minimums {
                let n = seen.get(what).copied().unwrap_or(0);
                assert!(n >= *min, "only {n} {what}, want {min}: {seen:?}");
            }
        }
    }

    // --- The model -------------------------------------------------------

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Lang {
        Ts,
        Py,
        Go,
        /// Not a supported language: changes are saved but name no entity.
        Txt,
    }
    use Lang::*;

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Kind {
        Fn,
        Class,
        /// A class member in TS and Python, a top-level method in Go.
        Method,
    }

    /// One definition. Its id is unique in the repository and in every body
    /// line, so unrelated definitions and files never look like a rename.
    #[derive(Debug, Clone, PartialEq)]
    struct Def {
        id: usize,
        kind: Kind,
        edits: usize,
        renames: usize,
        kids: Vec<Def>,
    }

    impl Def {
        fn new(kind: Kind, next: &mut usize) -> Def {
            *next += 1;
            Def {
                id: *next,
                kind,
                edits: 0,
                renames: 0,
                kids: Vec::new(),
            }
        }

        fn name(&self, lang: Lang) -> String {
            let prefix = match (self.kind, lang) {
                (Kind::Class, _) => "K",
                (Kind::Method, Go) => "M",
                (Kind::Method, _) => "m",
                (_, Go) => "F",
                _ => "f",
            };
            format!("{prefix}{}{}", self.id, "r".repeat(self.renames))
        }

        /// The definition's own text: a class only up to its first member.
        fn text(&self, lang: Lang) -> String {
            let (id, v, name) = (self.id, self.edits, self.name(lang));
            let (head, indent, close) = match (self.kind, lang) {
                (_, Txt) => return format!("note {id} {name} {v}\n"),
                (Kind::Class, Ts) => return format!("class {name} extends Base{id}v{v} {{\n\n"),
                (Kind::Class, Py) => return format!("class {name}(Base{id}v{v}):\n\n"),
                (Kind::Class, Go) => return format!("type {name} struct{{ a{id}v{v} int }}\n"),
                (Kind::Fn, Ts) => (format!("function {name}() {{\n"), "  ", "}\n"),
                (Kind::Method, Ts) => (format!("  {name}() {{\n"), "    ", "  }\n"),
                (Kind::Fn, Py) => (format!("def {name}():\n"), "    ", ""),
                (Kind::Method, Py) => (format!("    def {name}(self):\n"), "        ", ""),
                (Kind::Fn, Go) => (format!("func {name}() {{\n"), "\t", "}\n"),
                (Kind::Method, Go) => (format!("func (r *T{id}) {name}() {{\n"), "\t", "}\n"),
            };
            let line = |j| {
                let v = if j == 2 { v } else { 0 };
                format!("{indent}step({id}, {j}, {v}, \"é✓\")\n")
            };
            head + &(0..6).map(line).collect::<String>() + close
        }
    }

    #[derive(Debug, Clone)]
    struct Source {
        lang: Lang,
        crlf: bool,
        defs: Vec<Def>,
        /// The bytes of a damaged file; `defs` no longer describes it.
        damaged: Option<Vec<u8>>,
    }

    impl Source {
        fn new(spec: &Spec, next: &mut usize) -> Source {
            let mut f = Source {
                lang: spec.lang,
                crlf: spec.crlf,
                defs: Vec::new(),
                damaged: None,
            };
            for kind in &spec.kinds {
                f.add(*kind, next);
            }
            f
        }

        fn add(&mut self, kind: Kind, next: &mut usize) {
            let nests = matches!(self.lang, Ts | Py);
            let mut d = Def::new(
                if nests && kind == Kind::Method {
                    Kind::Fn
                } else {
                    kind
                },
                next,
            );
            // Never an empty class: without members its header is all of it.
            if nests && kind == Kind::Class {
                d.kids = (0..2).map(|_| Def::new(Kind::Method, next)).collect();
            }
            self.defs.push(d);
        }

        fn bytes(&self) -> Vec<u8> {
            if let Some(bytes) = &self.damaged {
                return bytes.clone();
            }
            let mut s = String::from(if self.lang == Go { "package p\n\n" } else { "" });
            for d in &self.defs {
                s += &d.text(self.lang);
                for k in &d.kids {
                    s += &k.text(self.lang);
                    s.push('\n');
                }
                if !d.kids.is_empty() && self.lang == Ts {
                    s += "}\n";
                }
                s.push('\n');
            }
            if self.crlf {
                s = s.replace('\n', "\r\n");
            }
            s.into_bytes()
        }

        /// Every entity: id to (qualified name, own text).
        fn entities(&self) -> BTreeMap<usize, (String, String)> {
            let mut out = BTreeMap::new();
            for d in self.defs.iter().filter(|_| self.lang != Txt) {
                let mut name = d.name(self.lang);
                if d.kind == Kind::Method {
                    name = format!("T{}.{name}", d.id);
                }
                for k in &d.kids {
                    let member = format!("{name}.{}", k.name(self.lang));
                    out.insert(k.id, (member, k.text(self.lang)));
                }
                out.insert(d.id, (name, d.text(self.lang)));
            }
            out
        }

        fn find(&self, id: usize) -> Option<&Def> {
            self.defs
                .iter()
                .flat_map(|d| std::iter::once(d).chain(&d.kids))
                .find(|d| d.id == id)
        }
    }

    type Files = BTreeMap<String, Source>;

    fn bytes_of(files: &Files) -> BTreeMap<String, Vec<u8>> {
        files.iter().map(|(p, f)| (p.clone(), f.bytes())).collect()
    }

    /// `path::name` of every entity that differs. A rename has the new name.
    fn changed_names(old: &Files, new: &Files) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for path in old.keys().chain(new.keys()) {
            let (o, n) = (old.get(path), new.get(path));
            let names: Vec<String> = if [o, n].iter().flatten().any(|f| f.damaged.is_some()) {
                // No model of broken code: what the entity diff says.
                let (o, n) = (o.map(Source::bytes), n.map(Source::bytes));
                let d = diff_file(path, o.as_deref(), n.as_deref());
                d.entities.into_iter().map(|e| e.name).collect()
            } else {
                let was = o.map(Source::entities).unwrap_or_default();
                let now = n.map(Source::entities).unwrap_or_default();
                let gone = was.iter().filter(|(id, _)| !now.contains_key(id));
                let new = now.iter().filter(|(id, e)| was.get(id) != Some(e));
                gone.chain(new).map(|(_, (name, _))| name.clone()).collect()
            };
            out.extend(
                names
                    .iter()
                    .map(|n| trailers::one_line(&format!("{path}::{n}"))),
            );
        }
        out
    }

    // --- Generators ------------------------------------------------------

    #[derive(Debug, Clone)]
    struct Spec {
        lang: Lang,
        crlf: bool,
        kinds: Vec<Kind>,
    }

    #[derive(Debug, Clone)]
    enum Damage {
        Truncate(Index),
        Cut(Index, Index),
        Insert(Index, Vec<u8>),
    }

    #[derive(Debug, Clone)]
    enum Op {
        Edit(Index),
        Rename(Index),
        Delete(Index),
        Add(Index, Kind),
        DeleteFile(Index),
        /// A new file; `false` leaves it untracked.
        NewFile(Spec, bool),
        Damage(Index, Damage),
    }

    #[derive(Debug, Clone)]
    struct Save {
        ops: Vec<Op>,
        /// Which changed paths are staged by hand first, one bit each.
        stage: u16,
        staged: bool,
        message: String,
        bead: Option<String>,
        intent: Option<String>,
    }

    impl Save {
        fn args(&self) -> SaveArgs {
            SaveArgs {
                message: self.message.clone(),
                bead: self.bead.clone(),
                intent: self.intent.clone(),
                staged: self.staged,
                json: false,
                dry_run: false,
            }
        }
    }

    fn kind() -> impl Strategy<Value = Kind> {
        select(vec![Kind::Fn, Kind::Class, Kind::Method])
    }

    fn spec() -> impl Strategy<Value = Spec> {
        (
            select(vec![Ts, Ts, Py, Py, Go, Go, Txt]),
            prop::bool::weighted(0.2),
            prop::collection::vec(kind(), 1..4),
        )
            .prop_map(|(lang, crlf, kinds)| Spec { lang, crlf, kinds })
    }

    fn damage() -> impl Strategy<Value = Damage> {
        let at = any::<Index>;
        let garbage = prop_oneof![
            select(vec![
                "{", "}", "\"", "'''", "/*", "(", "class ", "\r", "\0", "é"
            ])
            .prop_map(|s| s.as_bytes().to_vec()),
            prop::collection::vec(any::<u8>(), 1..6),
        ];
        prop_oneof![
            at().prop_map(Damage::Truncate),
            (at(), at()).prop_map(|(a, b)| Damage::Cut(a, b)),
            (at(), garbage).prop_map(|(i, b)| Damage::Insert(i, b)),
        ]
    }

    fn break_bytes(mut bytes: Vec<u8>, how: &Damage) -> Vec<u8> {
        let n = bytes.len() + 1;
        match how {
            Damage::Truncate(at) => bytes.truncate(at.index(n)),
            Damage::Cut(a, b) => {
                let (a, b) = (a.index(n), b.index(n));
                bytes.drain(a.min(b)..a.max(b));
            }
            Damage::Insert(at, extra) => {
                let at = at.index(n);
                bytes.splice(at..at, extra.iter().copied());
            }
        }
        bytes
    }

    fn op() -> impl Strategy<Value = Op> {
        let at = any::<Index>;
        prop_oneof![
            4 => at().prop_map(Op::Edit),
            2 => at().prop_map(Op::Rename),
            2 => at().prop_map(Op::Delete),
            2 => (at(), kind()).prop_map(|(i, k)| Op::Add(i, k)),
            1 => at().prop_map(Op::DeleteFile),
            2 => (spec(), prop::bool::weighted(0.6)).prop_map(|(s, t)| Op::NewFile(s, t)),
            2 => (at(), damage()).prop_map(|(i, d)| Op::Damage(i, d)),
        ]
    }

    /// Lines git or a trailer reader may treat specially.
    const LINES: [&str; 22] = [
        "fix: cap the total",
        "plain prose",
        "-m not a flag",
        "--amend",
        "# not a comment",
        "# ------------------------ >8 ------------------------",
        "say \"hi\" 'there' $HOME `id` \\",
        "trailing spaces   ",
        "  indented",
        "\ttab",
        "über ✓",
        "carriage\rreturn",
        "crlf\r",
        "",
        "",
        "   ",
        "Key: value",
        "Co-Authored-By: A <a@example.com>",
        "Bead: old-1",
        "Yonk-Intent: stale intent",
        "Yonk-Entities: gone.py::f, src/a b.ts::K1.m2",
        "diff --git a/x b/x",
    ];

    /// A message that is not blank: loose lines, then often a trailer block.
    fn message() -> impl Strategy<Value = String> {
        let lines = |pool: &[&'static str], len| prop::collection::vec(select(pool.to_vec()), len);
        (
            lines(&LINES, 1..7),
            prop::option::of(lines(&LINES[17..21], 1..4)),
            select(vec!["", "", "\n", "\n\n", "  \n"]),
            prop::bool::weighted(0.15),
        )
            .prop_map(|(body, block, end, crlf)| {
                let mut s = body.join("\n");
                if let Some(block) = block {
                    s += "\n\n";
                    s += &block.join("\n");
                }
                s += end;
                if crlf {
                    s = s.replace("\r\n", "\n").replace('\n', "\r\n");
                }
                s
            })
            .prop_filter("a blank message is refused", |m| !m.trim().is_empty())
    }

    fn intent() -> impl Strategy<Value = Option<String>> {
        let line = select(vec![
            "be friendlier",
            "",
            "  ",
            "two\n lines",
            "-x: \"y\"  z",
        ]);
        prop::option::weighted(0.4, line.prop_map(str::to_owned))
    }

    fn bead() -> impl Strategy<Value = Option<String>> {
        prop::option::weighted(0.4, "[a-z]{1,5}-[a-z0-9.]{1,5}")
    }

    fn save_plan() -> impl Strategy<Value = Save> {
        (
            prop::collection::vec(op(), 2..8),
            any::<u16>(),
            prop::bool::weighted(0.35),
            message(),
            bead(),
            intent(),
        )
            .prop_map(|(ops, stage, staged, message, bead, intent)| Save {
                ops,
                stage,
                staged,
                message,
                bead,
                intent,
            })
    }

    /// The first save, on the unborn branch, commits these files.
    fn start() -> impl Strategy<Value = Vec<Spec>> {
        prop::collection::vec(spec(), 1..5)
    }

    // --- Repositories ----------------------------------------------------

    /// `git` in `dir`; its stdout.
    fn git_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Vec<u8> {
        let mut child = Command::new("git")
            .arg("--literal-pathspecs")
            .arg("-C")
            .arg(dir)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("git runs");
        // The inputs are small: they fit in the pipe.
        child.stdin.take().unwrap().write_all(stdin).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    }

    /// The `-z` records of a git command.
    fn records(out: Vec<u8>) -> Vec<String> {
        let out = String::from_utf8(out).expect("UTF-8 paths");
        out.split_terminator('\0').map(str::to_owned).collect()
    }

    /// The hook every repository of a test shares: while `.git/fail-hook`
    /// exists it stages everything, then fails.
    struct Hooks(TempDir);

    impl Hooks {
        fn new() -> Hooks {
            // Under a git hook these would point every command below, and
            // `save` itself, at the repository being pushed.
            static CLEAN: std::sync::Once = std::sync::Once::new();
            CLEAN.call_once(|| {
                for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX"] {
                    std::env::remove_var(var);
                }
            });
            let dir = TempDir::new("save-hooks");
            #[cfg(unix)]
            {
                // From a child process: a file this process had open for
                // writing could be "busy" when git runs it.
                let mut child = Command::new("sh")
                    .args(["-c", r#"cat > "$1" && chmod +x "$1""#, "sh"])
                    .arg(dir.join("pre-commit"))
                    .stdin(Stdio::piped())
                    .spawn()
                    .expect("sh runs");
                let hook = "#!/bin/sh\ntest -e .git/fail-hook || exit 0\n\
                            git add -A\necho 'the hook says no' >&2\nexit 1\n";
                let mut pipe = child.stdin.take().unwrap();
                pipe.write_all(hook.as_bytes()).unwrap();
                drop(pipe);
                assert!(child.wait().unwrap().success());
            }
            Hooks(dir)
        }
    }

    struct Repo {
        dir: TempDir,
        disk: Files,
        index: Files,
        head: Files,
        tip: Option<String>,
        next: usize,
    }

    /// Everything a refused save must leave alone.
    #[derive(Debug, PartialEq)]
    struct State {
        head: Vec<u8>,
        entries: Vec<String>,
        /// The raw index file. Not its time: git may rewrite the same bytes.
        index: Option<Vec<u8>>,
        lock: bool,
        disk: BTreeMap<String, Option<Vec<u8>>>,
        untracked: Vec<String>,
    }

    impl Repo {
        fn new(hooks: &Hooks) -> Repo {
            let dir = TempDir::new("save-property");
            git_in(&dir, &["init", "-q", "--template=", "-b", "main"], b"");
            let mut config = File::options()
                .append(true)
                .open(dir.join(".git/config"))
                .unwrap();
            let hooks = hooks.0.display().to_string().replace('\\', "/");
            write!(
                config,
                "[user]\n\tname = T\n\temail = t@example.com\n\
                 [core]\n\tautocrlf = false\n\thooksPath = \"{hooks}\"\n\
                 \texcludesFile = /dev/null\n\tattributesFile = /dev/null\n\
                 [commit]\n\tgpgsign = false\n[gc]\n\tauto = 0\n"
            )
            .unwrap();
            Repo {
                dir,
                disk: Files::new(),
                index: Files::new(),
                head: Files::new(),
                tip: None,
                next: 0,
            }
        }

        fn git(&self, args: &[&str]) -> Vec<u8> {
            git_in(&self.dir, args, b"")
        }

        fn read(&self, path: &str) -> Option<Vec<u8>> {
            std::fs::read(self.dir.join(path)).ok()
        }

        /// Make the files on disk those of `files`.
        fn write(&mut self, files: Files) {
            for path in self.disk.keys().filter(|p| !files.contains_key(*p)) {
                std::fs::remove_file(self.dir.join(path)).unwrap();
            }
            for (path, f) in &files {
                let bytes = f.bytes();
                if self.disk.get(path).map(Source::bytes).as_ref() != Some(&bytes) {
                    let full = self.dir.join(path);
                    std::fs::create_dir_all(full.parent().unwrap()).unwrap();
                    std::fs::write(full, bytes).unwrap();
                }
            }
            self.disk = files;
        }

        /// `git add` what is on disk (or gone from it) at `paths`.
        fn add(&mut self, paths: &[String]) {
            if paths.is_empty() {
                return;
            }
            let mut args = vec!["add", "-A", "--"];
            args.extend(paths.iter().map(String::as_str));
            self.git(&args);
            for p in paths {
                match self.disk.get(p) {
                    Some(f) => self.index.insert(p.clone(), f.clone()),
                    None => self.index.remove(p),
                };
            }
        }

        fn create(&mut self, files: &mut Files, spec: &Spec) -> String {
            self.next += 1;
            let n = self.next;
            let path = match spec.lang {
                Ts => format!("src/a b{n}.ts"),
                Py => format!("über's/{n}.py"),
                Go => format!("-m{n}.go"),
                Txt => format!("notes/#{n}.txt"),
            };
            files.insert(path.clone(), Source::new(spec, &mut self.next));
            path
        }

        fn start(&mut self, specs: &[Spec]) {
            let mut files = Files::new();
            let paths: Vec<String> = specs.iter().map(|s| self.create(&mut files, s)).collect();
            self.write(files);
            self.add(&paths);
        }

        /// Edit the worktree, then stage by hand. New tracked files are
        /// always staged: `git add -u` would not see them.
        fn edit(&mut self, ops: &[Op], stage: u16, reach: &Reach) {
            let mut files = self.disk.clone();
            let mut new = BTreeSet::new();
            for op in ops {
                match op {
                    Op::NewFile(spec, tracked) => {
                        let path = self.create(&mut files, spec);
                        reach.hit("new files", *tracked);
                        reach.hit("untracked files", !*tracked);
                        if *tracked {
                            new.insert(path);
                        }
                    }
                    Op::DeleteFile(at) if files.len() > 1 => {
                        let path = files.keys().nth(at.index(files.len())).unwrap().clone();
                        files.remove(&path);
                        reach.hit("deleted files", self.head.contains_key(&path));
                    }
                    Op::Damage(at, how) => {
                        // Only files HEAD has: git may pair a broken new file
                        // with a deleted one.
                        let mut old: Vec<(&String, &mut Source)> = files
                            .iter_mut()
                            .filter(|(p, _)| self.head.contains_key(*p))
                            .collect();
                        if !old.is_empty() {
                            let f = &mut *old.swap_remove(at.index(old.len())).1;
                            f.damaged = Some(break_bytes(f.bytes(), how));
                            reach.hit("damaged files", true);
                        }
                    }
                    Op::Add(at, kind) => {
                        let mut ok: Vec<&mut Source> =
                            files.values_mut().filter(|f| f.damaged.is_none()).collect();
                        if !ok.is_empty() {
                            let i = at.index(ok.len());
                            ok[i].add(*kind, &mut self.next);
                            reach.hit("added definitions", true);
                        }
                    }
                    Op::Edit(at) | Op::Rename(at) | Op::Delete(at) => {
                        edit_definition(&mut files, &self.head, op, at, reach);
                    }
                    Op::DeleteFile(_) => {}
                }
            }
            self.write(files);
            let all: BTreeSet<&String> = self.disk.keys().chain(self.index.keys()).collect();
            let paths: Vec<String> = all
                .into_iter()
                .filter(|p| {
                    let (d, i) = (self.disk.get(*p), self.index.get(*p));
                    d.map(Source::bytes) != i.map(Source::bytes)
                })
                .enumerate()
                .filter(|(i, p)| stage >> (i % 16) & 1 == 1 || new.contains(*p))
                .map(|(_, p)| p.clone())
                .collect();
            self.add(&paths);
        }

        /// What a save with these flags commits.
        fn next_tree(&self, staged: bool) -> Files {
            let mut tree = self.index.clone();
            if !staged {
                tree.retain(|p, _| self.disk.contains_key(p));
                for (p, f) in &mut tree {
                    *f = self.disk[p].clone();
                }
            }
            tree
        }

        fn untracked(&self) -> Vec<String> {
            records(self.git(&["ls-files", "-z", "--others"]))
        }

        fn state(&self) -> State {
            // First: git may refresh the index while it reads the rest.
            let index = std::fs::read(self.dir.join(".git/index")).ok();
            State {
                head: self.git(&["for-each-ref"]),
                entries: records(self.git(&["ls-files", "--stage", "-z"])),
                index,
                lock: self.dir.join(".git/index.lock").exists(),
                disk: self
                    .disk
                    .keys()
                    .map(|p| (p.clone(), self.read(p)))
                    .collect(),
                untracked: self.untracked(),
            }
        }

        /// Save, and compare the commit with the model.
        fn save(&mut self, plan: &Save, dry_run: bool, reach: &Reach) -> TestCaseResult {
            let tree = self.next_tree(plan.staged);
            let changed = bytes_of(&tree) != bytes_of(&self.head);
            let want = changed_names(&self.head, &tree);
            let mut args = plan.args();
            if dry_run {
                let before = self.state();
                args.dry_run = true;
                let dry = save(&self.dir, &args).unwrap();
                args.dry_run = false;
                prop_assert_eq!(self.state(), before);
                prop_assert_eq!((dry.changed, &dry.commit), (changed, &None));
                prop_assert_eq!(&names(&dry.trailers), &want);
                reach.hit("dry runs", changed);
            }
            let before = (!changed).then(|| self.state());
            let saved = save(&self.dir, &args).unwrap();
            prop_assert_eq!(saved.changed, changed);
            if let Some(before) = before {
                prop_assert_eq!(&saved.commit, &None);
                prop_assert_eq!(self.state(), before);
                reach.hit("nothing to save", true);
                return Ok(());
            }

            // The tree is the model's, the index is the same tree, and the
            // worktree still has what was there.
            let entries = records(self.git(&["ls-tree", "-r", "-z", "HEAD"]));
            let mut listed: Vec<(String, String)> = Vec::new();
            for e in &entries {
                let (meta, path) = e.split_once('\t').unwrap();
                let id = meta.strip_prefix("100644 blob ").expect("a plain file");
                listed.push((path.to_owned(), id.to_owned()));
            }
            let staged: Vec<String> = listed
                .iter()
                .map(|(path, id)| format!("100644 {id} 0\t{path}"))
                .collect();
            prop_assert_eq!(records(self.git(&["ls-files", "--stage", "-z"])), staged);
            let ids = listed.iter().map(|(_, id)| id.as_str());
            let mut objects = self.objects(std::iter::once("HEAD").chain(ids));
            let commit = objects.remove(0);
            let blobs: BTreeMap<String, Vec<u8>> =
                listed.iter().map(|(p, _)| p.clone()).zip(objects).collect();
            prop_assert_eq!(blobs, bytes_of(&tree));
            for (path, f) in &self.disk {
                prop_assert_eq!(self.read(path), Some(f.bytes()), "{}", path);
            }
            let loose: Vec<String> = self
                .disk
                .keys()
                .filter(|p| !tree.contains_key(*p))
                .cloned()
                .collect();
            prop_assert_eq!(self.untracked(), loose);

            // One commit on top of the old one, with the whole message.
            let commit = String::from_utf8(commit).unwrap();
            let (header, message) = commit.split_once("\n\n").unwrap();
            let parents: Vec<&str> = header
                .lines()
                .filter_map(|l| l.strip_prefix("parent "))
                .collect();
            prop_assert_eq!(parents, Vec::from_iter(self.tip.as_deref()));
            prop_assert_eq!(message, &saved.message);
            check_message(message, plan, &want)?;

            let id = String::from_utf8(self.git(&["rev-parse", "HEAD"])).unwrap();
            prop_assert_eq!(saved.commit.as_deref(), Some(id.trim()));
            self.tip = saved.commit;
            reach.hit("commits", true);
            reach.hit("--staged commits", plan.staged);
            let left = plan.staged && bytes_of(&self.disk) != bytes_of(&tree);
            reach.hit("--staged commits that leave edits", left);
            reach.hit("commits with entities", !want.is_empty());
            let old = trailers::parse(&plan.message);
            reach.hit("messages with trailers", old != Trailers::default());
            reach.hit("messages with entities", !old.entities.is_empty());
            self.index = tree.clone();
            self.head = tree;
            Ok(())
        }

        /// The raw contents of objects, in one `cat-file --batch`.
        fn objects<'a>(&self, names: impl Iterator<Item = &'a str>) -> Vec<Vec<u8>> {
            let input: String = names.map(|n| format!("{n}\n")).collect();
            let out = git_in(&self.dir, &["cat-file", "--batch"], input.as_bytes());
            let mut rest = &out[..];
            let mut objects = Vec::new();
            while let Some(nl) = rest.iter().position(|b| *b == b'\n') {
                let header = std::str::from_utf8(&rest[..nl]).unwrap();
                let size: usize = header.rsplit(' ').next().unwrap().parse().unwrap();
                rest = &rest[nl + 1..];
                objects.push(rest[..size].to_vec());
                rest = &rest[size + 1..];
            }
            objects
        }
    }

    fn edit_definition(files: &mut Files, head: &Files, op: &Op, at: &Index, reach: &Reach) {
        // Every (path, class, position); class `None` is the top level.
        let mut all: Vec<(String, Option<usize>, usize)> = Vec::new();
        for (path, f) in files.iter().filter(|(_, f)| f.damaged.is_none()) {
            for (i, d) in f.defs.iter().enumerate() {
                all.push((path.clone(), None, i));
                all.extend((0..d.kids.len()).map(|k| (path.clone(), Some(i), k)));
            }
        }
        if all.is_empty() {
            return;
        }
        let (path, class, i) = all.swap_remove(at.index(all.len()));
        let f = files.get_mut(&path).unwrap();
        let list = match class {
            None => &mut f.defs,
            Some(c) => &mut f.defs[c].kids,
        };
        let d = &mut list[i];
        // Never edit and rename one definition between two commits: the entity
        // diff may then see a delete and an add, which is right too.
        let was = head.get(&path).and_then(|f| f.find(d.id));
        match op {
            Op::Edit(_) if was.map_or(true, |w| w.renames == d.renames) => {
                d.edits += 1;
                reach.hit("edits", true);
            }
            Op::Rename(_) if was.map_or(true, |w| w.edits == d.edits) => {
                d.renames += 1;
                reach.hit("renames", true);
            }
            Op::Delete(_) if list.len() > 1 => {
                list.remove(i);
                reach.hit("deleted definitions", true);
            }
            _ => {}
        }
    }

    fn names(t: &Trailers) -> BTreeSet<String> {
        t.entities.iter().map(|e| trailers::one_line(e)).collect()
    }

    /// `out` is the plan's message, unchanged, with trailers that parse back.
    fn check_message(out: &str, plan: &Save, entities: &BTreeSet<String>) -> TestCaseResult {
        prop_assert!(out.starts_with(plan.message.trim_end()), "{:?}", out);
        let t = trailers::parse(out);
        prop_assert_eq!(&names(&t), entities, "{:?}", out);
        prop_assert_eq!(t.entities.len(), entities.len(), "{:?}", out);
        let intent = plan.intent.as_deref().filter(|i| !i.trim().is_empty());
        let intent = intent.or_else(|| plan.message.lines().find(|l| !l.trim().is_empty()));
        prop_assert_eq!(t.intent, intent.map(trailers::one_line), "{:?}", out);
        let bead = plan.bead.clone();
        let bead = bead.or_else(|| trailers::parse(&plan.message).bead);
        prop_assert_eq!(t.bead, bead, "{:?}", out);
        Ok(())
    }

    // --- Properties ------------------------------------------------------

    #[test]
    fn save_commits_the_model() {
        let hooks = Hooks::new();
        let reach = Reach::default();
        let later = prop::collection::vec((save_plan(), prop::bool::weighted(0.3)), 1..3);
        let plans = (start(), (save_plan(), any::<bool>()), later);
        TestRunner::new(config(REPO_CASES))
            .run(&plans, |(files, (first, dry), later)| {
                let mut repo = Repo::new(&hooks);
                repo.start(&files);
                repo.save(&first, dry, &reach)?;
                for (plan, dry) in &later {
                    repo.edit(&plan.ops, plan.stage, &reach);
                    repo.save(plan, *dry, &reach)?;
                }
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        // About a third of what 48 cases reach.
        reach.check(&[
            ("commits", 40),
            ("--staged commits", 12),
            ("--staged commits that leave edits", 4),
            ("commits with entities", 35),
            ("dry runs", 15),
            ("edits", 30),
            ("renames", 15),
            ("added definitions", 12),
            ("deleted definitions", 12),
            ("deleted files", 6),
            ("new files", 11),
            ("untracked files", 5),
            ("damaged files", 11),
            ("messages with trailers", 20),
            ("messages with entities", 11),
            ("nothing to save", 1),
        ]);
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Refusal {
        #[cfg(unix)]
        Hook,
        Nul,
        Blank,
        Bead,
        Lock,
        Clean,
        /// Staged edits, but the worktree is back at HEAD.
        Reverted,
    }

    impl Refusal {
        const ALL: &'static [(Refusal, &'static str)] = &[
            #[cfg(unix)]
            (Refusal::Hook, "failing hooks"),
            (Refusal::Nul, "NUL messages"),
            (Refusal::Blank, "blank messages"),
            (Refusal::Bead, "bad beads"),
            (Refusal::Lock, "locked indexes"),
            (Refusal::Clean, "clean trees"),
            (Refusal::Reverted, "reverted edits"),
        ];
    }

    #[test]
    fn refused_save_changes_nothing() {
        let hooks = Hooks::new();
        let reach = Reach::default();
        let plans = (
            select(Refusal::ALL),
            prop::bool::weighted(0.75),
            start(),
            save_plan(),
            spec(),
        );
        TestRunner::new(config(REPO_CASES))
            .run(&plans, |((why, label), born, files, mut plan, extra)| {
                let mut repo = Repo::new(&hooks);
                if born {
                    repo.start(&files);
                    let mut first = plan.clone();
                    first.staged = false;
                    repo.save(&first, false, &reach)?;
                }
                if why == Refusal::Reverted {
                    // A file deleted from the index stays deleted.
                    plan.ops.retain(|op| !matches!(op, Op::DeleteFile(_)));
                }
                if why != Refusal::Clean {
                    // One staged file at least, so there is something to save.
                    plan.ops.push(Op::NewFile(extra, true));
                    repo.edit(&plan.ops, plan.stage, &reach);
                }
                let mut args = plan.args();
                let lock = repo.dir.join(".git/index.lock");
                let flag = repo.dir.join(".git/fail-hook");
                let want = match why {
                    #[cfg(unix)]
                    Refusal::Hook => {
                        std::fs::write(&flag, "").unwrap();
                        "the hook says no"
                    }
                    Refusal::Nul => {
                        args.message.push_str("\0nul");
                        "NUL"
                    }
                    Refusal::Blank => {
                        args.message = " \r\n\t\n".into();
                        "message is empty"
                    }
                    Refusal::Bead => {
                        args.bead = Some("a b".into());
                        "invalid bead"
                    }
                    Refusal::Lock => {
                        std::fs::write(&lock, "").unwrap();
                        "index.lock"
                    }
                    Refusal::Clean => "",
                    Refusal::Reverted => {
                        args.staged = false;
                        let mut files = repo.disk.clone();
                        files.retain(|p, _| !repo.index.contains_key(p));
                        files.extend(repo.head.clone());
                        repo.write(files);
                        ""
                    }
                };

                let before = repo.state();
                let res = save(&repo.dir, &args);
                prop_assert_eq!(repo.state(), before);
                match res {
                    Ok(saved) => {
                        prop_assert_eq!(want, "");
                        prop_assert_eq!((saved.changed, saved.commit), (false, None));
                    }
                    Err(e) => {
                        let e = format!("{e:#}");
                        prop_assert!(!want.is_empty() && e.contains(want), "{}", e);
                        prop_assert!(!e.contains("restoring"), "{}", e);
                    }
                }
                reach.hit(label, true);
                reach.hit("on an unborn branch", !born);

                // With the cause gone, the same save works.
                let _ = std::fs::remove_file(&lock);
                let _ = std::fs::remove_file(&flag);
                repo.save(&plan, false, &reach)
            })
            .unwrap_or_else(|e| panic!("{e}"));
        let mut minimums: Vec<_> = Refusal::ALL.iter().map(|(_, label)| (*label, 2)).collect();
        minimums.push(("on an unborn branch", 5));
        reach.check(&minimums);
    }

    /// Any text, or a truncated message.
    fn any_message() -> impl Strategy<Value = String> {
        prop_oneof![
            3 => message(),
            2 => (message(), any::<Index>()).prop_map(|(m, at)| {
                m.chars().take(at.index(m.chars().count() + 1)).collect()
            }),
            1 => any::<String>(),
            1 => "(?s).{0,20}\n\n(Yonk-Entities|Bead|yonk-intent):.{0,20}",
        ]
    }

    /// Damaged and garbage files, not only messages: `entity_names` and
    /// `build_message` never panic, and what they write parses back.
    #[test]
    fn any_message_and_file_parse_back() {
        let reach = Reach::default();
        let file = (spec(), prop::collection::vec(damage(), 0..3));
        let any_intent = prop_oneof![intent(), prop::option::of(any::<String>())];
        let any_bead = prop::option::of("\\S{1,8}");
        let inputs = (
            any_message(),
            any_intent,
            any_bead,
            prop::collection::vec((file, any::<bool>()), 1..4),
        );
        TestRunner::new(config(256))
            .run(&inputs, |(message, intent, bead, files)| {
                let mut diffs = Vec::new();
                let mut want = BTreeSet::new();
                for (i, ((spec, damage), added)) in files.iter().enumerate() {
                    let whole = Source::new(spec, &mut (i * 100)).bytes();
                    let broken = damage.iter().fold(whole.clone(), break_bytes);
                    let ext = match spec.lang {
                        Ts => "ts",
                        Py => "py",
                        Go => "go",
                        Txt => "txt",
                    };
                    let path = format!("src/a b{i}.{ext}");
                    let old = (!added).then_some(&whole[..]);
                    let diff = diff_file(&path, old, Some(&broken));
                    let listed = diff.entities.iter();
                    want.extend(listed.map(|e| trailers::one_line(&format!("{path}::{}", e.name))));
                    // Twice: the names must not repeat.
                    diffs.push((path.clone(), diff.clone()));
                    diffs.push((path, diff));
                }
                let entities = entity_names(&diffs);
                let subject = message.lines().find(|l| !l.trim().is_empty());
                let Some(subject) = subject.map(str::to_owned) else {
                    return Ok(()); // refused before it gets here
                };
                let plan = Save {
                    ops: Vec::new(),
                    stage: 0,
                    staged: false,
                    message,
                    bead,
                    intent,
                };
                let given = plan.intent.clone().filter(|i| !i.trim().is_empty());
                let t = Trailers {
                    entities,
                    intent: given.or(Some(subject)),
                    bead: plan.bead.clone(),
                };
                let out = build_message(&plan.message, &mut t.clone());
                check_message(&out, &plan, &want)?;
                // The result as the next message, as in a reused message.
                let again = build_message(&out, &mut t.clone());
                check_message(&again, &plan, &want)?;
                reach.hit("messages", true);
                reach.hit("messages with entities", !want.is_empty());
                let old = trailers::parse(&plan.message);
                reach.hit("messages with old entities", !old.entities.is_empty());
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        reach.check(&[
            ("messages", 200),
            ("messages with entities", 30),
            ("messages with old entities", 12),
        ]);
    }

    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        args: SaveArgs,
    }

    #[test]
    fn the_command_line_keeps_the_message() {
        use clap::Parser as _;
        let reach = Reach::default();
        let inputs = (any_message(), any::<String>(), any::<bool>());
        TestRunner::new(config(256))
            .run(&inputs, |(message, intent, staged)| {
                let intent_arg = format!("--intent={intent}");
                let mut argv = vec!["save", &intent_arg];
                if staged {
                    argv.push("--staged");
                }
                argv.extend(["--", &message]);
                let args = Cli::try_parse_from(argv)
                    .map_err(|e| TestCaseError::fail(e.to_string()))?
                    .args;
                prop_assert_eq!(&args.message, &message);
                prop_assert_eq!(args.intent, Some(intent));
                prop_assert_eq!((args.staged, args.bead), (staged, None));
                reach.hit("leading dashes", message.starts_with('-'));
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        reach.check(&[("leading dashes", 5)]);
        // Without `--` a mistyped flag is an error, not a message.
        assert!(Cli::try_parse_from(["save", "--stagd"]).is_err());
    }

    // --- What the properties found ----------------------------------------

    fn plan(message: &str) -> Save {
        Save {
            ops: Vec::new(),
            stage: 0,
            staged: false,
            message: message.to_owned(),
            bead: None,
            intent: None,
        }
    }

    /// A repository with one committed function `f` in `a.py`.
    fn small_repo(hooks: &Hooks) -> Repo {
        let repo = Repo::new(hooks);
        std::fs::write(repo.dir.join("a.py"), "def f():\n    return 1\n").unwrap();
        repo.git(&["add", "a.py"]);
        repo.git(&["commit", "-q", "-m", "base"]);
        repo
    }

    fn last_message(repo: &Repo) -> String {
        let commit = String::from_utf8(repo.git(&["cat-file", "commit", "HEAD"])).unwrap();
        commit.split_once("\n\n").unwrap().1.to_owned()
    }

    /// `git add -u` stayed in the index when a hook refused the commit. The
    /// message is longer than a pipe holds: git ends without reading it, and
    /// the error was the broken pipe instead of the hook's words.
    #[cfg(unix)]
    #[test]
    fn a_failing_hook_leaves_the_index_and_is_reported() {
        let hooks = Hooks::new();
        let repo = small_repo(&hooks);
        std::fs::write(repo.dir.join("a.py"), "def f():\n    return 2\n").unwrap();
        std::fs::write(repo.dir.join("new.py"), "x = 1\n").unwrap();
        std::fs::write(repo.dir.join(".git/fail-hook"), "").unwrap();
        for staged in [false, true] {
            if staged {
                repo.git(&["add", "a.py"]);
            }
            let before = repo.state();
            let mut args = plan(&"long line\n".repeat(50_000)).args();
            args.staged = staged;
            let err = format!("{:#}", save(&repo.dir, &args).unwrap_err());
            assert_eq!(err, "git commit failed: the hook says no");
            assert_eq!(repo.state(), before);
        }
    }

    /// An edit staged, then undone in the worktree: nothing to save, but
    /// `git add -u` had already dropped the staged version.
    #[test]
    fn nothing_to_save_keeps_the_staged_version() {
        let hooks = Hooks::new();
        let repo = small_repo(&hooks);
        let old = repo.read("a.py").unwrap();
        std::fs::write(repo.dir.join("a.py"), "def f():\n    return 2\n").unwrap();
        repo.git(&["add", "a.py"]);
        std::fs::write(repo.dir.join("a.py"), old).unwrap();
        let before = repo.state();
        let saved = save(&repo.dir, &plan("fix: x").args()).unwrap();
        assert!(!saved.changed && saved.commit.is_none());
        assert_eq!(repo.state(), before);
    }

    /// `--cleanup=whitespace` dropped blank lines and trailing spaces.
    #[test]
    fn the_message_is_committed_verbatim() {
        let hooks = Hooks::new();
        let repo = small_repo(&hooks);
        std::fs::write(repo.dir.join("a.py"), "def f():\n    return 2\n").unwrap();
        let text = "\nfix: x  \n\n\n# kept\n\n\nlast\r\n  end";
        save(&repo.dir, &plan(text).args()).unwrap();
        let want = format!("{text}\n\nYonk-Entities: a.py::f\nYonk-Intent: fix: x\n");
        assert_eq!(last_message(&repo), want);
    }

    /// A reused message added its old entities to the new commit's.
    #[test]
    fn old_entities_in_the_message_are_not_this_commits() {
        let message = "fix: x\n\nYonk-Entities: b.py::gone\nBead: b-1";
        for (bead, want) in [(None, "b-1"), (Some("b-2".to_owned()), "b-2")] {
            let mut t = Trailers {
                entities: vec!["a.py::f".into()],
                intent: Some("x".into()),
                bead,
            };
            let out = build_message(message, &mut t);
            assert!(out.starts_with(message), "{out}");
            assert_eq!(trailers::parse(&out), t);
            assert_eq!(t.entities, ["a.py::f"]);
            assert_eq!(t.bead.as_deref(), Some(want));
        }
    }

    /// Git trusts a file's time and size unless the file is as new as the
    /// index. Restored with a newer time, the index hid this edit.
    #[cfg(unix)]
    #[test]
    fn a_restored_index_still_shows_a_same_size_edit() {
        let hooks = Hooks::new();
        let repo = small_repo(&hooks);
        repo.git(&["config", "core.checkStat", "minimal"]);
        repo.git(&["config", "core.trustctime", "false"]);
        let path = repo.dir.join("a.py");
        let time = std::time::SystemTime::now() - std::time::Duration::from_secs(100);
        let at_time = |p: &Path| {
            let f = File::options().write(true).open(p).unwrap();
            f.set_modified(time).unwrap();
        };
        // As if the add and the edit fell into one tick of the clock.
        at_time(&path);
        repo.git(&["add", "a.py"]);
        at_time(&repo.dir.join(".git/index"));
        std::fs::write(&path, "def f():\n    return 2\n").unwrap();
        at_time(&path);
        std::fs::write(repo.dir.join(".git/fail-hook"), "").unwrap();
        save(&repo.dir, &plan("fix: x").args()).unwrap_err();
        assert_eq!(repo.git(&["diff", "--name-only"]), b"a.py\n");
        assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), b"");
    }
}
