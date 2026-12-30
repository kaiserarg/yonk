//! The rule of `crossfile_deleted_method.rs` where git runs the driver for
//! `git rebase` and `git cherry-pick` (bead yonk-3ud2r): a call one side adds
//! to a method the other side deleted in another file keeps git's conflict.
//! The picked commit comes from git's label for the other side, or from the
//! state a rebase keeps.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn git(dir: &Path, args: &[&str]) -> Output {
    git_env(dir, args, &[])
}

fn git_env(dir: &Path, args: &[&str], env: &[(&str, &Path)]) -> Output {
    Command::new("git")
        .current_dir(dir)
        .args(args)
        // Keep the user's and system git config out of the test.
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .env("GIT_CONFIG_GLOBAL", dir.join(".no-global-config"))
        .env("GIT_AUTHOR_NAME", "yonk-test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "yonk-test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .env("YONK_STATS", "1")
        .envs(env.iter().copied())
        .output()
        .expect("git runs")
}

fn ok(dir: &Path, args: &[&str]) {
    let out = git(dir, args);
    assert!(
        out.status.success(),
        "git {args:?} failed:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Removes the temp repo even when an assertion fails.
struct TempRepo(PathBuf);

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for TempRepo {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

fn write(dir: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

/// A repo whose `main` (ours) and `feature` (theirs) each made `base` into
/// the given files (`None` deletes one), with yonk as the driver for scripts.
fn repo(name: &str, base: &[(&str, &str)], ours: &Edits, theirs: &Edits) -> TempRepo {
    let dir = std::env::temp_dir().join(format!(
        "yonk-deleted-method-pick-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = TempRepo(dir);
    ok(&dir, &["init", "-q", "-b", "main"]);
    let driver = format!(
        "{} merge --marker-size %L %O %A %B %P",
        env!("CARGO_BIN_EXE_yonk")
    );
    ok(&dir, &["config", "merge.yonk.driver", &driver]);
    write(&dir, &[(".gitattributes", "*.ts merge=yonk\n")]);
    write(&dir, base);
    ok(&dir, &["add", "-A"]);
    ok(&dir, &["commit", "-q", "-m", "base"]);
    ok(&dir, &["checkout", "-q", "-b", "feature"]);
    apply(&dir, theirs, "theirs");
    ok(&dir, &["checkout", "-q", "main"]);
    apply(&dir, ours, "ours");
    dir
}

type Edits<'a> = [(&'a str, Option<&'a [u8]>)];

fn apply(dir: &Path, edits: &Edits, message: &str) {
    for (path, text) in edits {
        match text {
            Some(text) => std::fs::write(dir.join(path), text).unwrap(),
            None => std::fs::remove_file(dir.join(path)).unwrap(),
        }
    }
    ok(dir, &["add", "-A"]);
    ok(dir, &["commit", "-q", "--allow-empty", "-m", message]);
}

const SERVICE: &str = "import { Registry } from './registry';

export class Service {
  private readonly registry = new Registry();

  list() {
    return this.registry.all();
  }
}
";
const REGISTRY: &str = "export class Registry {
  private readonly ids = new Set<string>();

  all() {
    return [...this.ids];
  }

  unregister(id: string) {
    this.ids.delete(id);
  }
}
";
const REGISTRY_WITHOUT: &str = "export class Registry {
  private readonly ids = new Set<string>();

  all() {
    return [...this.ids];
  }
}
";
const CLOSE: &str = "
  close(id: string) {
    this.registry.unregister(id);
  }
";
const COUNT: &str = "
  count() {
    return this.list().length;
  }
";

/// `SERVICE` with `method` added at the end of its class.
fn service_with(method: &str) -> String {
    let head = SERVICE.strip_suffix("}\n").unwrap();
    format!("{head}{method}}}\n")
}

/// Whether git's own line merge conflicts these versions.
fn git_conflicts(dir: &Path, base: &str, ours: &str, theirs: &str) -> bool {
    let at = dir.join(".git");
    write(&at, &[("b", base), ("o", ours), ("t", theirs)]);
    let out = git(&at, &["merge-file", "-p", "o", "b", "t"]);
    !out.status.success()
}

/// How git runs the driver for a pick of `feature`'s commit onto `main`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum How {
    /// `git rebase main feature` with the plain driver: git's state names
    /// the commit.
    Rebase,
    /// `git cherry-pick feature` with git's label for the other side.
    CherryPick,
}

const BOTH: [How; 2] = [How::Rebase, How::CherryPick];

/// The merge of `service.ts`: whether it kept markers, its text, git's
/// stderr, and the stats lines.
struct Merged {
    conflict: bool,
    text: String,
    err: String,
    stats: String,
}

/// What `out`, a git run that called the driver, left in `file`.
fn merged(dir: &Path, file: &str, out: &Output) -> Merged {
    let text = std::fs::read_to_string(dir.join(file)).unwrap();
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!err.contains("panicked"), "{err}");
    let stats = std::fs::read_to_string(dir.join(".git/yonk/stats.jsonl")).unwrap_or_default();
    assert!(stats.contains("typescript"), "the driver never ran: {err}");
    Merged {
        conflict: text.contains("<<<<<<<"),
        text,
        err,
        stats,
    }
}

fn git_is_older_than_2_44(dir: &Path) -> bool {
    let version = String::from_utf8(git(dir, &["--version"]).stdout).unwrap();
    let mut parts = version.split_whitespace().nth(2).unwrap().split('.');
    let mut part = || parts.next().unwrap().parse::<u32>().unwrap();
    (part(), part()) < (2, 44)
}

/// Has the driver get git's label for the other side in a pick of `rev`.
/// Before Git 2.44 `%Y` stays as it is, so the label is written out there.
fn use_label(dir: &Path, rev: &str) {
    let label = if git_is_older_than_2_44(dir) {
        let id = String::from_utf8(git(dir, &["rev-parse", "--short", rev]).stdout).unwrap();
        format!("'{} (theirs)'", id.trim())
    } else {
        "%Y".to_owned()
    };
    let driver = format!(
        "{} merge --marker-size %L %O %A %B %P --theirs-label={label}",
        env!("CARGO_BIN_EXE_yonk")
    );
    ok(dir, &["config", "merge.yonk.driver", &driver]);
}

fn pick_env(dir: &Path, how: How, env: &[(&str, &Path)]) -> Merged {
    let args: &[&str] = match how {
        How::Rebase => &["rebase", "main", "feature"],
        How::CherryPick => {
            use_label(dir, "feature");
            &["cherry-pick", "feature"]
        }
    };
    merged(dir, "service.ts", &git_env(dir, args, env))
}

fn pick(dir: &Path, how: How) -> Merged {
    pick_env(dir, how, &[])
}

/// A repo where one side (ours if `ours_deletes`) adds `count` and makes
/// `deletion`, and the other adds `call` at the same spot, which git
/// conflicts.
fn close_against(
    name: &str,
    base: &[(&str, &str)],
    ours_deletes: bool,
    deletion: &Edits,
    call: &str,
) -> TempRepo {
    let (count, close) = (service_with(COUNT), service_with(call));
    let mut base = base.to_vec();
    base.push(("service.ts", SERVICE));
    let mut deletes = deletion.to_vec();
    deletes.push(("service.ts", Some(count.as_bytes())));
    let calls: &Edits = &[("service.ts", Some(close.as_bytes()))];
    let dir = if ours_deletes {
        repo(name, &base, &deletes, calls)
    } else {
        repo(name, &base, calls, &deletes)
    };
    assert!(git_conflicts(&dir, SERVICE, &count, &close), "{name}");
    dir
}

/// Ours deletes `unregister` from `registry.ts`, theirs calls it.
fn deleted_by_ours(name: &str) -> TempRepo {
    let deletion: &Edits = &[("registry.ts", Some(REGISTRY_WITHOUT.as_bytes()))];
    close_against(name, &[("registry.ts", REGISTRY)], true, deletion, CLOSE)
}

fn assert_kept(m: &Merged, side: &str, file: &str) {
    assert!(m.conflict, "{side} {file}: {}\n{}", m.err, m.text);
    let line = format!(
        "kept git's conflict: its new code calls `unregister`, which {side} deleted in {file}"
    );
    assert!(m.err.contains(&line), "{}", m.err);
    assert!(m.stats.contains("line:cross-file-conflict"), "{}", m.stats);
}

fn assert_clean(m: &Merged, name: &str) {
    assert!(!m.conflict, "{name}: {}\n{}", m.err, m.text);
    assert!(!m.err.contains("kept git's conflict"), "{name}: {}", m.err);
    assert!(m.text.contains("count()"), "{name}: {}", m.text);
    assert!(m.text.contains("close("), "{name}: {}", m.text);
}

#[test]
fn a_pick_that_calls_a_method_the_other_side_deleted_keeps_gits_conflict() {
    // git merges files in path order: one registry before, one after.
    for how in BOTH {
        for file in ["registry.ts", "zregistry.ts"] {
            for ours_deletes in [true, false] {
                let dir = close_against(
                    &format!("gone-{how:?}-{file}-{ours_deletes}"),
                    &[(file, REGISTRY)],
                    ours_deletes,
                    &[(file, Some(REGISTRY_WITHOUT.as_bytes()))],
                    CLOSE,
                );
                let side = if ours_deletes { "ours" } else { "theirs" };
                assert_kept(&pick(&dir, how), side, file);
            }
        }
    }
}

#[test]
fn a_method_still_defined_elsewhere_stays_clean() {
    let without = Some(REGISTRY_WITHOUT.as_bytes());
    let base_class = "export class Base {\n  unregister(id: string) {}\n}\n";
    let extends = REGISTRY.replace("class Registry", "class Registry extends Base");
    let extends_without = REGISTRY_WITHOUT.replace("class Registry", "class Registry extends Base");
    let named = CLOSE.replace("this.registry", "new Base()");
    type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a Edits<'a>, &'a str);
    let cases: [Case; 3] = [
        (
            "moved",
            &[("registry.ts", REGISTRY)],
            &[("registry.ts", without), ("base.ts", Some(base_class.as_bytes()))],
            CLOSE,
        ),
        (
            "named",
            &[("registry.ts", REGISTRY), ("base.ts", base_class)],
            &[("registry.ts", without)],
            &named,
        ),
        (
            "inherited",
            &[("registry.ts", &extends), ("base.ts", base_class)],
            &[("registry.ts", Some(extends_without.as_bytes()))],
            CLOSE,
        ),
    ];
    for how in BOTH {
        for ours_deletes in [true, false] {
            for (name, base, deletion, call) in cases {
                let name = format!("{name}-{how:?}-{ours_deletes}");
                let dir = close_against(&name, base, ours_deletes, deletion, call);
                assert_clean(&pick(&dir, how), &name);
            }
        }
    }
}

#[test]
fn a_picks_base_is_its_parent_not_the_merge_base() {
    // Only `feature^` has `unregister`, which `feature` calls: against the
    // merge base, nobody deleted it.
    let (count, close) = (service_with(COUNT), service_with(CLOSE));
    let dir = repo(
        "parent",
        &[("service.ts", SERVICE), ("registry.ts", REGISTRY_WITHOUT)],
        &[("service.ts", Some(count.as_bytes()))],
        &[("registry.ts", Some(REGISTRY.as_bytes()))],
    );
    ok(&dir, &["checkout", "-q", "feature"]);
    apply(&dir, &[("service.ts", Some(close.as_bytes()))], "close");
    ok(&dir, &["checkout", "-q", "main"]);
    assert!(git_conflicts(&dir, SERVICE, &count, &close));
    assert_kept(&pick(&dir, How::CherryPick), "ours", "registry.ts");
}

#[test]
fn a_deletion_only_staged_counts_as_ours() {
    let dir = close_against("index", &[("registry.ts", REGISTRY)], true, &[], CLOSE);
    write(&dir, &[("registry.ts", REGISTRY_WITHOUT)]);
    ok(&dir, &["add", "registry.ts"]);
    use_label(&dir, "feature");
    let out = git(&dir, &["cherry-pick", "-n", "feature"]);
    assert_kept(&merged(&dir, "service.ts", &out), "ours", "registry.ts");
}

#[test]
fn a_file_ours_renamed_is_checked() {
    for how in BOTH {
        let dir = deleted_by_ours(&format!("renamed-{how:?}"));
        ok(&dir, &["mv", "service.ts", "renamed.ts"]);
        ok(&dir, &["commit", "-q", "-m", "rename"]);
        use_label(&dir, "feature");
        let args: &[&str] = match how {
            How::Rebase => &["rebase", "main", "feature"],
            How::CherryPick => &["cherry-pick", "feature"],
        };
        let out = git(&dir, args);
        assert_kept(&merged(&dir, "renamed.ts", &out), "ours", "registry.ts");
    }
}

#[test]
fn a_cherry_pick_without_a_label_stays_as_it_was() {
    // Nothing names the commit: no label, and git keeps no state.
    let dir = deleted_by_ours("no-label");
    let out = git(&dir, &["cherry-pick", "feature"]);
    assert_clean(&merged(&dir, "service.ts", &out), "no label");
}

#[test]
fn each_of_several_cherry_picks_is_checked_without_a_label() {
    // Git keeps the pick it is running first in `sequencer/todo`, with an
    // abbreviated id.
    let (count, close) = (service_with(COUNT), service_with(CLOSE));
    let dir = repo(
        "several",
        &[
            ("service.ts", SERVICE),
            ("other.ts", SERVICE),
            ("registry.ts", REGISTRY),
        ],
        &[
            ("service.ts", Some(count.as_bytes())),
            ("other.ts", Some(count.as_bytes())),
            ("registry.ts", Some(REGISTRY_WITHOUT.as_bytes())),
        ],
        &[("service.ts", Some(close.as_bytes()))],
    );
    ok(&dir, &["checkout", "-q", "feature"]);
    apply(&dir, &[("other.ts", Some(close.as_bytes()))], "second");
    ok(&dir, &["checkout", "-q", "main"]);
    let out = git(&dir, &["cherry-pick", "main..feature"]);
    assert_kept(&merged(&dir, "service.ts", &out), "ours", "registry.ts");

    // Resolved, and not to nothing, which would stop the sequence.
    write(&dir, &[("service.ts", &format!("// resolved\n{count}"))]);
    ok(&dir, &["add", "service.ts"]);
    let editor = [("GIT_EDITOR", Path::new("true"))];
    let out = git_env(&dir, &["cherry-pick", "--continue"], &editor);
    assert_kept(&merged(&dir, "other.ts", &out), "ours", "registry.ts");
}

#[test]
fn a_picked_merge_commit_stays_as_it_was() {
    // Two parents: what git merged against is not known.
    let dir = deleted_by_ours("mainline");
    ok(&dir, &["checkout", "-q", "-b", "trunk", "feature^"]);
    ok(&dir, &["merge", "-q", "--no-ff", "--no-edit", "feature"]);
    ok(&dir, &["checkout", "-q", "main"]);
    use_label(&dir, "trunk");
    let out = git(&dir, &["cherry-pick", "-m", "1", "trunk"]);
    assert_clean(&merged(&dir, "service.ts", &out), "mainline");
}

#[test]
fn an_autostash_is_not_taken_for_the_last_pick() {
    // The stash is applied while git's state still names the last pick.
    let (count, close) = (service_with(COUNT), service_with(CLOSE));
    for file in ["service.ts", "renamed.ts"] {
        let dir = repo(
            &format!("autostash-{file}"),
            &[
                ("service.ts", SERVICE),
                ("registry.ts", REGISTRY),
                ("notes.ts", "export const a = 1;\n"),
            ],
            &[
                ("service.ts", Some(count.as_bytes())),
                ("registry.ts", Some(REGISTRY_WITHOUT.as_bytes())),
            ],
            &[("notes.ts", Some(b"export const a = 2;\n"))],
        );
        if file != "service.ts" {
            ok(&dir, &["mv", "service.ts", file]);
            ok(&dir, &["commit", "-q", "-m", "rename"]);
        }
        assert!(git_conflicts(&dir, SERVICE, &count, &close));
        ok(&dir, &["checkout", "-q", "feature"]);
        write(&dir, &[("service.ts", &close)]);
        let out = git(&dir, &["rebase", "--autostash", "main"]);
        assert!(out.status.success(), "{out:?}");
        assert_clean(&merged(&dir, file, &out), file);
    }
}

#[test]
fn a_file_git_merges_clean_costs_no_git_call() {
    let close = service_with(CLOSE);
    let edited = SERVICE.replace("import { Registry }", "// The service.\nimport { Registry }");
    // What the rule asks git for.
    let calls = ["diff-index", "cat-file", "rev-list", "--disambiguate"];
    for how in BOTH {
        let dir = repo(
            &format!("git-clean-{how:?}"),
            &[("service.ts", SERVICE), ("registry.ts", REGISTRY)],
            &[
                ("service.ts", Some(edited.as_bytes())),
                ("registry.ts", Some(REGISTRY_WITHOUT.as_bytes())),
            ],
            &[("service.ts", Some(close.as_bytes()))],
        );
        assert!(!git_conflicts(&dir, SERVICE, &edited, &close));
        let trace = dir.join(".git/trace");
        let m = pick_env(&dir, how, &[("GIT_TRACE", &trace)]);
        assert!(!m.conflict && !m.err.contains("kept git's"), "{}", m.err);
        let log = std::fs::read_to_string(&trace).unwrap();
        assert!(log.contains("yonk"), "{log}");
        for call in calls {
            assert!(!log.contains(call), "{how:?} {call}: {log}");
        }

        // The same trace does show them for a file git conflicts.
        let dir = deleted_by_ours(&format!("traced-{how:?}"));
        let trace = dir.join(".git/trace");
        assert!(pick_env(&dir, how, &[("GIT_TRACE", &trace)]).conflict);
        let log = std::fs::read_to_string(&trace).unwrap();
        for call in calls {
            assert!(log.contains(call), "{how:?} {call}: {log}");
        }
    }
}

#[test]
fn a_single_cherry_pick_is_checked_by_the_command_setup_installs() {
    let dir = deleted_by_ours("setup-pick");
    if git_is_older_than_2_44(&dir) {
        eprintln!("skipped: git older than 2.44 does not expand %Y");
        return;
    }
    // The installed command is a bare `yonk`, found on PATH.
    let bin = Path::new(env!("CARGO_BIN_EXE_yonk")).parent().unwrap();
    let old = std::env::var_os("PATH").unwrap_or_default();
    let dirs = std::iter::once(bin.to_owned()).chain(std::env::split_paths(&old));
    let path = PathBuf::from(std::env::join_paths(dirs).unwrap());
    let env = [("PATH", path.as_path())];
    let setup = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .current_dir(&*dir)
        .arg("setup")
        .env("PATH", &path)
        .env("HOME", &*dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join(".no-global-config"))
        .output()
        .expect("yonk runs");
    assert!(setup.status.success(), "{setup:?}");
    let out = git_env(&dir, &["cherry-pick", "feature"], &env);
    assert!(!out.status.success(), "{out:?}");
    assert_kept(&merged(&dir, "service.ts", &out), "ours", "registry.ts");
}

#[test]
fn an_unexpanded_label_merges_as_before() {
    // `%%Y` hands the driver a literal `%Y`, as git older than 2.44 does.
    let driver = format!(
        "{} merge --marker-size %L %O %A %B %P --theirs-label=%%Y",
        env!("CARGO_BIN_EXE_yonk")
    );
    // A rebase's state still names the commit.
    let dir = deleted_by_ours("unexpanded-rebase");
    ok(&dir, &["config", "merge.yonk.driver", &driver]);
    assert_kept(&pick(&dir, How::Rebase), "ours", "registry.ts");
    // A single cherry-pick leaves none, so it is not checked.
    let dir = deleted_by_ours("unexpanded-pick");
    ok(&dir, &["config", "merge.yonk.driver", &driver]);
    let out = git(&dir, &["cherry-pick", "feature"]);
    assert!(out.status.success(), "{out:?}");
    assert_clean(&merged(&dir, "service.ts", &out), "unexpanded");
}

#[test]
fn a_rebase_that_applies_patches_is_checked_with_the_label() {
    // `git rebase --apply` labels the other side with the bare subject.
    let dir = deleted_by_ours("apply-backend");
    let driver = format!(
        "{} merge --marker-size %L %O %A %B %P --theirs-label=%Y",
        env!("CARGO_BIN_EXE_yonk")
    );
    ok(&dir, &["config", "merge.yonk.driver", &driver]);
    let out = git(&dir, &["rebase", "--apply", "main", "feature"]);
    assert!(!out.status.success(), "{out:?}");
    assert_kept(&merged(&dir, "service.ts", &out), "ours", "registry.ts");
}
