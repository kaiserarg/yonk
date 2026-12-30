//! The README sentence "`yonk init --agent` detects ..." names every harness
//! the CLI knows (bead yonk-bazfs). `Harness` is private to the binary, so the
//! list is read from its output: undoing without `--harness` processes every
//! harness of `Harness::ALL`, and the receipt names them.

#[path = "../src/test_support.rs"]
mod test_support;

use std::process::Command;

use test_support::TempDir;

const START: &str = "`yonk init --agent` detects";

/// The names of `Harness::ALL` (`claude-code`, ...), from a dry run.
fn all_harnesses() -> Vec<String> {
    let dir = TempDir::new("readme-harnesses");
    let git = Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .expect("run git");
    assert!(git.success());
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["init", "--agent", "--undo", "--dry-run"])
        .current_dir(dir.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.path().join("no-gitconfig"))
        .output()
        .expect("run yonk");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let receipt: serde_json::Value = serde_json::from_slice(&out.stdout).expect("JSON receipt");
    receipt["harnesses"]
        .as_array()
        .expect("a list of harnesses")
        .iter()
        .map(|h| h["name"].as_str().expect("a name").to_string())
        .collect()
}

/// `Claude Code` and `claude-code` alike.
fn key(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The list of names in the sentence: what is between its start and
/// "from their config files".
fn names_in(readme: &str) -> Vec<String> {
    let (_, after) = readme.split_once(START).expect("the sentence is there");
    let (list, _) = after
        .split_once("from their config files")
        .expect("the sentence still says where it detects them from");
    list.replace(char::is_whitespace, " ")
        .replace(" and ", ",")
        .split(',')
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect()
}

/// Those of `harnesses` that the sentence of `readme` leaves out.
fn missing<'a>(readme: &str, harnesses: &'a [String]) -> Vec<&'a str> {
    let named: Vec<String> = names_in(readme).iter().map(|n| key(n)).collect();
    harnesses
        .iter()
        .filter(|h| !named.contains(&key(h)))
        .map(String::as_str)
        .collect()
}

fn readme() -> String {
    let path = test_support::manifest_dir().join("../../README.md");
    std::fs::read_to_string(path).expect("read README.md")
}

#[test]
fn readme_sentence_names_every_harness() {
    let harnesses = all_harnesses();
    assert!(!harnesses.is_empty());
    let left_out = missing(&readme(), &harnesses);
    assert!(
        left_out.is_empty(),
        "README.md's sentence starting \"{START}\" leaves out: {left_out:?}"
    );
}

#[test]
fn a_name_taken_out_of_the_sentence_is_reported() {
    let readme = readme();
    let harnesses = all_harnesses();
    let (_, sentence) = readme.split_once(START).expect("the sentence is there");
    let (sentence, _) = sentence.split_once("from their").expect("its end");
    for name in names_in(&readme) {
        // The sentence may wrap inside a name.
        let words: Vec<&str> = name.split(' ').collect();
        let written = [words.join(" "), words.join("\n")]
            .into_iter()
            .find(|w| sentence.contains(w.as_str()))
            .expect("the name as written");
        let copy = readme.replacen(sentence, &sentence.replacen(&written, "", 1), 1);
        let left_out = missing(&copy, &harnesses);
        assert_eq!(left_out.len(), 1, "without {name:?}: {left_out:?}");
        assert_eq!(key(left_out[0]), key(&name));
    }
}
