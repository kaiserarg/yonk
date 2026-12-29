//! Benchmark misses as permanent regression tests: never worse than git.
//!
//! Every `tests/fixtures/bench_regress_<repo>_<sha>[_<file>]/` directory is a
//! file from a real merge commit that the public benchmark (`yonk bench`,
//! docs/BENCHMARK.md) replayed, where Yonk did worse than git: it left a
//! conflict in a file git merged cleanly, or it merged cleanly where it must
//! conflict. Each holds `base`, `ours`, `theirs` and `expected` (git's own
//! merge result, from `git merge-tree`), all with the file's extension, and a
//! `README` whose first line names the source commit and whose
//! `expect: clean|conflict` line says what Yonk must do.
//!
//! The rule, checked against `git merge-file` on the same inputs at test time:
//! where git is clean (or the fixture says `expect: clean`, for files git's
//! histogram-diff merge took cleanly) Yonk must be clean too, with the same
//! lines as git's result up to order and blank lines; where the fixture says
//! `expect: conflict` (a false clean merge) Yonk must conflict.
//!
//! `expect: caught` records the other kind of added conflict: git merges
//! the file cleanly, but git's result is a real break (a name left unbound,
//! say) that Yonk's checks turn into a conflict on purpose. Git's line merge
//! must be clean there and `expected` is its clean result; Yonk must
//! conflict. The README says what breaks, so each added conflict the
//! benchmark reports is either fixed or documented as a caught break. Its
//! `caught: <name>` line names the binding git's merge breaks (the dropped
//! import, say), and some conflict hunk in Yonk's result must show that
//! name: a conflict for another reason, or one that hides the break, fails.
//!
//! Cases that another open bead still has to fix are listed, with that bead's
//! id, in `tests/fixtures/bench_regress_known.txt`. They are skipped by the
//! never-worse test, and the known-list test fails as soon as one of them
//! passes, so the list can only shrink.

#[path = "../src/test_support.rs"]
mod test_support;

#[path = "support/yonk_snapshot.rs"]
mod yonk_snapshot;
use yonk_snapshot::{enospc, YonkSnapshot};

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::Command;

/// The benchmark misses must stay a real regression suite, not a token one.
const MIN_FIXTURES: usize = 10;

fn fixtures_dir() -> PathBuf {
    test_support::manifest_dir().join("../../tests/fixtures")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Expect {
    Clean,
    Conflict,
    /// Git is clean, but its result is a real break Yonk conflicts on.
    Caught,
}

struct Fixture {
    name: String,
    dir: PathBuf,
    ext: String,
    expect: Expect,
    /// `caught: <name>`: the binding a caught break leaves unbound.
    caught: Option<String>,
}

impl Fixture {
    fn file(&self, stem: &str) -> PathBuf {
        self.dir.join(format!("{stem}.{}", self.ext))
    }
}

fn load_fixtures() -> Vec<Fixture> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(fixtures_dir()).expect("tests/fixtures exists") {
        let dir = entry.unwrap().path();
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        if !dir.is_dir() || !name.starts_with("bench_regress_") {
            continue;
        }
        let ext = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| {
                let f = e.unwrap().file_name().to_string_lossy().into_owned();
                f.strip_prefix("base.").map(str::to_owned)
            })
            .next()
            .unwrap_or_else(|| panic!("{name}: no base.<ext> file"));
        let readme = std::fs::read_to_string(dir.join("README"))
            .unwrap_or_else(|e| panic!("{name}: README: {e}"));
        let first = readme.lines().next().unwrap_or("");
        assert!(
            first.contains(" merge ") && first.contains("/commit/"),
            "{name}: README's first line must name the source merge commit, got {first:?}"
        );
        let expect = match readme
            .lines()
            .find_map(|l| l.strip_prefix("expect:"))
            .map(str::trim)
        {
            Some("clean") => Expect::Clean,
            Some("conflict") => Expect::Conflict,
            Some("caught") => Expect::Caught,
            other => panic!("{name}: README needs `expect: clean|conflict|caught`, got {other:?}"),
        };
        let caught = readme
            .lines()
            .find_map(|l| l.strip_prefix("caught:"))
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        assert!(
            (expect == Expect::Caught) == caught.is_some(),
            "{name}: a `caught: <name>` line goes with `expect: caught`, and only there"
        );
        let f = Fixture {
            name,
            dir,
            ext,
            expect,
            caught,
        };
        for stem in ["ours", "theirs", "expected"] {
            assert!(f.file(stem).is_file(), "{}: no {stem}.{}", f.name, f.ext);
        }
        out.push(f);
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// `tests/fixtures/bench_regress_known.txt`: case name -> bead id.
fn load_known() -> BTreeMap<String, String> {
    let path = fixtures_dir().join("bench_regress_known.txt");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    let mut known = BTreeMap::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(case), Some(bead)) = (parts.next(), parts.next()) else {
            panic!("bench_regress_known.txt: want `<case> <bead-id>`, got {line:?}");
        };
        assert!(
            known.insert(case.to_owned(), bead.to_owned()).is_none(),
            "bench_regress_known.txt: {case} listed twice"
        );
    }
    known
}

fn tmpdir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("yonk-bench-regress-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    enospc::io_ok(std::fs::create_dir_all(&dir), "creating a scratch dir");
    dir
}

/// Is `git merge-file` (git's plain line merge) clean on the fixture?
fn git_merge_file_clean(f: &Fixture) -> bool {
    let out = enospc::output_ok(
        Command::new("git")
            .arg("merge-file")
            .arg("-p")
            .arg(f.file("ours"))
            .arg(f.file("base"))
            .arg(f.file("theirs"))
            .output(),
        "running git merge-file",
    );
    match out.status.code() {
        Some(0) => true,
        Some(n) if (1..=127).contains(&n) => false,
        _ => panic!(
            "{}: git merge-file failed: {}",
            f.name,
            String::from_utf8_lossy(&out.stderr)
        ),
    }
}

/// Run `yonk merge` on the fixture; returns (clean, merged text).
///
/// The parse wall-clock cap is turned off (`YONK_PARSE_CLOCK=0`): on a
/// loaded machine it could cancel the parse of a big fixture and swap in
/// the line merge, so a case would pass or fail by timing alone (beads
/// yonk-tr7g, yonk-z6c8). The deterministic parse tick limits still apply.
fn yonk_merge(f: &Fixture) -> (bool, String) {
    let dir = tmpdir(&f.name);
    let output = dir.join(format!("merged.{}", f.ext));
    // A private snapshot: cargo relinking its binary mid-run can't reach it.
    let yonk = YonkSnapshot::new(&dir.join("bin"));
    let out = enospc::output_ok(
        yonk.command()
            .env("YONK_STATS", "0")
            .env("YONK_PARSE_CLOCK", "0")
            .arg("merge")
            .arg("--conflict-style")
            .arg("merge")
            .arg("--output")
            .arg(&output)
            .arg(f.file("base"))
            .arg(f.file("ours"))
            .arg(f.file("theirs"))
            .arg(format!("file.{}", f.ext))
            .output(),
        "running yonk merge",
    );
    let merged = std::fs::read_to_string(&output)
        .unwrap_or_else(|e| panic!("{}: no merge output: {e}", f.name));
    let _ = std::fs::remove_dir_all(&dir);
    match out.status.code() {
        Some(0) => (true, merged),
        Some(1) => (false, merged),
        _ => panic!(
            "{}: yonk merge crashed: {}",
            f.name,
            String::from_utf8_lossy(&out.stderr)
        ),
    }
}

fn has_markers(text: &str) -> bool {
    text.lines()
        .any(|l| l.starts_with("<<<<<<<") || l.starts_with(">>>>>>>"))
}

/// Does some conflict hunk (between `<<<<<<<` and `>>>>>>>`) mention `name`
/// as a whole word? A hunk narrowed to a definition's leading comment
/// (bead yonk-h5zr: Yonk shows only the lines that differ) shows the
/// definition it sits on: the first code line after the hunk, past blank
/// and comment lines, counts as part of it.
fn conflict_mentions(text: &str, name: &str) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mentions = |line: &str| {
        line.match_indices(name).any(|(i, _)| {
            !line[..i].ends_with(is_word) && !line[i + name.len()..].starts_with(is_word)
        })
    };
    let comment = |line: &str| {
        let l = line.trim_start();
        l.is_empty() || ["//", "#", "/*", "*"].iter().any(|c| l.starts_with(c))
    };
    let mut inside = false;
    // Right after a hunk, before its first code line.
    let mut after = false;
    for line in text.lines() {
        if line.starts_with("<<<<<<<") {
            inside = true;
            after = false;
        } else if line.starts_with(">>>>>>>") {
            inside = false;
            after = true;
        } else if inside && mentions(line) {
            return true;
        } else if after && !comment(line) {
            if mentions(line) {
                return true;
            }
            after = false;
        }
    }
    false
}

/// Non-blank lines, trimmed, as a sorted multiset.
fn line_multiset(text: &str) -> Vec<&str> {
    let mut v: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    v.sort_unstable();
    v
}

/// Does Yonk meet the never-worse-than-git rule on this fixture?
/// `Err` explains how it fails.
fn check(f: &Fixture) -> Result<(), String> {
    let git_clean = git_merge_file_clean(f);
    let (yonk_clean, merged) = yonk_merge(f);
    match f.expect {
        Expect::Conflict | Expect::Caught => {
            if f.expect == Expect::Caught && !git_clean {
                return Err(format!(
                    "{}: expect: caught, but git merge-file conflicts too",
                    f.name
                ));
            }
            if yonk_clean {
                return Err(format!(
                    "{}: FALSE CLEAN MERGE, Yonk must conflict (git merge-file clean: {git_clean})",
                    f.name
                ));
            }
            if !has_markers(&merged) {
                return Err(format!("{}: conflict without markers", f.name));
            }
            if let Some(name) = &f.caught {
                if !conflict_mentions(&merged, name) {
                    return Err(format!(
                        "{}: expect: caught, but no conflict hunk shows `{name}`",
                        f.name
                    ));
                }
            }
            Ok(())
        }
        Expect::Clean => {
            if !yonk_clean {
                return Err(format!(
                    "{}: Yonk conflicts where git merges cleanly (git merge-file clean: {git_clean})",
                    f.name
                ));
            }
            if has_markers(&merged) {
                return Err(format!("{}: clean result has conflict markers", f.name));
            }
            let expected = std::fs::read_to_string(f.file("expected")).unwrap();
            if line_multiset(&merged) != line_multiset(&expected) {
                return Err(format!(
                    "{}: clean, but not the same lines as git's merge (expected.{})",
                    f.name, f.ext
                ));
            }
            Ok(())
        }
    }
}

/// Every fixture's `expect:` must agree with `git merge-file` where git is
/// clean: a clean git merge is never a case Yonk may conflict on, except the
/// recorded false clean merges.
#[test]
fn bench_regressions_fixtures_agree_with_git() {
    let fixtures = load_fixtures();
    for f in &fixtures {
        if f.expect == Expect::Conflict {
            let expected = std::fs::read_to_string(f.file("expected")).unwrap();
            assert!(
                has_markers(&expected),
                "{}: expect: conflict, but git's recorded merge has no conflict",
                f.name
            );
        } else if f.expect == Expect::Caught {
            assert!(
                git_merge_file_clean(f),
                "{}: expect: caught, but git merge-file conflicts",
                f.name
            );
            let expected = std::fs::read_to_string(f.file("expected")).unwrap();
            assert!(
                !has_markers(&expected),
                "{}: expect: caught, but git's recorded merge has conflict markers",
                f.name
            );
        } else if git_merge_file_clean(f) {
            let expected = std::fs::read_to_string(f.file("expected")).unwrap();
            assert!(!has_markers(&expected), "{}: expected has markers", f.name);
        }
    }
}

#[test]
fn bench_regressions_never_worse_than_git() {
    let fixtures = load_fixtures();
    assert!(
        fixtures.len() >= MIN_FIXTURES,
        "{} bench_regress_* fixtures, want at least {MIN_FIXTURES}",
        fixtures.len()
    );
    assert!(
        fixtures.iter().any(|f| f.expect == Expect::Conflict),
        "the benchmark's false clean merge must stay in the corpus"
    );
    let known = load_known();
    let failures: Vec<String> = fixtures
        .iter()
        .filter(|f| !known.contains_key(&f.name))
        .filter_map(|f| check(f).err())
        .collect();
    assert!(
        failures.is_empty(),
        "Yonk is worse than git on {} benchmark case(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn bench_regressions_known_list_only_shrinks() {
    let fixtures = load_fixtures();
    let names: BTreeSet<&str> = fixtures.iter().map(|f| f.name.as_str()).collect();
    let known = load_known();
    let mut errors = Vec::new();
    for (case, bead) in &known {
        if !names.contains(case.as_str()) {
            errors.push(format!(
                "{case} ({bead}): listed in bench_regress_known.txt but no such fixture"
            ));
            continue;
        }
        let f = fixtures.iter().find(|f| &f.name == case).unwrap();
        if check(f).is_ok() {
            errors.push(format!(
                "{case} now passes: remove it from tests/fixtures/bench_regress_known.txt ({bead})"
            ));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// The known-list check itself: a case that passes must be reported, a case
/// that fails must not.
#[test]
fn bench_regressions_check_detects_pass_and_fail() {
    let dir = tmpdir("selftest");
    let make_named = |name: &str,
                      base: &str,
                      ours: &str,
                      theirs: &str,
                      expected: &str,
                      e: Expect,
                      caught: Option<&str>| {
        let d = dir.join(name);
        enospc::io_ok(std::fs::create_dir_all(&d), "creating a scratch dir");
        for (stem, text) in [
            ("base", base),
            ("ours", ours),
            ("theirs", theirs),
            ("expected", expected),
        ] {
            enospc::io_ok(
                std::fs::write(d.join(format!("{stem}.py")), text),
                "writing a fixture file",
            );
        }
        Fixture {
            name: name.into(),
            dir: d,
            ext: "py".into(),
            expect: e,
            caught: caught.map(str::to_owned),
        }
    };
    let make = |name: &str, base: &str, ours: &str, theirs: &str, expected: &str, e: Expect| {
        let caught = (e == Expect::Caught).then_some("os");
        make_named(name, base, ours, theirs, expected, e, caught)
    };
    let base = "def a():\n    return 1\n\n\ndef b():\n    return 2\n";
    let ours = "def a():\n    return 10\n\n\ndef b():\n    return 2\n";
    let theirs = "def a():\n    return 1\n\n\ndef b():\n    return 20\n";
    let merged = "def a():\n    return 10\n\n\ndef b():\n    return 20\n";
    let clean = make("clean", base, ours, theirs, merged, Expect::Clean);
    assert!(check(&clean).is_ok(), "{:?}", check(&clean));
    // The same clean merge, recorded as a must-conflict case, fails.
    let false_clean = make("false_clean", base, ours, theirs, merged, Expect::Conflict);
    assert!(check(&false_clean).is_err());
    // A clean merge whose lines differ from git's is reported.
    let wrong = make(
        "wrong",
        base,
        ours,
        theirs,
        "def a():\n    pass\n",
        Expect::Clean,
    );
    assert!(check(&wrong).is_err());
    // A real conflict recorded as clean fails, as a conflict it passes.
    let ours_c = "def a():\n    return 3\n\n\ndef b():\n    return 2\n";
    let both = make("both", base, ours_c, ours, merged, Expect::Clean);
    assert!(check(&both).is_err());
    let both_conflict = make(
        "both_conflict",
        base,
        ours_c,
        ours,
        merged,
        Expect::Conflict,
    );
    assert!(check(&both_conflict).is_ok());
    // A caught break: git is clean, Yonk must conflict. The plain clean
    // merge recorded as caught fails; a case git conflicts on is no
    // caught break either.
    let not_caught = make("not_caught", base, ours, theirs, merged, Expect::Caught);
    assert!(check(&not_caught).is_err());
    let git_conflicts = make("git_conflicts", base, ours_c, ours, merged, Expect::Caught);
    assert!(check(&git_conflicts).is_err());
    // A real caught break passes: ours drops `import os` with its use,
    // theirs adds a use far away; git's clean merge leaves `os` unbound.
    let base_i = "import os\nimport sys\n\n\ndef a():\n    return os.sep\n\n\ndef m():\n    return 0\n\n\ndef b():\n    return 2\n";
    let ours_i = "import sys\n\n\ndef a():\n    return '/'\n\n\ndef m():\n    return 0\n\n\ndef b():\n    return 2\n";
    let theirs_i = "import os\nimport sys\n\n\ndef a():\n    return os.sep\n\n\ndef m():\n    return 0\n\n\ndef b():\n    return os.getcwd()\n";
    let git_i = "import sys\n\n\ndef a():\n    return '/'\n\n\ndef m():\n    return 0\n\n\ndef b():\n    return os.getcwd()\n";
    let caught = make("caught", base_i, ours_i, theirs_i, git_i, Expect::Caught);
    assert!(check(&caught).is_ok(), "{:?}", check(&caught));
    // The conflict must show the binding the README names: a conflict that
    // does not mention it is not this caught break.
    let other = make_named(
        "caught_other",
        base_i,
        ours_i,
        theirs_i,
        git_i,
        Expect::Caught,
        Some("json"),
    );
    assert!(check(&other).is_err());
    // Whole words only: `o` is not `os`.
    let part = make_named(
        "caught_part",
        base_i,
        ours_i,
        theirs_i,
        git_i,
        Expect::Caught,
        Some("o"),
    );
    assert!(check(&part).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn conflict_mentions_counts_the_definition_a_hunk_sits_on() {
    let cases = [
        (
            "<<<<<<< ours\nfunc TestA() {\n=======\n>>>>>>> theirs\n",
            true,
        ),
        (
            "<<<<<<< ours\n// one\n=======\n// two\n>>>>>>> theirs\n//\nfunc TestA() {\n",
            true,
        ),
        (
            "<<<<<<< ours\n// one\n=======\n>>>>>>> theirs\nx := 1\nfunc TestA() {\n",
            false,
        ),
        (
            "func TestA() {\n<<<<<<< ours\nx\n=======\ny\n>>>>>>> theirs\n",
            false,
        ),
        ("<<<<<<< ours\nTestAB\n=======\n>>>>>>> theirs\n", false),
    ];
    for (text, want) in cases {
        assert_eq!(conflict_mentions(text, "TestA"), want, "{text:?}");
    }
}
