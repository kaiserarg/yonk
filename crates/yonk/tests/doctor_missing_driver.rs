//! `yonk doctor` warns when the repo's `.gitattributes` names a merge driver
//! this clone has not installed (bead yonk-cw5k9.19), and Yonk still leaves
//! those files to git. Local git only, no network.
//!
//! next.js in miniature: a numbered list of error messages has a merge driver
//! of its own that renumbers one side's new entries. Git runs it only in a
//! clone that installed it, and says nothing in any other.

#[path = "../src/test_support.rs"]
mod test_support;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A temp git repo with an isolated config, removed on drop.
struct Repo {
    root: PathBuf,
    dir: PathBuf,
    path_env: OsString,
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

impl Repo {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("yonk-missing-driver-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("repo");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(root.join("gitconfig"), "").unwrap();
        // The merge driver runs `yonk` from PATH: the built binary.
        let bin = Path::new(env!("CARGO_BIN_EXE_yonk")).parent().unwrap();
        let mut paths = vec![bin.to_path_buf()];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let r = Repo {
            root,
            dir,
            path_env: std::env::join_paths(paths).unwrap(),
        };
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn cmd(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.current_dir(&self.dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("PATH", &self.path_env)
            .env("YONK_STATS", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.root.join("gitconfig"))
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com");
        c
    }

    fn git_out(&self, args: &[&str]) -> Output {
        self.cmd("git")
            .args(args)
            .output()
            .expect("git is installed")
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.git_out(args);
        assert!(
            out.status.success(),
            "git {args:?}: {}{}",
            text(&out.stdout),
            text(&out.stderr)
        );
        text(&out.stdout).trim().to_string()
    }

    fn setup(&self) -> String {
        let out = self
            .cmd(env!("CARGO_BIN_EXE_yonk"))
            .args(["setup", "--no-merge-check"])
            .output()
            .expect("run yonk");
        assert!(out.status.success(), "{}", text(&out.stderr));
        text(&out.stdout)
    }

    fn write(&self, rel: &str, body: &str) {
        std::fs::write(self.dir.join(rel), body).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.dir.join(rel)).unwrap()
    }

    fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--no-verify", "-m", msg]);
    }

    /// The unmerged paths after a stopped merge.
    fn conflicted(&self) -> Vec<String> {
        self.git(&["diff", "--name-only", "--diff-filter=U"])
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

/// The `codes.json` of a version: its messages, numbered from 1.
fn codes(messages: &[&str]) -> String {
    let lines: Vec<String> = messages
        .iter()
        .enumerate()
        .map(|(i, m)| format!("  \"{}\": \"{m}\"", i + 1))
        .collect();
    format!("{{\n{}\n}}\n", lines.join(",\n"))
}

const BASE: &str = "Missing config";
const OURS: &str = "Port is taken";
const THEIRS: &str = "Unknown route";
const ATTRS: &str = "codes.json merge=codes\n";

/// The `attributes` check of `yonk doctor --json`, and the exit code.
fn doctor(r: &Repo) -> (i32, serde_json::Value) {
    let out = r
        .cmd(env!("CARGO_BIN_EXE_yonk"))
        .args(["doctor", "--json"])
        .output()
        .expect("run yonk");
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).expect("doctor prints JSON");
    let check = doc["checks"]
        .as_array()
        .and_then(|checks| checks.iter().find(|c| c["check"] == "attributes"))
        .expect("an attributes check")
        .clone();
    (out.status.code().unwrap(), check)
}

/// A repo with `attrs`, committed, before `yonk setup`.
fn repo(name: &str, attrs: &str) -> Repo {
    let r = Repo::new(name);
    r.write(".gitattributes", attrs);
    r.write("codes.json", &codes(&[BASE]));
    r.commit("base");
    r
}

#[test]
fn doctor_warns_about_a_driver_that_is_not_installed() {
    type Prepare = fn(&Repo);
    let cases: &[(&str, &str, Prepare, &str)] = &[
        ("plain", ATTRS, |_| {}, "for: codes.json"),
        (
            "name-only",
            ATTRS,
            |r| {
                r.git(&["config", "merge.codes.name", "Renumber the codes"]);
            },
            "for: codes.json",
        ),
        (
            "empty",
            ATTRS,
            |r| {
                r.git(&["config", "merge.codes.driver", ""]);
            },
            "for: codes.json",
        ),
        (
            "nested",
            "* text=auto\n",
            |r| {
                std::fs::create_dir(r.dir.join("sub")).unwrap();
                r.write("sub/.gitattributes", ATTRS);
                r.commit("nested attributes");
            },
            "for: codes.json (in sub/.gitattributes)",
        ),
    ];
    for (name, attrs, prepare, says) in cases {
        let r = repo(name, attrs);
        r.setup();
        prepare(&r);
        let (code, check) = doctor(&r);
        assert_eq!(code, 0, "{name}: {check}");
        assert_eq!(check["status"], "warn", "{name}: {check}");
        let detail = check["detail"].as_str().unwrap();
        assert_eq!(detail.matches("`codes`").count(), 1, "{name}: {detail}");
        assert_eq!(detail.matches("codes.json").count(), 1, "{name}: {detail}");
        assert!(detail.ends_with(says), "{name}: {detail}");
        let fix = check["fix"].as_str().unwrap();
        assert!(fix.contains("merge.codes.driver is set"), "{name}: {fix}");
        assert!(!fix.contains('\n'), "{name}: {fix}");
    }
}

#[test]
fn doctor_names_every_missing_driver() {
    let r = repo("two", "codes.json merge=codes\n*.snap merge=snap\n");
    r.setup();
    let (code, check) = doctor(&r);
    assert_eq!(code, 0, "{check}");
    let detail = check["detail"].as_str().unwrap();
    assert!(detail.contains("`codes`"), "{detail}");
    assert!(detail.ends_with("for: *.snap"), "{detail}");
    let fix = check["fix"].as_str().unwrap();
    assert!(
        fix.contains("merge.codes.driver, merge.snap.driver are set"),
        "{fix}"
    );
}

#[test]
fn doctor_is_quiet_when_nothing_is_missing() {
    type Prepare = fn(&Repo);
    let cases: &[(&str, &str, Prepare)] = &[
        ("local", ATTRS, |r| {
            r.git(&["config", "merge.codes.driver", "codes-merge %O %A %B"]);
        }),
        ("global", ATTRS, |r| {
            r.git(&[
                "config",
                "--global",
                "merge.codes.driver",
                "codes-merge %O %A %B",
            ]);
        }),
        (
            "built-in",
            "a merge=text\nb merge=binary\nc merge=union\nd -merge\n",
            |_| {},
        ),
    ];
    for (name, attrs, prepare) in cases {
        let r = repo(name, attrs);
        r.setup();
        prepare(&r);
        let (code, check) = doctor(&r);
        assert_eq!(
            (code, check["status"].as_str()),
            (0, Some("ok")),
            "{name}: {check}"
        );
        assert!(check["fix"].is_null(), "{name}: {check}");
    }
}

/// Git does not read a `.gitattributes` that is a symlink, so what it names
/// does not count.
#[cfg(unix)]
#[test]
fn doctor_ignores_a_symlinked_attributes_file() {
    let r = repo("symlink", "");
    r.write("attrs.txt", ATTRS);
    std::fs::remove_file(r.dir.join(".gitattributes")).unwrap();
    std::os::unix::fs::symlink("attrs.txt", r.dir.join(".gitattributes")).unwrap();
    let (_, check) = doctor(&r);
    assert!(
        !check["detail"].as_str().unwrap().contains("`codes`"),
        "{check}"
    );
}

#[test]
fn a_failed_check_stays_failed_and_names_the_driver() {
    let r = repo("no-setup", ATTRS);
    let (code, check) = doctor(&r);
    assert_eq!(code, 1, "{check}");
    assert_eq!(check["status"], "fail", "{check}");
    assert!(
        check["detail"].as_str().unwrap().contains("`codes`"),
        "{check}"
    );
    let fix = check["fix"].as_str().unwrap();
    assert!(fix.starts_with("run `yonk setup`; "), "{fix}");
}

/// Sets Yonk up in a repo with `attrs`, changes `file` from `base` on two
/// branches, and merges `theirs` into `ours`. Returns the repo and whether
/// the merge stopped.
fn merge(
    name: &str,
    attrs: &str,
    file: &str,
    [base, ours, theirs]: [&str; 3],
    install: fn(&Repo),
) -> (Repo, bool) {
    let r = Repo::new(name);
    r.write(".gitattributes", attrs);
    r.write(file, base);
    r.setup();
    install(&r);
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "theirs"]);
    r.write(file, theirs);
    r.commit("theirs");
    r.git(&["checkout", "-q", "main"]);
    r.write(file, ours);
    r.commit("ours");
    let out = r.git_out(&["merge", "--no-edit", "--no-verify", "theirs"]);
    (r, !out.status.success())
}

/// Both sides added a message under the same number. Yonk does not renumber
/// them on its own: without the repo's driver the file conflicts.
#[test]
fn without_the_driver_the_file_conflicts_in_both_orders() {
    let base = codes(&[BASE]);
    for (name, ours, theirs) in [("conflict-a", OURS, THEIRS), ("conflict-b", THEIRS, OURS)] {
        let sides = [&*base, &codes(&[BASE, ours]), &codes(&[BASE, theirs])];
        let (r, stopped) = merge(name, ATTRS, "codes.json", sides, |_| {});
        assert!(stopped, "{name}");
        assert_eq!(r.conflicted(), ["codes.json"], "{name}");
        let left = r.read("codes.json");
        for part in ["<<<<<<<", ">>>>>>>", ours, theirs] {
            assert!(left.contains(part), "{name}: {left}");
        }
        assert_eq!(doctor(&r).1["status"], "warn", "{name}");
    }
}

/// The same for a file Yonk would merge: two functions added at one place are
/// clean with Yonk (the control), but the repo named another driver.
#[test]
fn yonk_respects_the_attribute_on_a_file_it_could_merge() {
    let base = "export function a() {\n  return 1;\n}\n";
    let one = format!("{base}\nexport function b() {{\n  return 2;\n}}\n");
    let two = format!("{base}\nexport function c() {{\n  return 3;\n}}\n");
    for (name, ours, theirs) in [("ts-a", &one, &two), ("ts-b", &two, &one)] {
        let sides = [base, ours.as_str(), theirs.as_str()];
        let (r, stopped) = merge(name, "codes.ts merge=codes\n", "codes.ts", sides, |_| {});
        assert!(stopped, "{name}");
        assert_eq!(r.conflicted(), ["codes.ts"], "{name}");
        assert!(r.read("codes.ts").contains("<<<<<<<"), "{name}");

        let control = format!("{name}-control");
        let (_, stopped) = merge(&control, "", "codes.ts", sides, |_| {});
        assert!(!stopped, "{control}: Yonk merges it without the attribute");
    }
}

/// With the repo's driver installed git runs it, Yonk stays out of the way and
/// doctor has nothing to say.
#[test]
fn with_the_driver_the_merge_is_clean_in_both_orders() {
    // Appends the other side's last entry to ours as number 3.
    fn install(r: &Repo) {
        let script = r.root.join("codes-merge.sh");
        std::fs::write(
            &script,
            "added=$(sed -n 's/^  \"2\": //p' \"$2\")\n\
             { sed -e '$d' \"$1\" | sed -e '$s/$/,/'; printf '  \"3\": %s\\n}\\n' \"$added\"; } >\"$1.new\"\n\
             mv \"$1.new\" \"$1\"\n",
        )
        .unwrap();
        // Forward slashes: git hands the line to `sh` on every platform.
        let path = script.display().to_string().replace('\\', "/");
        r.git(&["config", "merge.codes.driver", &format!("sh '{path}' %A %B")]);
    }
    let base = codes(&[BASE]);
    for (name, ours, theirs) in [("clean-a", OURS, THEIRS), ("clean-b", THEIRS, OURS)] {
        let sides = [&*base, &codes(&[BASE, ours]), &codes(&[BASE, theirs])];
        let (r, stopped) = merge(name, ATTRS, "codes.json", sides, install);
        assert!(!stopped, "{name}");
        assert_eq!(
            r.read("codes.json"),
            codes(&[BASE, ours, theirs]),
            "{name}"
        );
        assert_eq!(doctor(&r).1["status"], "ok", "{name}");
    }
}
