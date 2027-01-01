//! A call one side adds to a method the other side deleted in another file
//! (bead yonk-zerh0, vscode 613fe2ad5a63 `agentService.ts`): git conflicts
//! the file, so its conflict stays instead of a clean entity merge that calls
//! a method that is gone. Real `git merge` runs with yonk as the driver.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn git(dir: &Path, args: &[&str]) -> Output {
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
        "yonk-deleted-method-{name}-{}",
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

/// The merge of `service.ts`: whether it kept markers, its text, git's
/// stderr, and the stats lines.
struct Merged {
    conflict: bool,
    text: String,
    err: String,
    stats: String,
}

fn merge(dir: &Path) -> Merged {
    let out = git(dir, &["merge", "--no-edit", "feature"]);
    let text = std::fs::read_to_string(dir.join("service.ts")).unwrap();
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!err.contains("panicked"), "{err}");
    Merged {
        conflict: text.contains("<<<<<<<"),
        text,
        err,
        stats: std::fs::read_to_string(dir.join(".git/yonk/stats.jsonl")).unwrap_or_default(),
    }
}

/// One side (ours if `ours_deletes`) adds `count` and makes `deletion`; the
/// other adds `close`, which calls `unregister`, at the same spot.
fn close_against(
    name: &str,
    base: &[(&str, &str)],
    ours_deletes: bool,
    deletion: &Edits,
    call: &str,
) -> Merged {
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
    merge(&dir)
}

fn assert_clean(m: &Merged, name: &str) {
    assert!(!m.conflict, "{name}: {}\n{}", m.err, m.text);
    assert!(!m.err.contains("kept git's conflict"), "{name}: {}", m.err);
    assert!(m.text.contains("count()"), "{name}: {}", m.text);
    assert!(m.text.contains("close("), "{name}: {}", m.text);
}

#[test]
fn a_call_to_a_method_the_other_side_deleted_keeps_gits_conflict() {
    // git merges files in path order: one registry before, one after.
    for (n, file) in ["registry.ts", "zregistry.ts"].into_iter().enumerate() {
        for ours_deletes in [true, false] {
            let m = close_against(
                &format!("gone-{n}-{ours_deletes}"),
                &[(file, REGISTRY)],
                ours_deletes,
                &[(file, Some(REGISTRY_WITHOUT.as_bytes()))],
                CLOSE,
            );
            assert!(m.conflict, "{file} {ours_deletes}: {}\n{}", m.err, m.text);
            let side = if ours_deletes { "ours" } else { "theirs" };
            let line = format!(
                "yonk merge: service.ts: kept git's conflict: its new code calls \
                 `unregister`, which {side} deleted in {file}"
            );
            assert!(m.err.contains(&line), "{}", m.err);
            assert!(m.stats.contains("line:cross-file-conflict"), "{}", m.stats);
        }
    }
}

#[test]
fn a_method_deleted_with_its_file_keeps_gits_conflict() {
    let m = close_against("file", &[("registry.ts", REGISTRY)], true, &[("registry.ts", None)], CLOSE);
    assert!(m.conflict, "{}\n{}", m.err, m.text);
}

#[test]
fn a_method_still_defined_elsewhere_stays_clean() {
    let without = Some(REGISTRY_WITHOUT.as_bytes());
    let base_class = "export class Base {\n  unregister(id: string) {}\n}\n";
    let extends = REGISTRY.replace("class Registry", "class Registry extends Base");
    let extends_without = REGISTRY_WITHOUT.replace("class Registry", "class Registry extends Base");
    let named = CLOSE.replace("this.registry", "new Base()");
    for ours_deletes in [true, false] {
        let run = |name: &str, base: &[(&str, &str)], deletion: &Edits, call: &str| {
            let m = close_against(
                &format!("{name}-{ours_deletes}"),
                base,
                ours_deletes,
                deletion,
                call,
            );
            assert_clean(&m, name);
        };
        run(
            "moved",
            &[("registry.ts", REGISTRY)],
            &[("registry.ts", without), ("base.ts", Some(base_class.as_bytes()))],
            CLOSE,
        );
        run(
            "named",
            &[("registry.ts", REGISTRY), ("base.ts", base_class)],
            &[("registry.ts", without)],
            &named,
        );
        run(
            "inherited",
            &[("registry.ts", &extends), ("base.ts", base_class)],
            &[("registry.ts", Some(extends_without.as_bytes()))],
            CLOSE,
        );
    }
}

#[test]
fn an_unrelated_class_with_the_method_does_not_hide_the_deletion() {
    let other = "export class Hotkeys {\n  unregister(id: string) {}\n}\n";
    let m = close_against(
        "unrelated",
        &[("registry.ts", REGISTRY), ("lib/hotkeys.ts", other)],
        true,
        &[("registry.ts", Some(REGISTRY_WITHOUT.as_bytes()))],
        CLOSE,
    );
    assert!(m.conflict, "{}\n{}", m.err, m.text);
}

#[test]
fn two_new_methods_side_by_side_stay_clean() {
    // Nothing deleted, and a change to the registry that keeps the method.
    let edited = REGISTRY.replace("this.ids.delete(id)", "this.ids.delete(id.trim())");
    for (n, deletion) in [&[][..], &[("registry.ts", Some(edited.as_bytes()))]]
        .into_iter()
        .enumerate()
    {
        for ours in [true, false] {
            let name = format!("beside-{n}-{ours}");
            let m = close_against(&name, &[("registry.ts", REGISTRY)], ours, deletion, CLOSE);
            assert_clean(&m, &name);
        }
    }
}

#[test]
fn a_name_in_a_comment_or_a_string_stays_clean() {
    let without: &Edits = &[("registry.ts", Some(REGISTRY_WITHOUT.as_bytes()))];
    for (n, line) in ["// this.registry.unregister(id);", "log('registry.unregister(id)');"]
        .into_iter()
        .enumerate()
    {
        let call = CLOSE.replace("this.registry.unregister(id);", line);
        let name = format!("text-{n}");
        let m = close_against(&name, &[("registry.ts", REGISTRY)], true, without, &call);
        assert_clean(&m, &name);
    }
}

#[test]
fn a_conflict_is_never_added_where_git_merges_clean() {
    let close = service_with(CLOSE);
    let edited = SERVICE.replace("import { Registry }", "// The service.\nimport { Registry }");
    let dir = repo(
        "git-clean",
        &[("service.ts", SERVICE), ("registry.ts", REGISTRY)],
        &[
            ("service.ts", Some(edited.as_bytes())),
            ("registry.ts", Some(REGISTRY_WITHOUT.as_bytes())),
        ],
        &[("service.ts", Some(close.as_bytes()))],
    );
    assert!(!git_conflicts(&dir, SERVICE, &edited, &close));
    let m = merge(&dir);
    assert!(!m.conflict && !m.err.contains("kept git's"), "{}", m.err);
}

#[test]
fn a_file_that_cannot_be_read_leaves_the_merge_as_it_is() {
    // Latin-1: not UTF-8, so what it defines is unknown.
    let mut latin1 = b"// caf\xe9\n".to_vec();
    latin1.extend_from_slice(REGISTRY_WITHOUT.as_bytes());
    for ours in [true, false] {
        let base = [("registry.ts", REGISTRY)];
        let m = close_against(
            &format!("latin1-{ours}"),
            &base,
            ours,
            &[("registry.ts", Some(&latin1))],
            CLOSE,
        );
        assert_clean(&m, "latin1");
        let plain = close_against(&format!("plain-{ours}"), &base, ours, &[], CLOSE);
        assert_eq!(m.text, plain.text);
    }
}

#[test]
fn a_name_many_changed_files_call_does_not_merge_them_all() {
    // Each of `many` files calls `check.equal`, a library's method, and both
    // sides change every file: theirs drops one of the calls.
    let many = 120;
    let file = |ours: bool, theirs: bool| {
        let mut text = String::from("import { check } from 'check';\n");
        for i in 0..60 {
            let value = if ours && i == 2 { "two" } else { "one" };
            let call = if theirs && i == 50 { "" } else { "check.equal(a, b);" };
            text += &format!(
                "\nexport function case{i}(a: number, b: number) {{\n  const name = '{value}';\n  {call}\n  return [name, a + b, a * b, a - b];\n}}\n"
            );
        }
        text
    };
    let (base, ours, theirs) = (file(false, false), file(true, false), file(false, true));
    let paths: Vec<String> = (0..many).map(|i| format!("case{i}.ts")).collect();
    // How long the driver takes for `service.ts` whose new code makes `call`.
    let time = |name: &str, call: &str| {
        let close = service_with(&format!("\n  close(id: string) {{\n    {call}\n  }}\n"));
        let count = service_with(COUNT);
        let (mut b, mut o, mut t) = (Vec::new(), Vec::new(), Vec::new());
        for path in &paths {
            b.push((path.as_str(), base.as_str()));
            o.push((path.as_str(), Some(ours.as_bytes())));
            t.push((path.as_str(), Some(theirs.as_bytes())));
        }
        b.push(("service.ts", SERVICE));
        o.push(("service.ts", Some(close.as_bytes())));
        t.push(("service.ts", Some(count.as_bytes())));
        let dir = repo(name, &b, &o, &t);
        assert!(git_conflicts(&dir, SERVICE, &close, &count), "{name}");
        // Only this file reaches the driver; git merges the others itself.
        write(&dir, &[(".git/info/attributes", "case*.ts !merge\n")]);
        let start = std::time::Instant::now();
        let m = merge(&dir);
        let took = start.elapsed();
        assert_clean(&m, name);
        took
    };
    let plain = time("wide-plain", "check.other(id);");
    let called = time("wide-called", "check.equal(id, id);");
    // Merging them all took 60 times as long as the rest of the merge, so the
    // comparison holds on a slow machine too.
    let limit = plain * 5 + std::time::Duration::from_secs(2);
    assert!(called < limit, "{called:?} against {plain:?}");
}
