//! `yonk headsup`: run the built binary against a repo with two worktrees.
//! Agent A changes `charge`'s parameters; agent B's new code calls it.
//! Local git only, no network.

use std::path::PathBuf;
use std::process::{Command, Output};

const BILLING: &str = "export function charge(amount: number): number {\n  return amount;\n}\n\nexport function refund(amount: number): number {\n  return -amount;\n}\n";
const BILLING_A: &str = "export function charge(amount: number, currency: string): number {\n  return amount;\n}\n\nexport function refund(amount: number): number {\n  return -amount;\n}\n";
const CART_MAIN: &str = "export function total(): number {\n  return 0;\n}\n";
const CART_B: &str = "import { charge } from \"./billing\";\n\nexport function total(): number {\n  return 0;\n}\n\nexport function checkout(): number {\n  return charge(total());\n}\n";

/// A temp dir holding the main repo (`main/`) and its worktrees, removed on drop.
struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-headsup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("main")).unwrap();
        let f = Fixture(dir);
        f.git("main", &["init", "-q", "-b", "main"]);
        f.write("main", "src/billing.ts", BILLING);
        f.write("main", "src/cart.ts", CART_MAIN);
        f.commit("main", "base");
        f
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

    /// `git worktree add ../<name> -b agent/<name>`, with `yonk.agent` set to
    /// `<name>` in the worktree's own config.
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
        self.git(name, &["config", "extensions.worktreeConfig", "true"]);
        self.git(name, &["config", "--worktree", "yonk.agent", name]);
    }

    /// Two worktrees: A changed `charge`'s parameters (uncommitted), B added
    /// a caller of it (committed).
    fn two_agents(name: &str) -> Self {
        let f = Fixture::new(name);
        f.worktree("a");
        f.worktree("b");
        f.write("a", "src/billing.ts", BILLING_A);
        f.write("b", "src/cart.ts", CART_B);
        f.commit("b", "checkout");
        f
    }

    fn yonk(&self, wt: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .current_dir(self.dir(wt))
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("YONK_AGENT")
            .env_remove("YONK_AGENT_ID")
            .output()
            .expect("yonk runs")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn stdout(o: &Output) -> String {
    assert!(
        o.status.success(),
        "exit {:?}\nstdout: {}\nstderr: {}",
        o.status.code(),
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn json(o: &Output) -> serde_json::Value {
    let text = stdout(o);
    serde_json::from_str(text.trim()).unwrap_or_else(|e| panic!("not JSON ({e}): {text}"))
}

#[test]
fn scan_in_a_queues_a_note_that_b_reads_once() {
    let f = Fixture::two_agents("once");
    let out = stdout(&f.yonk("a", &["headsup", "scan"]));
    assert_eq!(out.trim(), "1 note for b", "{out}");
    // Scanning again queues nothing new.
    assert_eq!(stdout(&f.yonk("a", &["headsup", "scan"])), "");

    // --peek prints it and leaves it pending.
    let peek = stdout(&f.yonk("b", &["headsup", "--peek"]));
    assert!(peek.contains("agent/a changed"), "{peek}");
    assert!(peek.contains("currency"), "{peek}");
    assert!(
        peek.contains("you call it at src/cart.ts::checkout:8"),
        "{peek}"
    );
    assert_eq!(stdout(&f.yonk("b", &["headsup", "--peek"])), peek);
    // --dry-run behaves like --peek.
    assert_eq!(stdout(&f.yonk("b", &["--dry-run", "headsup"])), peek);

    // The real read prints it once, then nothing.
    assert_eq!(stdout(&f.yonk("b", &["headsup"])), peek);
    assert_eq!(stdout(&f.yonk("b", &["headsup"])), "");
    // A has nothing pending.
    assert_eq!(stdout(&f.yonk("a", &["headsup"])), "");
}

#[test]
fn json_output_is_valid() {
    let f = Fixture::two_agents("json");
    let scan = json(&f.yonk("a", &["headsup", "scan", "--json"]));
    assert_eq!(scan["schema"], "yonk/headsup-scan");
    assert_eq!(scan["sent"][0]["agent"], "b");
    assert_eq!(scan["sent"][0]["added"], 1);

    let doc = json(&f.yonk("b", &["headsup", "--peek", "--json"]));
    assert_eq!(doc["schema"], "yonk/headsup");
    assert_eq!(doc["agent"], "b");
    assert_eq!(doc["delivered"], false);
    let notes = doc["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0]["change"]["entity"], "src/billing.ts::charge");
    assert_eq!(notes[0]["target"]["entity"], "src/cart.ts::checkout");
    assert_eq!(notes[0]["from_branch"], "agent/a");

    let doc = json(&f.yonk("b", &["headsup", "--json"]));
    assert_eq!(doc["delivered"], true);
    assert_eq!(doc["notes"].as_array().unwrap().len(), 1);
    let doc = json(&f.yonk("b", &["headsup", "--json"]));
    assert_eq!(doc["notes"].as_array().unwrap().len(), 0);
    assert_eq!(doc["more"], 0);
}

#[test]
fn scan_paths_filter_the_changes() {
    let f = Fixture::two_agents("paths");
    assert_eq!(
        stdout(&f.yonk("a", &["headsup", "scan", "src/cart.ts"])),
        ""
    );
    assert_eq!(stdout(&f.yonk("b", &["headsup"])), "");
    let out = stdout(&f.yonk("a/src", &["headsup", "scan", "billing.ts"]));
    assert_eq!(out.trim(), "1 note for b");
}

#[test]
fn scan_dry_run_queues_nothing() {
    let f = Fixture::two_agents("dry");
    let out = stdout(&f.yonk("a", &["--dry-run", "headsup", "scan"]));
    assert_eq!(out.trim(), "would queue 1 note for b");
    assert_eq!(stdout(&f.yonk("b", &["headsup"])), "");
}

#[test]
fn budget_delivers_only_what_it_prints() {
    let f = Fixture::two_agents("budget");
    // A second change B uses: `refund`, called from a second function.
    let billing = BILLING_A.replace(
        "refund(amount: number)",
        "refund(amount: number, why: string)",
    );
    f.write("a", "src/billing.ts", &billing);
    let cart = format!("{CART_B}\nexport function undo(): number {{\n  return refund(1);\n}}\n")
        .replace("import { charge }", "import { charge, refund }");
    f.write("b", "src/cart.ts", &cart);
    f.commit("b", "undo");
    assert_eq!(
        stdout(&f.yonk("a", &["headsup", "scan"])).trim(),
        "2 notes for b"
    );
    let first = stdout(&f.yonk("b", &["headsup", "--budget", "70"]));
    assert_eq!(first.lines().count(), 2, "{first}");
    assert!(first.contains("1 more note pending"), "{first}");
    let second = stdout(&f.yonk("b", &["headsup", "--budget", "70"]));
    assert_eq!(second.lines().count(), 1, "{second}");
    assert_ne!(first.lines().next(), second.lines().next());
    assert_eq!(stdout(&f.yonk("b", &["headsup"])), "");
}

#[test]
fn impact_lists_the_worktree_that_calls_the_entity() {
    let f = Fixture::two_agents("impact");
    let out = stdout(&f.yonk("a", &["headsup", "--impact", "src/billing.ts::charge"]));
    assert_eq!(out.lines().count(), 1, "{out}");
    assert!(out.starts_with("agent/b (worktree "), "{out}");
    assert!(out.contains("agent b"), "{out}");
    assert!(out.contains("src/cart.ts::checkout:8"), "{out}");

    let doc = json(&f.yonk(
        "a",
        &["headsup", "--impact", "src/billing.ts::charge", "--json"],
    ));
    assert_eq!(doc["schema"], "yonk/headsup");
    let targets = doc["targets"].as_array().unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0]["branch"], "agent/b");
    assert_eq!(targets[0]["uses"][0]["entity"], "src/cart.ts::checkout");

    // Nobody calls `refund`.
    assert_eq!(
        stdout(&f.yonk("a", &["headsup", "--impact", "src/billing.ts::refund"])),
        ""
    );
}

#[test]
fn impact_ignores_a_local_function_of_the_same_name() {
    let f = Fixture::new("shadow");
    f.worktree("b");
    f.write(
        "b",
        "src/other.ts",
        "function charge(x: number): number {\n  return x;\n}\n\nexport function pay(): number {\n  return charge(2);\n}\n",
    );
    f.commit("b", "own charge");
    assert_eq!(
        stdout(&f.yonk("main", &["headsup", "--impact", "src/billing.ts::charge"])),
        ""
    );
}

#[test]
fn impact_sees_a_branch_without_a_worktree() {
    let f = Fixture::new("branch");
    f.git("main", &["checkout", "-q", "-b", "agent/c"]);
    f.write("main", "src/cart.ts", CART_B);
    f.commit("main", "checkout");
    f.git("main", &["checkout", "-q", "main"]);
    let out = stdout(&f.yonk("main", &["headsup", "--impact", "src/billing.ts::charge"]));
    assert!(
        out.starts_with("agent/c (branch, agent agent/c) uses it at src/cart.ts::checkout:8"),
        "{out}"
    );
}

#[test]
fn a_repo_without_other_worktrees_prints_nothing() {
    let f = Fixture::new("alone");
    f.write("main", "src/billing.ts", BILLING_A);
    for args in [
        &["headsup", "scan"][..],
        &["headsup"],
        &["headsup", "--peek"],
        &["headsup", "--impact", "src/billing.ts::charge"],
    ] {
        let o = f.yonk("main", args);
        assert_eq!(stdout(&o), "", "{args:?}");
    }
}

#[test]
fn impact_rejects_a_bad_target() {
    let f = Fixture::new("bad");
    for t in ["src/billing.ts", "notes.txt::x", "src/billing.ts::Cart.add"] {
        let o = f.yonk("main", &["headsup", "--impact", t]);
        assert_eq!(o.status.code(), Some(2), "{t}");
    }
}

#[test]
fn late_caller_gets_a_note_from_its_own_scan() {
    let f = Fixture::new("late");
    f.write("main", "text.py", "def slug(s):\n    return s.lower()\n");
    f.commit("main", "slug");
    f.worktree("a");
    f.worktree("b");
    f.write("a", "text.py", "def slugify(s):\n    return s.lower()\n");
    assert_eq!(stdout(&f.yonk("a", &["headsup", "scan"])), "");
    f.write(
        "b",
        "urls.py",
        "from text import slug\ndef post_url(s):\n    return slug(s)\n",
    );
    let scan = |path| json(&f.yonk("b", &["headsup", "scan", path, "--json"]));
    assert_eq!(scan("other.py")["incoming"], 0);
    assert_eq!(scan("urls.py")["incoming"], 1);
    assert_eq!(scan("urls.py")["incoming"], 0);
    assert_eq!(stdout(&f.yonk("a", &["headsup", "scan"])), "");
    let doc = json(&f.yonk("b", &["headsup", "--peek", "--json"]));
    let notes = doc["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0]["from_agent"], "a");
    assert_eq!(notes[0]["to_agent"], "b");
    let out = stdout(&f.yonk("b", &["headsup", "--agent", "b"]));
    assert!(
        out.contains("renamed def slug(s) -> def slugify(s)"),
        "{out}"
    );
}
