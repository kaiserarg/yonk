//! `yonk refactor`: run the built binary in temp git repos. Local git only.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

const LIB: &str = "export function foo(n: number): number {\n  return n + 1;\n}\n";
const APP: &str = "import { foo } from './lib';\n\nexport function main() {\n  return foo(1);\n}\n";

/// A temp repo, removed on drop.
struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-refactor-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main"]);
        r.write("src/lib.ts", LIB);
        r.write("src/app.ts", APP);
        r.git(&["add", "-A"]);
        r.git(&["commit", "-q", "-m", "base"]);
        r
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn git_out(&self, args: &[&str]) -> Output {
        Command::new("git")
            .args(args)
            .current_dir(self.path())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .expect("git is installed")
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.git_out(args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.path().join(rel)).unwrap()
    }

    /// Run yonk in `dir` (relative to the repo root).
    fn yonk_in(&self, dir: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .current_dir(self.path().join(dir))
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .unwrap()
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn rename_rewrites_callers_and_commits_the_trailer() {
    let r = Repo::new("rename");
    // From a subdirectory: FILE is relative to it.
    let o = r.yonk_in(
        "src",
        &["refactor", "rename", "lib.ts::foo", "bar", "--commit"],
    );
    assert_eq!(
        o.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        text(&o.stdout),
        text(&o.stderr)
    );
    assert_eq!(r.read("src/lib.ts"), LIB.replace("foo", "bar"));
    assert_eq!(r.read("src/app.ts"), APP.replace("foo", "bar"));
    let msg = r.git(&["log", "-1", "--format=%B"]);
    assert!(
        msg.starts_with("refactor: rename src/lib.ts::foo -> bar\n"),
        "{msg}"
    );
    assert!(
        msg.contains(
            r#"Yonk-Refactor: {"op":"rename","file":"src/lib.ts","symbol":"foo","to":"bar"}"#
        ),
        "{msg}"
    );
    let trailers = r.git(&[
        "log",
        "-1",
        "--format=%(trailers:key=Yonk-Refactor,valueonly)",
    ]);
    assert!(trailers.contains(r#""to":"bar""#), "{trailers}");
    // The commit holds both files and the tree is clean.
    assert_eq!(r.git(&["status", "--porcelain"]), "");
    let files = r.git(&["show", "--name-only", "--format=", "HEAD"]);
    assert!(
        files.contains("src/lib.ts") && files.contains("src/app.ts"),
        "{files}"
    );
}

#[test]
fn refused_refactor_writes_nothing_and_exits_1() {
    let r = Repo::new("refused");
    // No such function: refused whatever the scanners can do.
    let o = r.yonk_in(
        ".",
        &["refactor", "rename", "src/lib.ts::nope", "bar", "--json"],
    );
    assert_eq!(o.status.code(), Some(1), "stderr: {}", text(&o.stderr));
    let doc: Value = serde_json::from_slice(&o.stdout).expect("one JSON document");
    assert_eq!(doc["schema"], "yonk/refactor");
    assert_eq!(doc["ok"], false);
    assert_eq!(doc["op"]["file"], "src/lib.ts");
    assert!(
        doc["error"].as_str().unwrap().contains("src/lib.ts"),
        "{doc}"
    );
    assert!(text(&o.stderr).contains("yonk refactor:"));
    assert_eq!(r.read("src/lib.ts"), LIB);
    assert_eq!(r.read("src/app.ts"), APP);
}

#[test]
fn commit_is_refused_when_other_changes_are_staged() {
    let r = Repo::new("staged");
    r.write("notes.txt", "x\n");
    r.git(&["add", "notes.txt"]);
    let o = r.yonk_in(
        ".",
        &["refactor", "rename", "src/lib.ts::foo", "bar", "--commit"],
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(
        text(&o.stderr).contains("already staged"),
        "{}",
        text(&o.stderr)
    );
    assert_eq!(r.read("src/lib.ts"), LIB);
}

#[test]
fn usage_errors_exit_2() {
    let r = Repo::new("usage");
    for args in [
        &["refactor", "rename", "src/lib.ts::foo"][..],
        &["refactor", "rename", "src/lib.ts", "bar"],
        &["refactor", "signature", "src/lib.ts::foo"],
        &[
            "refactor",
            "signature",
            "src/lib.ts::foo",
            "--add",
            "0",
            "x",
        ],
        &["refactor", "--op-json", "{\"op\":\"nope\"}"],
        &["refactor", "rename", "../../x.ts::foo", "bar"],
    ] {
        let o = r.yonk_in("src", args);
        assert_eq!(o.status.code(), Some(2), "{args:?}: {}", text(&o.stderr));
    }
}

/// Install yonk as the repo's merge driver for every file.
fn use_driver(r: &Repo) {
    let driver = format!(
        "{} merge --marker-size %L %O %A %B %P",
        env!("CARGO_BIN_EXE_yonk")
    );
    r.git(&["config", "merge.yonk.driver", &driver]);
    r.write(".git/info/attributes", "* merge=yonk\n");
}

/// The headline: one branch renames `foo` with `yonk refactor --commit`,
/// the other adds a new caller of `foo` next to the old one. `git merge`
/// (through the driver) replays the rename onto the new caller: the merge
/// is clean and nothing calls `foo` any more.
#[test]
fn merge_replays_a_recorded_rename_onto_new_callers() {
    let r = Repo::new("replay");
    use_driver(&r);
    r.git(&["checkout", "-q", "-b", "rename"]);
    let out = r.yonk_in(
        ".",
        &["refactor", "rename", "src/lib.ts::foo", "bar", "--commit"],
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    r.git(&["checkout", "-q", "main"]);
    r.write(
        "src/app.ts",
        &format!("{APP}\nexport function extra() {{\n  return foo(2);\n}}\n"),
    );
    r.git(&["commit", "-q", "-am", "add a caller"]);
    let out = r.git_out(&["merge", "-q", "--no-edit", "rename"]);
    assert!(out.status.success(), "merge failed: {}", text(&out.stderr));
    let app = r.read("src/app.ts");
    assert!(app.contains("return bar(1);"), "{app}");
    assert!(app.contains("return bar(2);"), "{app}");
    assert!(!app.contains("foo"), "{app}");
    assert!(r.read("src/lib.ts").contains("function bar("));

    // With replay off, the same merge keeps the stale caller (today's
    // behaviour, which `yonk check` flags).
    let r2 = Repo::new("replay-off");
    use_driver(&r2);
    r2.git(&["checkout", "-q", "-b", "rename"]);
    let out = r2.yonk_in(
        ".",
        &["refactor", "rename", "src/lib.ts::foo", "bar", "--commit"],
    );
    assert!(out.status.success());
    r2.git(&["checkout", "-q", "main"]);
    r2.write(
        "src/app.ts",
        &format!("{APP}\nexport function extra() {{\n  return foo(2);\n}}\n"),
    );
    r2.git(&["commit", "-q", "-am", "add a caller"]);
    let out = Command::new("git")
        .args(["merge", "-q", "--no-edit", "rename"])
        .current_dir(r2.path())
        .env("YONK_REPLAY", "0")
        .env("GIT_AUTHOR_NAME", "T")
        .env("GIT_AUTHOR_EMAIL", "t@e")
        .env("GIT_COMMITTER_NAME", "T")
        .env("GIT_COMMITTER_EMAIL", "t@e")
        .output()
        .unwrap();
    let _ = out;
    assert!(r2.read("src/app.ts").contains("foo(2)"));
}

/// Bead yonk-skgm: the rename's trailer records the barrel it went through
/// (`"via"`), so a merge replays it onto a new caller that imports through
/// the barrel, not only onto direct importers of the defining file.
#[test]
fn merge_replays_a_rename_through_a_barrel() {
    const BARREL_APP: &str =
        "import { foo } from './src';\n\nexport function main() {\n  return foo(1);\n}\n";
    let r = Repo::new("replay-barrel");
    r.write("src/index.ts", "export { foo } from './lib';\n");
    r.write("app.ts", BARREL_APP);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-q", "-m", "barrel"]);
    use_driver(&r);
    r.git(&["checkout", "-q", "-b", "rename"]);
    let out = r.yonk_in(
        ".",
        &["refactor", "rename", "src/lib.ts::foo", "bar", "--commit"],
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    let trailers = r.git(&[
        "log",
        "-1",
        "--format=%(trailers:key=Yonk-Refactor,valueonly)",
    ]);
    assert!(trailers.contains(r#""via":["src/index.ts"]"#), "{trailers}");
    assert_eq!(r.read("app.ts"), BARREL_APP.replace("foo", "bar"));
    r.git(&["checkout", "-q", "main"]);
    r.write(
        "app.ts",
        &format!("{BARREL_APP}\nexport function extra() {{\n  return foo(2);\n}}\n"),
    );
    r.git(&["commit", "-q", "-am", "add a caller through the barrel"]);
    let out = r.git_out(&["merge", "-q", "--no-edit", "rename"]);
    assert!(out.status.success(), "merge failed: {}", text(&out.stderr));
    let app = r.read("app.ts");
    assert!(app.contains("return bar(1);"), "{app}");
    assert!(app.contains("return bar(2);"), "{app}");
    assert!(!app.contains("foo"), "{app}");
    assert_eq!(r.read("src/index.ts"), "export { bar } from './lib';\n");
}

/// `yonk refactor` reads the configs a `tsconfig.json` reaches through
/// `extends`, whatever their names (a tracked `configs/base.json`, a chain,
/// an untracked package config under `node_modules`), so a path alias they
/// declare is followed and the aliased importer is renamed too.
#[test]
fn extends_targets_with_any_name_are_followed() {
    // `@/*` is `src/*` at the repository root, `baseUrl` being relative to
    // the base that sets it.
    const ALIASES: &str = r#"{"compilerOptions": {"baseUrl": "..", "paths": {"@/*": ["src/*"]}}}"#;
    const DEEP_ALIASES: &str =
        r#"{"compilerOptions": {"baseUrl": "../..", "paths": {"@/*": ["src/*"]}}}"#;
    const USE: &str = "import { foo } from '@/lib';\n\nexport const x = foo(2);\n";
    // (name, tracked files, untracked files, whether `web/use.ts` follows)
    type Case = (
        &'static str,
        Vec<(&'static str, &'static str)>,
        Vec<(&'static str, &'static str)>,
        bool,
    );
    let cases: Vec<Case> = vec![
        (
            "tracked base with any name",
            vec![
                ("web/tsconfig.json", r#"{"extends": "./configs/base"}"#),
                ("web/configs/base.json", DEEP_ALIASES),
            ],
            vec![],
            true,
        ),
        (
            "chain of oddly named bases",
            vec![
                ("web/tsconfig.json", r#"{"extends": "./one.json"}"#),
                ("web/one.json", r#"{"extends": "./two.json"}"#),
                ("web/two.json", ALIASES),
            ],
            vec![],
            true,
        ),
        (
            "untracked package config under node_modules",
            vec![
                ("web/tsconfig.json", r#"{"extends": "@org/cfg/base.json"}"#),
                (".gitignore", "node_modules/\n"),
            ],
            vec![(
                "node_modules/@org/cfg/base.json",
                r#"{"compilerOptions": {"baseUrl": "../../../", "paths": {"@/*": ["src/*"]}}}"#,
            )],
            true,
        ),
        (
            "an extends loop is dropped, not followed forever",
            vec![
                ("web/tsconfig.json", r#"{"extends": "./one.json"}"#),
                ("web/one.json", r#"{"extends": "./two.json"}"#),
                (
                    "web/two.json",
                    r#"{"extends": "./one.json", "compilerOptions": {"baseUrl": "..", "paths": {"@/*": ["src/*"]}}}"#,
                ),
            ],
            vec![],
            false,
        ),
        (
            "a base nothing extends is not read",
            vec![
                ("web/tsconfig.json", "{}"),
                ("web/configs/base.json", DEEP_ALIASES),
            ],
            vec![],
            false,
        ),
    ];
    for (i, (name, tracked, untracked, follows)) in cases.into_iter().enumerate() {
        let r = Repo::new(&format!("extends-{i}"));
        r.write("web/use.ts", USE);
        for (p, t) in tracked.iter().chain(&untracked) {
            r.write(p, t);
        }
        r.git(&["add", "-A"]);
        r.git(&["commit", "-q", "-m", "configs"]);
        for (p, _) in &untracked {
            assert_eq!(r.git(&["ls-files", p]), "", "{name}: {p} is untracked");
        }
        let o = r.yonk_in(".", &["refactor", "rename", "src/lib.ts::foo", "bar"]);
        assert_eq!(
            o.status.code(),
            Some(0),
            "{name}\nstdout: {}\nstderr: {}",
            text(&o.stdout),
            text(&o.stderr)
        );
        assert_eq!(r.read("src/app.ts"), APP.replace("foo", "bar"), "{name}");
        let want = if follows {
            USE.replace("foo", "bar")
        } else {
            USE.to_string()
        };
        assert_eq!(r.read("web/use.ts"), want, "{name}");
    }
}

/// Bead yonk-ob79: the merge driver reads each side's manifests, so a
/// recorded rename is replayed onto a new caller that imports the function
/// through a tsconfig path alias.
#[test]
fn merge_replays_a_rename_through_a_tsconfig_alias() {
    const PAGE: &str =
        "import { foo } from '@/lib';\n\nexport function page() {\n  return foo(1);\n}\n";
    let r = Repo::new("replay-alias");
    r.write(
        "tsconfig.json",
        "{\n  // aliases\n  \"compilerOptions\": { \"baseUrl\": \".\", \"paths\": { \"@/*\": [\"src/*\"] } },\n}\n",
    );
    r.write("src/web/page.ts", PAGE);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-q", "-m", "alias"]);
    use_driver(&r);
    r.git(&["checkout", "-q", "-b", "rename"]);
    let out = r.yonk_in(
        ".",
        &["refactor", "rename", "src/lib.ts::foo", "bar", "--commit"],
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(r.read("src/web/page.ts"), PAGE.replace("foo", "bar"));
    r.git(&["checkout", "-q", "main"]);
    r.write(
        "src/web/page.ts",
        &format!("{PAGE}\nexport function extra() {{\n  return foo(2);\n}}\n"),
    );
    r.git(&["commit", "-q", "-am", "add a caller through the alias"]);
    let out = r.git_out(&["merge", "-q", "--no-edit", "rename"]);
    assert!(out.status.success(), "merge failed: {}", text(&out.stderr));
    let page = r.read("src/web/page.ts");
    assert!(page.contains("import { bar } from '@/lib';"), "{page}");
    assert!(page.contains("return bar(1);"), "{page}");
    assert!(page.contains("return bar(2);"), "{page}");
    assert!(!page.contains("foo"), "{page}");
}
