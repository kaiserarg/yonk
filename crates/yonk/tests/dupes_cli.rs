//! `yonk dupes`: run the built binary against repos whose branches and
//! worktrees add the same helper under different names. Local git only.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BASE: &str = "export function foo() {\n  return 1;\n}\n";

/// A chunking helper, about ten lines.
const CHUNK: &str = r#"export function chunk(items: number[], size: number): number[][] {
  const out: number[][] = [];
  if (size <= 0) {
    throw new Error("size must be positive");
  }
  for (let i = 0; i < items.length; i += size) {
    out.push(items.slice(i, i + size));
  }
  return out;
}
"#;

/// The same helper, alpha-renamed and reformatted.
const BATCHES: &str = r#"// Split a list into batches.
export function batches(values: number[], n: number): number[][] {
    const result: number[][] = [];
    if (n <= 0) {
        throw new Error('n must be positive');
    }
    for (let start = 0; start < values.length; start += n) {
        result.push(values.slice(start, start + n));
    }
    return result;
}
"#;

/// Unrelated code of a similar size.
const SUM: &str = r#"export function total(rows: { price: number; qty: number }[]): number {
  let acc = 0;
  for (const row of rows) {
    if (row.qty > 0) {
      acc += row.price * row.qty;
    }
  }
  return Math.round(acc * 100) / 100;
}
"#;

/// A temp dir holding the main repo (`main/`) and its worktrees.
struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-dupes-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("main")).unwrap();
        let f = Fixture(dir);
        f.git("main", &["init", "-q", "-b", "main"]);
        f.write("main", "src/a.ts", BASE);
        f.write("main", "src/total.ts", SUM);
        f.commit("main", "base");
        f
    }

    fn root(&self) -> &Path {
        &self.0
    }

    fn dir(&self, wt: &str) -> PathBuf {
        self.0.join(wt)
    }

    fn git(&self, wt: &str, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(self.dir(wt))
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .expect("git is installed");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn write(&self, wt: &str, rel: &str, text: &str) {
        let p = self.dir(wt).join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn commit(&self, wt: &str, msg: &str) {
        self.git(wt, &["add", "-A"]);
        self.git(wt, &["commit", "-q", "-m", msg]);
    }

    /// Commit `files` on a new local branch `agent/<name>` (not checked out
    /// anywhere afterwards).
    fn branch(&self, name: &str, files: &[(&str, &str)]) {
        let b = format!("agent/{name}");
        self.git("main", &["checkout", "-q", "-b", &b]);
        for (path, text) in files {
            self.write("main", path, text);
        }
        self.commit("main", &format!("{name} work"));
        self.git("main", &["checkout", "-q", "main"]);
    }

    /// `git worktree add ../<name> -b agent/<name>` from main.
    fn worktree(&self, name: &str) {
        let path = self.dir(name);
        self.git(
            "main",
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                &format!("agent/{name}"),
                path.to_str().unwrap(),
            ],
        );
    }

    fn yonk_stdin(&self, wt: &str, args: &[&str], stdin: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .current_dir(self.dir(wt))
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_CEILING_DIRECTORIES", self.root())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run yonk");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        child.wait_with_output().expect("run yonk")
    }

    fn yonk(&self, wt: &str, args: &[&str]) -> Output {
        self.yonk_stdin(wt, args, "")
    }

    fn json(&self, wt: &str, args: &[&str]) -> (i32, serde_json::Value) {
        let mut all = vec!["dupes", "--json"];
        all.extend_from_slice(args);
        let o = self.yonk(wt, &all);
        (code(&o), parse(&o))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn code(o: &Output) -> i32 {
    o.status.code().expect("yonk exited normally")
}

fn parse(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
        panic!(
            "dupes JSON: {e}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    })
}

/// (origin, branch, path, name) of each member of each group.
fn groups(v: &serde_json::Value) -> Vec<Vec<(String, String, String, String)>> {
    v["groups"]
        .as_array()
        .expect("groups array")
        .iter()
        .map(|g| {
            g["members"]
                .as_array()
                .expect("members array")
                .iter()
                .map(|m| {
                    let s = |k: &str| m[k].as_str().unwrap_or_default().to_string();
                    (s("origin"), s("branch"), s("path"), s("name"))
                })
                .collect()
        })
        .collect()
}

fn t(origin: &str, branch: &str, path: &str, name: &str) -> (String, String, String, String) {
    (origin.into(), branch.into(), path.into(), name.into())
}

#[test]
fn dupes_finds_helper_added_on_two_branches() {
    let f = Fixture::new("two-branches");
    f.branch("a", &[("src/util/chunk.ts", CHUNK)]);
    f.branch(
        "b",
        &[
            ("src/lib/batch.ts", BATCHES),
            // Unrelated new code on b: not a duplicate of anything.
            (
                "src/lib/other.ts",
                &SUM.replace("total", "sumRows")
                    .replace("100", "1000")
                    .replace(
                        "acc += row.price * row.qty;",
                        "acc -= row.qty;\n      acc += row.price;",
                    ),
            ),
        ],
    );
    let (c, v) = f.json("main", &["--no-cache"]);
    assert_eq!(c, 0, "{v}");
    assert_eq!(
        groups(&v),
        vec![vec![
            t("branch", "agent/a", "src/util/chunk.ts", "chunk"),
            t("branch", "agent/b", "src/lib/batch.ts", "batches"),
        ]],
        "{v}"
    );
    assert_eq!(v["groups"][0]["cross_source"], true);
    assert_eq!(v["checked"]["branches"], 2);
    assert_eq!(v["checked"]["worktrees"], 1);

    // Text output: a header and one line per member.
    let o = f.yonk("main", &["dupes", "--no-cache"]);
    assert_eq!(code(&o), 0);
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.starts_with("1 group(s) of duplicate functions, 1 across"),
        "{out}"
    );
    assert!(
        out.contains("src/util/chunk.ts::chunk  L1-10  (branch agent/a)"),
        "{out}"
    );
    assert!(
        out.contains("src/lib/batch.ts::batches  L1-11  (branch agent/b)"),
        "{out}"
    );

    // Without branches nothing is found; a path filter keeps or drops it.
    let (_, v) = f.json("main", &["--no-cache", "--no-branches"]);
    assert_eq!(groups(&v).len(), 0, "{v}");
    let (_, v) = f.json("main", &["--no-cache", "src/lib"]);
    assert_eq!(groups(&v).len(), 1, "{v}");
    let (_, v) = f.json("main", &["--no-cache", "src/a.ts"]);
    assert_eq!(groups(&v).len(), 0, "{v}");
    // A high --min-tokens ignores the helper.
    let (_, v) = f.json("main", &["--no-cache", "--min-tokens", "1000"]);
    assert_eq!(groups(&v).len(), 0, "{v}");
}

#[test]
fn dupes_json_shape() {
    let f = Fixture::new("shape");
    f.write("main", "src/chunk.ts", CHUNK);
    f.commit("main", "chunk");
    f.worktree("w");
    // Uncommitted copy in another worktree.
    f.write("w", "src/batch.ts", BATCHES);
    let (c, v) = f.json("main", &["--no-cache"]);
    assert_eq!(c, 0, "{v}");
    assert_eq!(v["version"], 1);
    assert_eq!(v["threshold"], 0.8);
    assert_eq!(v["min_tokens"], 40);
    let checked = v["checked"].as_object().unwrap();
    let keys: Vec<&str> = checked.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        ["worktrees", "branches", "files", "functions", "excluded"]
    );
    assert_eq!(v["checked"]["worktrees"], 2);
    assert!(v["warnings"].as_array().unwrap().is_empty());
    let g = &v["groups"][0];
    assert_eq!(g["cross_source"], true);
    let m = g["members"].as_array().unwrap();
    assert_eq!(m.len(), 2, "{v}");
    let keys: Vec<&str> = m[0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "origin",
            "branch",
            "worktree",
            "path",
            "name",
            "kind",
            "start_line",
            "end_line",
            "similarity"
        ]
    );
    assert_eq!(m[0]["origin"], "here");
    assert_eq!(m[0]["branch"], "main");
    assert_eq!(m[0]["kind"], "function");
    assert_eq!(m[0]["similarity"], 1.0);
    assert_eq!(m[1]["origin"], "worktree");
    assert_eq!(m[1]["branch"], "agent/w");
    assert!(m[1]["worktree"].as_str().unwrap().ends_with("/w"));
    assert_eq!(
        (m[1]["start_line"].as_u64(), m[1]["end_line"].as_u64()),
        (Some(1), Some(11))
    );
    assert!(m[1]["similarity"].as_f64().unwrap() >= 0.8);

    // Duplicates entirely within this worktree only show with --all.
    f.write("main", "src/copy.ts", &CHUNK.replace("chunk", "chunk2"));
    let (_, v) = f.json("main", &["--no-cache", "--no-branches"]);
    assert_eq!(groups(&v).len(), 0, "{v}");
    let (_, v) = f.json("main", &["--no-cache", "--no-branches", "--all"]);
    assert_eq!(
        groups(&v),
        vec![vec![
            t("here", "main", "src/chunk.ts", "chunk"),
            t("here", "main", "src/copy.ts", "chunk2"),
        ]]
    );
    assert_eq!(v["groups"][0]["cross_source"], false);
}

#[test]
fn dupes_cache_reuses_unchanged_blobs() {
    let f = Fixture::new("cache");
    f.write("main", "src/chunk.ts", CHUNK);
    f.commit("main", "chunk");
    f.branch("b", &[("src/batch.ts", BATCHES)]);
    let cache = f.dir("main").join(".git/yonk/dupes-cache.v1");

    let (_, cold) = f.json("main", &[]);
    assert!(cache.is_file(), "cache written");
    assert_eq!(groups(&cold).len(), 1, "{cold}");
    let written = std::fs::metadata(&cache).unwrap().modified().unwrap();

    // Warm run: same answer, and nothing new to write.
    let (_, warm) = f.json("main", &[]);
    assert_eq!(warm, cold);
    assert_eq!(
        std::fs::metadata(&cache).unwrap().modified().unwrap(),
        written
    );

    // An edit on disk is read fresh, not from the cached blob.
    f.write("main", "src/chunk.ts", SUM);
    let (_, v) = f.json("main", &[]);
    assert_eq!(groups(&v).len(), 0, "{v}");
    f.write("main", "src/chunk.ts", CHUNK);

    // A corrupt cache is ignored and rewritten.
    std::fs::write(&cache, b"YONKDUPC garbage").unwrap();
    let (c, v) = f.json("main", &[]);
    assert_eq!(c, 0);
    assert_eq!(v, cold);
    assert!(std::fs::read(&cache).unwrap().len() > 20);

    // --no-cache neither reads nor writes it.
    std::fs::remove_file(&cache).unwrap();
    let (_, v) = f.json("main", &["--no-cache"]);
    assert_eq!(v, cold);
    assert!(!cache.exists());
}

#[test]
fn dupes_check_exits_2_on_cross_branch_duplicate() {
    let f = Fixture::new("check");
    f.worktree("x");
    f.write("x", "src/chunk.ts", CHUNK);
    f.commit("x", "chunk");
    f.branch("y", &[("src/batch.ts", BATCHES)]);

    // From x: its own helper duplicates branch y's.
    let o = f.yonk("x", &["dupes", "--check", "--no-cache"]);
    assert_eq!(code(&o), 2, "{}", String::from_utf8_lossy(&o.stdout));
    // Without --check: exit 0 even with duplicates.
    assert_eq!(code(&f.yonk("x", &["dupes", "--no-cache"])), 0);
    // From main the group is x vs y: nothing of main's, so --check passes.
    let o = f.yonk("main", &["dupes", "--check", "--no-cache"]);
    assert_eq!(code(&o), 0, "{}", String::from_utf8_lossy(&o.stdout));
    // Only this worktree: nothing to compare against.
    let o = f.yonk("x", &["dupes", "--check", "--no-branches", "--no-cache"]);
    assert_eq!(code(&o), 0);
    // Errors exit 1, not 2.
    let o = f.yonk("x", &["dupes", "--check", "--threshold", "7"]);
    assert_ne!(code(&o), 0);
    assert_ne!(code(&o), 2);
}

#[test]
fn dupes_similar_to_lists_match() {
    let f = Fixture::new("similar");
    f.write("main", "src/chunk.ts", CHUNK);
    f.commit("main", "chunk");
    f.branch("b", &[("src/batch.ts", BATCHES)]);

    let (c, v) = f.json("main", &["--similar-to", "src/chunk.ts::chunk"]);
    assert_eq!(c, 0, "{v}");
    assert_eq!(v["target"]["name"], "chunk");
    assert_eq!(v["target"]["start_line"], 1);
    let m = v["matches"].as_array().unwrap();
    assert_eq!(m.len(), 1, "{v}");
    assert_eq!(m[0]["branch"], "agent/b");
    assert_eq!(m[0]["name"], "batches");
    assert!(m[0]["similarity"].as_f64().unwrap() >= 0.8);

    let o = f.yonk("main", &["dupes", "--similar-to", "src/chunk.ts::chunk"]);
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.starts_with("src/chunk.ts::chunk  L1-10: 1 similar function(s)"),
        "{out}"
    );
    assert!(
        out.contains("src/batch.ts::batches  L1-11  (branch agent/b)"),
        "{out}"
    );

    // --check: exit 2 when anything matches.
    let o = f.yonk(
        "main",
        &["dupes", "--check", "--similar-to", "src/total.ts::total"],
    );
    assert_eq!(code(&o), 0, "{}", String::from_utf8_lossy(&o.stdout));
    let o = f.yonk(
        "main",
        &["dupes", "--check", "--similar-to", "src/chunk.ts::chunk"],
    );
    assert_eq!(code(&o), 2);

    // Unknown function: an error.
    let o = f.yonk("main", &["dupes", "--similar-to", "src/chunk.ts::nope"]);
    assert_eq!(code(&o), 1);
    assert!(String::from_utf8_lossy(&o.stderr).contains("nope"));

    // --code on stdin: both copies match the snippet.
    let snippet = CHUNK.replace("chunk", "split").replace("items", "xs");
    let o = f.yonk_stdin(
        "main",
        &["dupes", "--json", "--code", "-", "--lang", "ts"],
        &snippet,
    );
    assert_eq!(code(&o), 0);
    let v = parse(&o);
    let fns = v["functions"].as_array().unwrap();
    assert_eq!(fns.len(), 1, "{v}");
    assert_eq!(fns[0]["name"], "split");
    let names: Vec<&str> = fns[0]["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 2, "{v}");
    assert!(
        names.contains(&"chunk") && names.contains(&"batches"),
        "{v}"
    );
    // Stdin without --lang is an error.
    let o = f.yonk_stdin("main", &["dupes", "--code", "-"], &snippet);
    assert_eq!(code(&o), 1);
}

#[test]
fn dupes_skips_fixtures_and_vendored_code_by_default() {
    let f = Fixture::new("exclude");
    // A copy of the helper in fixtures and vendored code on main...
    f.write("main", "tests/fixtures/merge/chunk.ts", CHUNK);
    f.write("main", "vendor/lib/chunk.ts", CHUNK);
    f.write("main", "gen/chunk.ts", CHUNK);
    f.commit("main", "fixtures");
    // ...and the same helper on a branch.
    f.branch("y", &[("src/batch.ts", BATCHES)]);

    // gen/ is not excluded by default: one group with gen + y's copy.
    let (c, v) = f.json("main", &["--no-cache"]);
    assert_eq!(c, 0);
    let got = groups(&v);
    assert_eq!(
        got,
        vec![vec![
            t("here", "main", "gen/chunk.ts", "chunk"),
            t("branch", "agent/y", "src/batch.ts", "batches"),
        ]],
        "{v:#}"
    );
    assert_eq!(v["checked"]["excluded"], 2, "{v:#}");

    // --exclude adds a pattern.
    let (_, v) = f.json("main", &["--no-cache", "--exclude", "gen/"]);
    assert!(groups(&v).is_empty(), "{v:#}");
    assert_eq!(v["checked"]["excluded"], 3);

    // .yonkignore adds patterns and can re-include a default.
    f.write("main", ".yonkignore", "# generated\n/gen/\n!vendor/\n");
    let (_, v) = f.json("main", &["--no-cache"]);
    let paths: Vec<String> = groups(&v).concat().into_iter().map(|m| m.2).collect();
    assert_eq!(paths, vec!["vendor/lib/chunk.ts", "src/batch.ts"], "{v:#}");

    // --no-default-excludes reports the fixture too.
    std::fs::remove_file(f.dir("main").join(".yonkignore")).unwrap();
    let (_, v) = f.json("main", &["--no-cache", "--no-default-excludes"]);
    let got = groups(&v);
    assert_eq!(got.len(), 1, "{v:#}");
    assert_eq!(got[0].len(), 4, "{v:#}");
    assert_eq!(v["checked"]["excluded"], 0);

    // Excluded paths on another branch are skipped as well.
    f.branch("z", &[("third_party/x/batch2.ts", BATCHES)]);
    let (_, v) = f.json("main", &["--no-cache", "--exclude", "gen/"]);
    assert!(groups(&v).is_empty(), "{v:#}");
}

#[test]
fn dupes_ignores_functions_moved_to_another_file() {
    let f = Fixture::new("moved-here");
    f.write("main", "src/lib.ts", &format!("{BASE}\n{CHUNK}"));
    f.write(
        "main",
        "src/old.ts",
        CHUNK.replace("chunk", "split").as_str(),
    );
    f.commit("main", "lib");
    // Branch m moves chunk out of lib.ts into util.ts (lib.ts keeps foo).
    f.branch("m", &[("src/lib.ts", BASE), ("src/util.ts", CHUNK)]);
    // Worktree w renames old.ts to new.ts (a delete and an add to the scan).
    f.worktree("w");
    f.git("w", &["mv", "src/old.ts", "src/new.ts"]);
    f.commit("w", "rename");

    // main still has both originals: neither move is a duplicate. (Only
    // `split` and `chunk` themselves, within main, are; --all would say so.)
    let (c, v) = f.json("main", &["--no-cache", "--check"]);
    assert_eq!(c, 0, "{v}");
    assert_eq!(groups(&v), Vec::<Vec<_>>::new(), "{v}");
    let (_, v) = f.json("main", &["--no-cache", "--similar-to", "src/lib.ts::chunk"]);
    let names: Vec<String> = v["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            format!(
                "{}::{}",
                m["path"].as_str().unwrap(),
                m["name"].as_str().unwrap()
            )
        })
        .collect();
    // The original `split` here is a real duplicate; the moves are not.
    assert_eq!(names, vec!["src/old.ts::split".to_string()], "{v}");

    // A real copy on another branch is still reported, moved helper or not
    // (main added nothing since its base, so --check itself passes).
    f.branch("c", &[("src/batch.ts", BATCHES)]);
    let (c, v) = f.json("main", &["--no-cache", "--check"]);
    assert_eq!(c, 0, "{v}");
    let g = groups(&v);
    assert_eq!(g.len(), 1, "{v}");
    assert!(
        g[0].contains(&t("branch", "agent/c", "src/batch.ts", "batches")),
        "{v}"
    );
}

#[test]
fn dupes_still_reports_a_copy_that_keeps_the_original() {
    let f = Fixture::new("copied");
    f.write("main", "src/lib.ts", &format!("{BASE}\n{CHUNK}"));
    f.commit("main", "lib");
    // Copied to util.ts, original kept in lib.ts: a duplicate.
    f.branch("k", &[("src/util.ts", CHUNK)]);
    let (_, v) = f.json("main", &["--no-cache"]);
    assert_eq!(
        groups(&v),
        vec![vec![
            t("here", "main", "src/lib.ts", "chunk"),
            t("branch", "agent/k", "src/util.ts", "chunk"),
        ]],
        "{v}"
    );
}

/// `--check` exit code and output from worktree `wt`.
fn check(f: &Fixture, wt: &str) -> (i32, String) {
    let o = f.yonk(wt, &["dupes", "--check", "--json", "--no-cache"]);
    let out = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    (code(&o), out)
}

#[test]
fn dupes_check_ignores_old_main_functions_another_branch_copied() {
    // main already has chunk; branch y copies it. Worktree x changed nothing:
    // the group is "old main function here + y's copy", y's drift, not x's.
    let f = Fixture::new("check-base-old");
    f.write("main", "src/chunk.ts", CHUNK);
    f.commit("main", "chunk on main");
    f.worktree("x");
    f.branch("y", &[("src/batch.ts", BATCHES)]);
    let (c, out) = check(&f, "x");
    assert_eq!(c, 0, "{out}");
    // The report still lists the group; only the exit code changes.
    let (_, v) = f.json("x", &[]);
    let g = groups(&v);
    assert_eq!(g.len(), 1, "{v}");
    assert!(g[0].contains(&t("here", "agent/x", "src/chunk.ts", "chunk")));
    // Same from the main worktree.
    assert_eq!(check(&f, "main").0, 0);
}

#[test]
fn dupes_check_flags_functions_this_branch_added_or_changed() {
    let f = Fixture::new("check-base-new");
    f.worktree("x");
    f.branch("y", &[("src/batch.ts", BATCHES)]);

    // Untracked new file in x duplicating y's: added, flagged.
    f.write("x", "src/chunk.ts", CHUNK);
    let (c, out) = check(&f, "x");
    assert_eq!(c, 2, "{out}");
    // Committed: still flagged.
    f.commit("x", "chunk");
    assert_eq!(check(&f, "x").0, 2);

    // x edits an existing main function so it now duplicates y's: flagged.
    let g = Fixture::new("check-base-edit");
    g.write(
        "main",
        "src/chunk.ts",
        SUM.replace("total", "chunk").as_str(),
    );
    g.commit("main", "placeholder chunk");
    g.worktree("x");
    g.branch("y", &[("src/batch.ts", BATCHES)]);
    assert_eq!(check(&g, "x").0, 0);
    g.write("x", "src/chunk.ts", CHUNK);
    let (c, out) = check(&g, "x");
    assert_eq!(c, 2, "{out}");
}

#[test]
fn dupes_check_ignores_functions_this_branch_only_moved() {
    let f = Fixture::new("check-base-move");
    f.write("main", "src/chunk.ts", CHUNK);
    f.commit("main", "chunk on main");
    f.worktree("x");
    f.branch("y", &[("src/batch.ts", BATCHES)]);
    // x moves chunk to another file unchanged: not new code.
    f.git("x", &["mv", "src/chunk.ts", "src/util.ts"]);
    f.commit("x", "move");
    let (c, out) = check(&f, "x");
    assert_eq!(c, 0, "{out}");
}

#[test]
fn dupes_check_without_a_base_ref_counts_every_function() {
    let f = Fixture::new("check-base-none");
    f.git("main", &["branch", "-m", "trunk"]);
    f.write("main", "src/chunk.ts", CHUNK);
    f.commit("main", "chunk on trunk");
    f.worktree("x");
    // `Fixture::branch` returns to `main`; stay on trunk instead.
    f.git("main", &["checkout", "-q", "-b", "agent/y"]);
    f.write("main", "src/batch.ts", BATCHES);
    f.commit("main", "y work");
    f.git("main", &["checkout", "-q", "trunk"]);
    // No origin/main, main or master: the old, stricter rule, with a warning.
    let (c, out) = check(&f, "x");
    assert_eq!(c, 2, "{out}");
    assert!(out.contains("no base ref found"), "{out}");
}

/// `--check --base <ref>` exit code and output from worktree `wt`.
fn check_base(f: &Fixture, wt: &str, base: &str) -> (i32, String) {
    let o = f.yonk(
        wt,
        &["dupes", "--check", "--json", "--no-cache", "--base", base],
    );
    let out = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    (code(&o), out)
}

/// A repo whose main line is `trunk` (no origin/main, main or master): chunk
/// is on trunk, worktree `x` is branched from it, branch `agent/y` copies
/// chunk as batch.
fn trunk_fixture(name: &str) -> Fixture {
    let f = Fixture::new(name);
    f.git("main", &["branch", "-m", "trunk"]);
    f.write("main", "src/chunk.ts", CHUNK);
    f.commit("main", "chunk on trunk");
    f.worktree("x");
    f.git("main", &["checkout", "-q", "-b", "agent/y"]);
    f.write("main", "src/batch.ts", BATCHES);
    f.commit("main", "y work");
    f.git("main", &["checkout", "-q", "trunk"]);
    f
}

#[test]
fn dupes_check_base_names_the_main_line() {
    let f = trunk_fixture("check-base-flag");
    // With --base trunk: chunk is an old trunk function y copied, y's drift.
    let (c, out) = check_base(&f, "x", "trunk");
    assert_eq!(c, 0, "{out}");
    assert!(!out.contains("no base ref found"), "{out}");
    // A full-ref spelling works too.
    assert_eq!(check_base(&f, "x", "refs/heads/trunk").0, 0);

    // x changes chunk so it still duplicates y's copy: x's own drift, flagged.
    f.write(
        "x",
        "src/chunk.ts",
        &CHUNK.replace("out.push", "out.unshift"),
    );
    let (c, out) = check_base(&f, "x", "trunk");
    assert_eq!(c, 2, "{out}");
}

#[test]
fn dupes_check_base_errors_exit_1() {
    let f = trunk_fixture("check-base-bad");
    // An unknown ref is an error (exit 1), never a silent pass or the
    // fallback rule.
    let (c, out) = check_base(&f, "x", "nope");
    assert_eq!(c, 1, "{out}");
    assert!(out.contains("unknown ref"), "{out}");
    // Even when nothing would reach the --check rule (no other sources).
    let o = f.yonk(
        "x",
        &[
            "dupes",
            "--check",
            "--no-branches",
            "--no-cache",
            "--base",
            "nope",
        ],
    );
    assert_eq!(code(&o), 1, "{}", String::from_utf8_lossy(&o.stderr));
    // --base without --check is a usage error, exit 1 (2 is --check's).
    let o = f.yonk("x", &["dupes", "--base", "trunk", "--no-cache"]);
    assert_eq!(code(&o), 1, "{}", String::from_utf8_lossy(&o.stderr));
    // Without --base the default refs are missing: the warning suggests it.
    let (c, out) = check(&f, "x");
    assert_eq!(c, 2, "{out}");
    assert!(out.contains("pass --base <ref>"), "{out}");
}

#[test]
fn dupes_ignores_functions_moved_to_another_file_on_a_branch() {
    let f = Fixture::new("moved");
    f.write("main", "src/chunk.ts", &format!("{CHUNK}\n{BASE}"));
    f.commit("main", "chunk on main");
    f.worktree("x");

    // Branch y moves chunk to another file; main still has the original.
    f.git("main", &["checkout", "-q", "-b", "agent/y"]);
    f.write("main", "src/chunk.ts", BASE);
    f.write("main", "src/lib/split.ts", CHUNK);
    f.commit("main", "move chunk");
    f.git("main", &["checkout", "-q", "main"]);
    // Branch z moves the whole file.
    f.git("main", &["checkout", "-q", "-b", "agent/z"]);
    f.git("main", &["mv", "src/chunk.ts", "src/chunks.ts"]);
    f.commit("main", "rename file");
    f.git("main", &["checkout", "-q", "main"]);
    // Worktree x moves it without committing.
    f.write("x", "src/chunk.ts", BASE);
    f.write("x", "src/moved.ts", CHUNK);

    let (c, v) = f.json("main", &["--check", "--no-cache"]);
    assert!(groups(&v).is_empty(), "{v:#}");
    assert_eq!(c, 0);

    // A copy to another file while the original stays is still reported.
    f.branch("w", &[("src/copy.ts", &CHUNK.replace("chunk", "pieces"))]);
    let (_, v) = f.json("main", &["--no-cache"]);
    assert_eq!(
        groups(&v),
        vec![vec![
            t("here", "main", "src/chunk.ts", "chunk"),
            t("branch", "agent/w", "src/copy.ts", "pieces"),
        ]],
        "{v:#}"
    );
}

#[test]
fn dupes_ignores_functions_moved_and_lightly_edited_on_a_branch() {
    let f = Fixture::new("moved-edited");
    f.write("main", "src/chunk.ts", &format!("{CHUNK}\n{BASE}"));
    f.commit("main", "chunk on main");
    f.worktree("x");

    // Branch y moves chunk to another file and edits it a little on the
    // way; main still has the original. A move, not a duplicate.
    let edited = CHUNK.replace(
        "    out.push(items.slice(i, i + size));\n",
        "    out.push(items.slice(i, i + size));\n    count += 1;\n",
    );
    assert_ne!(edited, CHUNK);
    f.git("main", &["checkout", "-q", "-b", "agent/y"]);
    f.write("main", "src/chunk.ts", BASE);
    f.write("main", "src/lib/split.ts", &edited);
    f.commit("main", "move chunk, with a tweak");
    f.git("main", &["checkout", "-q", "main"]);
    // Worktree x does the same without committing.
    f.write("x", "src/chunk.ts", BASE);
    f.write("x", "src/moved.ts", &edited);

    let (c, v) = f.json("main", &["--check", "--no-cache"]);
    assert!(groups(&v).is_empty(), "{v:#}");
    assert_eq!(c, 0);

    // Moved, tweaked and renamed: no name to match, still reported.
    f.branch(
        "w",
        &[
            ("src/chunk.ts", BASE),
            ("src/copy.ts", &edited.replace("chunk", "pieces")),
        ],
    );
    let (_, v) = f.json("main", &["--no-cache"]);
    assert_eq!(
        groups(&v),
        vec![vec![
            t("here", "main", "src/chunk.ts", "chunk"),
            t("branch", "agent/w", "src/copy.ts", "pieces"),
        ]],
        "{v:#}"
    );
}

/// The group of `v` that has a member named `name`.
fn group_with<'a>(v: &'a serde_json::Value, name: &str) -> &'a serde_json::Value {
    v["groups"]
        .as_array()
        .expect("groups array")
        .iter()
        .find(|g| {
            g["members"]
                .as_array()
                .is_some_and(|ms| ms.iter().any(|m| m["name"] == name))
        })
        .unwrap_or_else(|| panic!("no group with {name}: {v:#}"))
}

fn here_member(g: &serde_json::Value) -> &serde_json::Value {
    g["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["origin"] == "here")
        .unwrap_or_else(|| panic!("no member here: {g:#}"))
}

#[test]
fn dupes_check_json_marks_the_groups_that_fail() {
    // x adds chunk, a copy of y's batches: that group fails --check. y also
    // copies main's old `total` as `subtotal`: listed, but y's drift, so
    // that group passes.
    let f = Fixture::new("check-json-marks");
    f.worktree("x");
    f.branch(
        "y",
        &[
            ("src/batch.ts", BATCHES),
            ("src/sub.ts", &SUM.replace("total", "subtotal")),
        ],
    );
    f.write("x", "src/chunk.ts", CHUNK);
    let (c, out) = check(&f, "x");
    assert_eq!(c, 2, "{out}");
    let v: serde_json::Value = serde_json::from_str(&out[..=out.rfind('}').unwrap()])
        .unwrap_or_else(|e| panic!("{e}: {out}"));

    let failing = group_with(&v, "chunk");
    assert_eq!(failing["fails_check"], true, "{failing:#}");
    assert_eq!(here_member(failing)["added_here"], true, "{failing:#}");
    let passing = group_with(&v, "subtotal");
    assert_eq!(passing["fails_check"], false, "{passing:#}");
    assert_eq!(here_member(passing)["added_here"], false, "{passing:#}");
    // Only members here carry `added_here`.
    for g in v["groups"].as_array().unwrap() {
        for m in g["members"].as_array().unwrap() {
            assert_eq!(m["origin"] == "here", m.get("added_here").is_some(), "{m}");
        }
    }

    // Text output names the failing group.
    let o = f.yonk("x", &["dupes", "--check", "--no-cache"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert_eq!(text.matches("fails --check").count(), 1, "{text}");

    // Without --check, no marks.
    let (_, v) = f.json("x", &["--no-cache"]);
    for g in v["groups"].as_array().unwrap() {
        assert!(g.get("fails_check").is_none(), "{g}");
        for m in g["members"].as_array().unwrap() {
            assert!(m.get("added_here").is_none(), "{m}");
        }
    }
}

#[test]
fn dupes_check_json_marks_every_group_here_without_a_base_ref() {
    // No main line: every function here counts as added, so the group
    // spanning x and y fails and its member here is marked added.
    let f = trunk_fixture("check-json-nobase");
    let (c, out) = check(&f, "x");
    assert_eq!(c, 2, "{out}");
    let v: serde_json::Value = serde_json::from_str(&out[..=out.rfind('}').unwrap()])
        .unwrap_or_else(|e| panic!("{e}: {out}"));
    let g = group_with(&v, "chunk");
    assert_eq!(g["fails_check"], true, "{g:#}");
    assert_eq!(here_member(g)["added_here"], true, "{g:#}");
    // With --base trunk, chunk is old: the same group passes.
    let (c, out) = check_base(&f, "x", "trunk");
    assert_eq!(c, 0, "{out}");
    let v: serde_json::Value = serde_json::from_str(&out[..=out.rfind('}').unwrap()])
        .unwrap_or_else(|e| panic!("{e}: {out}"));
    let g = group_with(&v, "chunk");
    assert_eq!(g["fails_check"], false, "{g:#}");
    assert_eq!(here_member(g)["added_here"], false, "{g:#}");
}

/// `--similar-to` takes a method in any spelling of its name, and the method
/// is not similar to itself.
#[test]
fn dupes_similar_to_finds_a_quoted_method() {
    let f = Fixture::new("similar-quoted");
    let method = CHUNK.replacen("export function chunk", "'chunk'", 1);
    assert_ne!(method, CHUNK);
    f.write("main", "src/c.ts", &format!("class C {{\n{method}}}\n"));
    f.commit("main", "class");
    for name in ["C.chunk", "C.'chunk'", "C[\"chunk\"]"] {
        let (c, v) = f.json("main", &["--similar-to", &format!("src/c.ts::{name}")]);
        assert_eq!(c, 0, "{name}: {v}");
        assert_eq!(v["target"]["name"], "C.chunk");
        let m = v["matches"].as_array().unwrap();
        assert!(m.iter().all(|m| m["name"] != "C.chunk"), "{name}: {v}");
    }
}
