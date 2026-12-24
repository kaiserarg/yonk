//! `<git-dir>/yonk/merge-facts` (bead yonk-lzj8f): what the driver asks git
//! about a whole merge is asked once per `git merge`, and never reused by
//! another. Runs the built binary as git's merge driver. Local git only.

#[allow(dead_code)]
#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use test_support::TempDir;

const LIB: &str = "export function foo(n: number): number {\n  return n + 1;\n}\n";
const APP: &str = "import { foo } from './lib';\n\nexport function main() {\n  return foo(1);\n}\n";
const NEW_CALLER: &str = "\nexport function extra() {\n  return foo(2);\n}\n";

/// A repo on `main` whose merge driver is yonk.
struct Repo(TempDir);

impl Repo {
    fn new(tag: &str, files: &[(&str, &str)]) -> Self {
        let r = Repo(TempDir::new(tag));
        r.git(&["init", "-q", "-b", "main"]);
        let driver = format!(
            "{} merge --marker-size %L %O %A %B %P",
            env!("CARGO_BIN_EXE_yonk")
        );
        r.git(&["config", "merge.yonk.driver", &driver]);
        r.write(".git/info/attributes", "* merge=yonk\n");
        r.commit(files, "base");
        r
    }

    fn run(&self, program: &str, args: &[&str], env: &[(&str, &Path)]) -> Output {
        Command::new(program)
            .args(args)
            .current_dir(self.0.path())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("YONK_REPLAY")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    fn ok(&self, program: &str, args: &[&str], env: &[(&str, &Path)]) -> String {
        let out = self.run(program, args, env);
        assert!(
            out.status.success(),
            "{program} {args:?}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn git(&self, args: &[&str]) -> String {
        self.ok("git", args, &[])
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.0.join(rel)).unwrap()
    }

    fn commit(&self, files: &[(&str, &str)], message: &str) {
        for (rel, text) in files {
            self.write(rel, text);
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
    }

    /// Rename `foo` to `bar` with `yonk refactor`, recorded in a trailer.
    fn rename_foo(&self) {
        self.ok(
            env!("CARGO_BIN_EXE_yonk"),
            &["refactor", "rename", "src/lib.ts::foo", "bar", "--commit"],
            &[],
        );
    }

    fn facts(&self) -> PathBuf {
        self.0.join(".git/yonk/merge-facts")
    }
}

/// The argument lists of the git commands a `GIT_TRACE2_EVENT` file records.
fn started(trace: &Path) -> Vec<Vec<String>> {
    std::fs::read_to_string(trace)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).expect("one JSON event per line"))
        .filter(|e| e["event"] == "start")
        .map(|e| {
            let argv = e["argv"].as_array().expect("argv");
            argv.iter()
                .map(|a| a.as_str().unwrap_or_default().to_owned())
                .collect()
        })
        .collect()
}

/// Six files changed on both sides, three of them with a new package import
/// (whose check needs the merge base too): one `merge-base` and one trailer
/// `log` per side for the whole merge.
#[test]
fn a_merge_of_many_files_asks_git_once() {
    let names: Vec<String> = (0..6).map(|i| format!("src/f{i}.ts")).collect();
    let base = "export function a() {\n  return 1;\n}\n\nexport function b() {\n  return 1;\n}\n";
    let ours = |i: usize| {
        let import = if i < 3 {
            "import pad from 'left-pad';\n\nexport const p = pad;\n\n"
        } else {
            ""
        };
        format!("{import}{}", base.replacen("return 1", "return 2", 1))
    };
    let theirs = format!("{base}\nexport function c() {{\n  return 3;\n}}\n");

    let mut files: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), base)).collect();
    files.push((
        "package.json",
        "{\n  \"dependencies\": { \"left-pad\": \"1\" }\n}\n",
    ));
    let r = Repo::new("facts-speed", &files);
    r.git(&["checkout", "-q", "-b", "theirs"]);
    let side: Vec<(&str, &str)> = names
        .iter()
        .map(|n| (n.as_str(), theirs.as_str()))
        .collect();
    r.commit(&side, "theirs");
    r.git(&["checkout", "-q", "main"]);
    let texts: Vec<String> = (0..6).map(ours).collect();
    let side: Vec<(&str, &str)> = names
        .iter()
        .zip(&texts)
        .map(|(n, t)| (n.as_str(), t.as_str()))
        .collect();
    r.commit(&side, "ours");

    let out = TempDir::new("facts-trace");
    let trace = out.join("trace.json");
    r.ok(
        "git",
        &["merge", "-q", "--no-edit", "theirs"],
        &[("GIT_TRACE2_EVENT", &trace)],
    );
    for (i, name) in names.iter().enumerate() {
        let text = r.read(name);
        assert!(
            text.contains("return 2") && text.contains("return 3"),
            "{text}"
        );
        assert_eq!(text.contains("left-pad"), i < 3, "{text}");
    }
    let runs = started(&trace);
    let count = |what: &str| {
        runs.iter()
            .filter(|argv| argv.iter().any(|a| a.contains(what)))
            .count()
    };
    // The npm check did run, for each file with a new import.
    assert!(count("cat-file") >= 3, "{runs:#?}");
    assert_eq!(count("merge-base"), 1, "{runs:#?}");
    assert_eq!(count("trailers:key=Yonk-Refactor"), 2, "{runs:#?}");
}

/// Every file, not only the first, gets the recorded rename.
#[test]
fn a_recorded_rename_reaches_new_callers_in_every_file() {
    let apps = ["src/a.ts", "src/b.ts", "src/c.ts"];
    let mut files = vec![("src/lib.ts", LIB)];
    files.extend(apps.map(|a| (a, APP)));
    let r = Repo::new("facts-replay", &files);
    r.git(&["checkout", "-q", "-b", "rename"]);
    r.rename_foo();
    r.git(&["checkout", "-q", "main"]);
    let more = format!("{APP}{NEW_CALLER}");
    r.commit(&apps.map(|a| (a, more.as_str())), "new callers");
    r.git(&["merge", "-q", "--no-edit", "rename"]);
    for app in apps {
        assert_eq!(r.read(app), more.replace("foo", "bar"), "{app}");
    }
    assert!(r.facts().is_file());
}

/// An aborted merge's facts (no operations) don't hide the rename recorded
/// before the next merge of the same branch; nor does a damaged file.
#[test]
fn facts_of_another_run_are_not_reused() {
    for (tag, damaged) in [("facts-stale", None), ("facts-damaged", Some("ops\nend\n"))] {
        let r = Repo::new(tag, &[("src/lib.ts", LIB), ("src/app.ts", APP)]);
        r.git(&["checkout", "-q", "-b", "theirs"]);
        r.commit(
            &[("src/app.ts", &format!("{APP}{NEW_CALLER}"))],
            "new caller",
        );
        r.git(&["checkout", "-q", "main"]);
        let edited = APP.replace("export function main", "// Starts.\nexport function main");
        r.commit(&[("src/app.ts", &edited)], "comment");

        r.git(&["merge", "-q", "--no-commit", "--no-ff", "theirs"]);
        assert!(r.read("src/app.ts").contains("foo(2)"));
        let first = std::fs::read_to_string(r.facts()).unwrap();
        assert!(first.ends_with("\nops\nend\n"), "{first}");
        r.git(&["merge", "--abort"]);

        r.rename_foo();
        if let Some(text) = damaged {
            std::fs::write(r.facts(), text).unwrap();
        }
        r.git(&["merge", "-q", "--no-edit", "theirs"]);
        let app = r.read("src/app.ts");
        assert!(app.contains("bar(2)") && !app.contains("foo"), "{app}");
        let second = std::fs::read_to_string(r.facts()).unwrap();
        assert!(second.contains("\nours\tYonk-Refactor: "), "{second}");
    }
}

/// `--dry-run` writes nothing, also where a real driver run would.
#[test]
fn a_dry_run_saves_no_facts() {
    let r = Repo::new("facts-dry", &[("src/app.ts", APP)]);
    r.git(&["checkout", "-q", "-b", "theirs"]);
    let theirs = format!("{APP}{NEW_CALLER}");
    r.commit(&[("src/app.ts", &theirs)], "theirs");
    let head = format!("GITHEAD_{}", r.git(&["rev-parse", "HEAD"]));
    r.git(&["checkout", "-q", "main"]);
    let ours = APP.replace("foo(1)", "foo(3)");
    r.commit(&[("src/app.ts", &ours)], "ours");

    let tmp = TempDir::new("facts-dry-versions");
    let paths = [("base", APP), ("ours", &ours), ("theirs", &theirs)].map(|(name, text)| {
        let p = tmp.join(name);
        std::fs::write(&p, text).unwrap();
        p.to_str().unwrap().to_owned()
    });
    let [b, o, t] = &paths;
    r.write(".git/index.lock", "");
    let env = [(head.as_str(), Path::new("theirs"))];
    let yonk = env!("CARGO_BIN_EXE_yonk");
    r.ok(yonk, &["merge", "--dry-run", b, o, t, "src/app.ts"], &env);
    assert!(!r.facts().exists());
    // The same call without `--dry-run` does save them.
    r.ok(yonk, &["merge", b, o, t, "src/app.ts"], &env);
    assert!(r.facts().is_file());
}
