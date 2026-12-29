//! `examples/`: every example is a merge where git's line merge conflicts and
//! Yonk merges cleanly.
//!
//! `examples_git_conflicts_yonk_clean` runs each `examples/<name>/` through
//! `git merge-file` and through the built `yonk merge`, and checks that git
//! leaves conflict markers, Yonk exits 0 with none, and Yonk's result parses
//! (no syntax error). It also checks that the example's README shows exactly
//! the output Yonk produces, and that `examples/run.sh` agrees.
//!
//! `multi_file_examples_git_conflicts_yonk_clean` does the same for the
//! examples laid out as `base/<path>`, `ours/<path>`, `theirs/<path>`
//! (`dependency-bumps`): each file is merged with its repo path as git's
//! `%P`, and Yonk's result must equal the committed `expected/<path>`.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;
use std::process::Command;

use yonk_core::parse::parse_entities;
use yonk_core::Language;

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn yonk_bin() -> &'static str {
    env!("CARGO_BIN_EXE_yonk")
}

fn tmpdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yonk-examples-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// One example folder: its name and the extension of its three versions.
struct Example {
    name: String,
    dir: PathBuf,
    ext: String,
}

impl Example {
    fn file(&self, version: &str) -> PathBuf {
        self.dir.join(format!("{version}{}", self.ext))
    }
}

/// Every `examples/<name>/` that holds a `base.<ext>`, sorted by name.
fn examples() -> Vec<Example> {
    let root = repo_root().join("examples");
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&root).expect("read examples/") {
        let dir = entry.expect("dir entry").path();
        if !dir.is_dir() {
            continue;
        }
        let base = std::fs::read_dir(&dir)
            .expect("read example dir")
            .map(|e| {
                e.expect("dir entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .find(|f| f.starts_with("base."));
        let Some(base) = base else { continue };
        out.push(Example {
            name: dir.file_name().unwrap().to_string_lossy().into_owned(),
            ext: base["base".len()..].to_string(),
            dir,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn conflicts(text: &str) -> usize {
    text.lines().filter(|l| l.starts_with("<<<<<<<")).count()
}

/// The first fenced block in `md` that comes after `heading`.
fn block_after(md: &str, heading: &str) -> String {
    let rest = &md[md.find(heading).unwrap_or_else(|| panic!("no {heading:?}"))..];
    let mut lines = rest.lines().skip_while(|l| !l.starts_with("```")).skip(1);
    let mut out = String::new();
    for line in lines.by_ref() {
        if line.starts_with("```") {
            return out;
        }
        out.push_str(line);
        out.push('\n');
    }
    panic!("unterminated block after {heading:?}");
}

#[test]
fn examples_git_conflicts_yonk_clean() {
    let all = examples();
    let names: Vec<&str> = all.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "go-move-and-edit",
            "python-adjacent-functions",
            "typescript-class-methods"
        ],
        "the single-file examples the README and run.sh promise"
    );

    for ex in &all {
        let tmp = tmpdir(&ex.name);
        let (base, ours, theirs) = (ex.file("base"), ex.file("ours"), ex.file("theirs"));
        let lang = Language::from_path(&base)
            .unwrap_or_else(|| panic!("{}: {} is not an entity-merged language", ex.name, ex.ext));

        // Each input parses, so Yonk's entity merge (not its fallback) runs.
        for p in [&base, &ours, &theirs] {
            let src = std::fs::read_to_string(p).unwrap();
            parse_entities(lang, &src).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        }

        // git merge-file: conflicts.
        let git = Command::new("git")
            .args([
                "merge-file",
                "-p",
                "-L",
                "ours",
                "-L",
                "base",
                "-L",
                "theirs",
            ])
            .args([&ours, &base, &theirs])
            .output()
            .expect("run git merge-file");
        let git_out = String::from_utf8(git.stdout).unwrap();
        let git_conflicts = conflicts(&git_out);
        assert!(
            git_conflicts > 0,
            "{}: git merged cleanly:\n{git_out}",
            ex.name
        );
        assert_eq!(
            git.status.code(),
            Some(git_conflicts as i32),
            "{}: git exit code",
            ex.name
        );

        // yonk merge: clean, and the result parses.
        let merged = tmp.join(format!("merged{}", ex.ext));
        let yonk = Command::new(yonk_bin())
            .env("YONK_STATS", "0")
            .arg("merge")
            .arg("-o")
            .arg(&merged)
            .args([&base, &ours, &theirs])
            .output()
            .expect("run yonk merge");
        let yonk_out = std::fs::read_to_string(&merged).expect("yonk wrote --output");
        assert_eq!(
            yonk.status.code(),
            Some(0),
            "{}: yonk did not merge cleanly:\n{yonk_out}\nstderr: {}",
            ex.name,
            String::from_utf8_lossy(&yonk.stderr)
        );
        assert_eq!(
            conflicts(&yonk_out),
            0,
            "{}: markers in:\n{yonk_out}",
            ex.name
        );
        parse_entities(lang, &yonk_out).unwrap_or_else(|e| {
            panic!("{}: merged result does not parse: {e}\n{yonk_out}", ex.name)
        });

        // The README shows the exact commands and outputs.
        let readme = std::fs::read_to_string(ex.dir.join("README.md")).expect("example README");
        let e = &ex.ext;
        for cmd in [
            format!("git merge-file -p -L ours -L base -L theirs ours{e} base{e} theirs{e}"),
            format!("yonk merge -o merged{e} base{e} ours{e} theirs{e}"),
        ] {
            assert!(readme.contains(&cmd), "{}: README lacks `{cmd}`", ex.name);
        }
        assert_eq!(
            block_after(&readme, "## Yonk: clean"),
            yonk_out,
            "{}: README Yonk output",
            ex.name
        );
        assert_eq!(
            conflicts(&block_after(&readme, "## Git:")),
            git_conflicts,
            "{}: README git output",
            ex.name
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}

#[cfg(unix)]
#[test]
fn run_sh_prints_counts_side_by_side() {
    let out = Command::new("bash")
        .arg(repo_root().join("examples/run.sh"))
        .env("YONK", yonk_bin())
        .output()
        .expect("run examples/run.sh");
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        out.status.success(),
        "run.sh failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // The table in examples/README.md is exactly what run.sh prints.
    let readme = std::fs::read_to_string(repo_root().join("examples/README.md")).unwrap();
    assert_eq!(block_after(&readme, "Expected output:"), stdout);

    for ex in examples() {
        let row = stdout
            .lines()
            .find(|l| l.split_whitespace().next() == Some(ex.name.as_str()))
            .unwrap_or_else(|| panic!("no row for {}:\n{stdout}", ex.name));
        let counts: Vec<&str> = row.split_whitespace().skip(1).collect();
        assert_eq!(counts, ["1", "0"], "{row}");
    }
    for ex in multi_file_examples() {
        let row = stdout
            .lines()
            .find(|l| l.split_whitespace().next() == Some(ex.name.as_str()))
            .unwrap_or_else(|| panic!("no row for {}:\n{stdout}", ex.name));
        let counts: Vec<&str> = row.split_whitespace().skip(1).collect();
        // One git conflict per file, none from Yonk.
        let files = ex.files.len().to_string();
        assert_eq!(counts, [files.as_str(), "0"], "{row}");
    }
}

/// An example with several files: `base/<path>`, `ours/<path>`,
/// `theirs/<path>` and Yonk's result in `expected/<path>`.
struct MultiFileExample {
    name: String,
    dir: PathBuf,
    /// The files' paths under `base/`, `/`-separated, sorted.
    files: Vec<String>,
}

/// Every file under `dir`, as `/`-separated paths relative to `root`.
fn files_under(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).expect("read example dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            files_under(root, &path, out);
        } else {
            let rel = path.strip_prefix(root).unwrap();
            let parts: Vec<_> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            out.push(parts.join("/"));
        }
    }
}

/// Every `examples/<name>/` that holds a `base/` folder, sorted by name.
fn multi_file_examples() -> Vec<MultiFileExample> {
    let root = repo_root().join("examples");
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&root).expect("read examples/") {
        let dir = entry.expect("dir entry").path();
        let base = dir.join("base");
        if !base.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        files_under(&base, &base, &mut files);
        files.sort();
        out.push(MultiFileExample {
            name: dir.file_name().unwrap().to_string_lossy().into_owned(),
            dir,
            files,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[test]
fn multi_file_examples_git_conflicts_yonk_clean() {
    let all = multi_file_examples();
    let names: Vec<&str> = all.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        ["dependency-bumps"],
        "the multi-file examples the README and run.sh promise"
    );
    let deps = &all[0];
    assert_eq!(deps.files, ["package.json", "requirements/dev.txt"]);

    for ex in &all {
        let tmp = tmpdir(&ex.name);
        let readme = std::fs::read_to_string(ex.dir.join("README.md")).expect("example README");
        let git_md = block_after(&readme, "## Git:");
        let mut expected_md = String::new();

        for (i, rel) in ex.files.iter().enumerate() {
            let at = |version: &str| ex.dir.join(version).join(rel);
            let (base, ours, theirs) = (at("base"), at("ours"), at("theirs"));

            // git merge-file: conflicts.
            let git = Command::new("git")
                .args([
                    "merge-file",
                    "-p",
                    "-L",
                    "ours",
                    "-L",
                    "base",
                    "-L",
                    "theirs",
                ])
                .args([&ours, &base, &theirs])
                .output()
                .expect("run git merge-file");
            let git_out = String::from_utf8(git.stdout).unwrap();
            let git_conflicts = conflicts(&git_out);
            assert!(
                git_conflicts > 0,
                "{}/{rel}: git merged cleanly:\n{git_out}",
                ex.name
            );
            assert_eq!(
                git.status.code(),
                Some(git_conflicts as i32),
                "{}/{rel}: git exit code",
                ex.name
            );

            // yonk merge, with the repo path as git's %P: clean.
            let merged = tmp.join(format!("merged-{i}"));
            let yonk = Command::new(yonk_bin())
                .env("YONK_STATS", "0")
                .arg("merge")
                .arg("-o")
                .arg(&merged)
                .args([&base, &ours, &theirs])
                .arg(rel)
                .output()
                .expect("run yonk merge");
            let yonk_out = std::fs::read_to_string(&merged).expect("yonk wrote --output");
            assert_eq!(
                yonk.status.code(),
                Some(0),
                "{}/{rel}: yonk did not merge cleanly:\n{yonk_out}\nstderr: {}",
                ex.name,
                String::from_utf8_lossy(&yonk.stderr)
            );
            assert_eq!(
                conflicts(&yonk_out),
                0,
                "{}/{rel}: markers in:\n{yonk_out}",
                ex.name
            );

            // The result is exactly the committed expected file.
            let expected = std::fs::read_to_string(at("expected"))
                .unwrap_or_else(|e| panic!("{}: expected/{rel}: {e}", ex.name));
            assert_eq!(yonk_out, expected, "{}/{rel}: expected file", ex.name);
            expected_md.push_str(&expected);

            // The README shows the exact commands and git's output.
            for cmd in [
                format!(
                    "git merge-file -p -L ours -L base -L theirs ours/{rel} base/{rel} theirs/{rel}"
                ),
                format!(" base/{rel} ours/{rel} theirs/{rel} {rel}\n"),
            ] {
                assert!(readme.contains(&cmd), "{}: README lacks `{cmd}`", ex.name);
            }
            assert!(
                readme.contains(&git_out),
                "{}/{rel}: README lacks git's output:\n{git_out}",
                ex.name
            );
        }

        // The README's git section shows one conflict per file, and its Yonk
        // section shows the expected files.
        assert_eq!(conflicts(&git_md), 1, "{}: first git block", ex.name);
        assert!(
            readme.contains(&format!("## Git: {} conflicts", ex.files.len())),
            "{}: README git heading",
            ex.name
        );
        let yonk_md = &readme[readme.find("## Yonk: clean").expect("## Yonk: clean")..];
        let mut shown = String::new();
        let mut rest = yonk_md;
        while let Some(start) = rest.find("```") {
            let body = &rest[start..];
            let body = &body[body.find('\n').unwrap() + 1..];
            let end = body.find("\n```").expect("closed block") + 1;
            shown.push_str(&body[..end]);
            rest = &body[end + 3..];
        }
        assert_eq!(shown, expected_md, "{}: README Yonk output", ex.name);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
