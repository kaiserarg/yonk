//! A member crate's new `x.workspace = true` after the other side removed `x`
//! from `[workspace.dependencies]` (bead yonk-1lp83.97).
use std::cell::RefCell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

const ROOT: &str = "[workspace]
members = [\"m\"]

[workspace.dependencies]
serde = \"1\"
log = \"0.4\"
";
const MEMBER: &str = "[package]
name = \"m\"
version = \"0.1.0\"
edition = \"2021\"

[dependencies]
serde.workspace = true
";

/// One file: its path, and its text in base, on the side that removes the
/// key and on the side that adds the use (`""`: no such file).
#[derive(Clone)]
struct File {
    path: String,
    base: String,
    remover: String,
    adder: String,
    /// The merged text, if not Git's own merge.
    merged: Option<String>,
}

impl File {
    fn sides(&mut self) -> [&mut String; 3] {
        [&mut self.base, &mut self.remover, &mut self.adder]
    }
}

fn file(path: &str, base: &str, remover: &str, adder: &str) -> File {
    let [base, remover, adder] = [base, remover, adder].map(str::to_string);
    File {
        path: path.to_string(),
        base,
        remover,
        adder,
        merged: None,
    }
}

/// The same text in every version.
fn same(path: &str, text: &str) -> File {
    file(path, text, text, text)
}

/// A root that loses its line `log = "0.4"`.
fn root(path: &str, text: &str) -> File {
    file(path, text, &text.replace("log = \"0.4\"\n", ""), text)
}

/// A member that gets `lines` at its end.
fn member(path: &str, lines: &str) -> File {
    file(path, MEMBER, MEMBER, &format!("{MEMBER}{lines}"))
}

/// The bead's example.
fn example() -> Vec<File> {
    example_adding("log.workspace = true\n")
}

fn example_adding(lines: &str) -> Vec<File> {
    vec![root("Cargo.toml", ROOT), member("m/Cargo.toml", lines)]
}

/// The bead's example with this root, and the member at this path.
fn example_in(root_text: &str, path: &str) -> Vec<File> {
    vec![root("Cargo.toml", root_text), member(path, "log.workspace = true\n")]
}

fn with_members(value: &str) -> String {
    ROOT.replace("[\"m\"]", value)
}

/// The repository's unchanged files.
struct Repo<'a> {
    files: &'a [(&'a str, &'a str)],
    reads: RefCell<Vec<Vec<String>>>,
}

impl<'a> Repo<'a> {
    fn new(files: &'a [(&'a str, &'a str)]) -> Self {
        let reads = RefCell::default();
        Repo { files, reads }
    }
}

impl RepoFiles for Repo<'_> {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.reads.borrow_mut().push(paths.to_vec());
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// The findings with the removing side as ours, then as theirs.
fn run(name: &str, files: &[File], repo: Option<&Repo>) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|remover| {
        let sides: Vec<(&str, &str)> = files
            .iter()
            .map(|f| match remover {
                MergeSide::Ours => (f.remover.as_str(), f.adder.as_str()),
                MergeSide::Theirs => (f.adder.as_str(), f.remover.as_str()),
            })
            .collect();
        let merged: Vec<String> = files
            .iter()
            .zip(&sides)
            .map(|(f, (ours, theirs))| {
                f.merged.clone().unwrap_or_else(|| {
                    let m = merge_lines(&f.base, ours, theirs, &Labels::default());
                    assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
                    m.text
                })
            })
            .collect();
        let versions: Vec<FileVersions> = files
            .iter()
            .zip(&sides)
            .zip(&merged)
            .map(|((f, (ours, theirs)), merged)| FileVersions {
                path: &f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            })
            .collect();
        let found = match repo {
            Some(repo) => check_merge_in(&versions, repo),
            None => check_merge(&versions),
        };
        (remover, found)
    })
}

/// The one finding, when `remover` removed `key` from `root` and the other side
/// inherits it on this line of `path`.
fn finding(remover: MergeSide, root: &str, key: &str, path: &str, line: usize) -> Finding {
    let (x, y) = match remover {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::BrokenReference,
        symbol: key.to_string(),
        side: Some(remover),
        message: format!(
            "{x} removed `{key}` from [workspace.dependencies] in {root}, but {y} added \
             `{key}.workspace = true` ({path} line {line})."
        ),
    }
}

/// Asserts that both side orders give exactly the one finding for `log`, with
/// and without a repository that has these unchanged files.
fn assert_found_in(
    name: &str,
    files: &[File],
    unchanged: &[(&str, &str)],
    (root, path, line): (&str, &str, usize),
) {
    let repo = Repo::new(unchanged);
    for repo in [None, Some(&repo)] {
        for (remover, found) in run(name, files, repo) {
            let want = [finding(remover, root, "log", path, line)];
            assert_eq!(found, want, "{name}, {remover:?} removes");
        }
    }
}

fn assert_found(name: &str, files: &[File], path: &str, line: usize) {
    assert_found_in(name, files, &[], ("Cargo.toml", path, line));
}

/// No finding, with these unchanged files in the repository.
fn assert_quiet_in(name: &str, files: &[File], unchanged: &[(&str, &str)]) {
    let repo = Repo::new(unchanged);
    for (remover, found) in run(name, files, Some(&repo)) {
        assert_eq!(found, [], "{name}, {remover:?} removes");
    }
}

/// No finding, even without the repository.
fn assert_quiet(name: &str, files: &[File]) {
    assert_quiet_in(name, files, &[]);
    for (remover, found) in run(name, files, None) {
        assert_eq!(found, [], "{name}, {remover:?} removes");
    }
}

// ---------------------------------------------------------------- Reported

#[test]
fn reports_the_beads_example() {
    let mut files = example();
    files.push(same("m/src/lib.rs", ""));
    assert_found("example", &files, "m/Cargo.toml", 8);
    let [(_, found), _] = run("example", &files, None);
    assert_eq!(
        found[0].message,
        "ours removed `log` from [workspace.dependencies] in Cargo.toml, but theirs added \
         `log.workspace = true` (m/Cargo.toml line 8)."
    );
}

#[test]
fn reports_every_form_of_use() {
    for (lines, line) in [
        ("log = { workspace = true }\n", 8),
        ("log = { workspace = true, optional = true }\n", 8),
        ("log = {\n  features = [\"std\"], # why\n  workspace = true,\n}\n", 8),
        ("\"log\".workspace = true # why\n", 8),
        ("# why\n\nlog.workspace = true\n", 10),
        ("[dependencies.log]\nworkspace = true\n", 9),
        ("[dev-dependencies]\nlog.workspace = true\n", 9),
        ("[build-dependencies]\nlog.workspace = true\n", 9),
        ("[target.'cfg(unix)'.dependencies]\nlog.workspace = true\n", 9),
        // Two uses are one finding, at the first.
        ("log.workspace = true\n[build-dependencies]\nlog.workspace = true\n", 8),
        ("[build-dependencies]\nlog.workspace = true\n[dependencies.log]\nworkspace = true\n", 9),
    ] {
        assert_found(lines, &example_adding(lines), "m/Cargo.toml", line);
    }
}

#[test]
fn reports_a_version_that_became_inherited() {
    let own = format!("{MEMBER}log = \"0.4\"\n");
    let inherited = format!("{MEMBER}log.workspace = true\n");
    let mut files = example();
    files[1] = file("m/Cargo.toml", &own, &own, &inherited);
    assert_found("switched", &files, "m/Cargo.toml", 8);
}

#[test]
fn reports_every_form_of_members() {
    for (members, path) in [
        ("[\"m\"]", "m/Cargo.toml"),
        ("[\"./m/\"]", "m/Cargo.toml"),
        ("[\"other\", 'crates/*',]", "crates/m/Cargo.toml"),
        ("[\n  \"other\", # why\n  # \"x\",\n  \"crates/m\", # m\n]", "crates/m/Cargo.toml"),
        ("[\"../x\", \"m\"]", "m/Cargo.toml"),
        ("[\"m\"]\nexclude = [\"other\", \"m2\"]", "m/Cargo.toml"),
    ] {
        assert_found(members, &example_in(&with_members(members), path), path, 8);
    }
}

#[test]
fn reports_every_form_of_shared_dependency() {
    for (base, remover) in [
        // The whole table.
        ("[workspace]\nmembers = [\"m\"]\n[workspace.dependencies]\nlog = \"0.4\"\n",
         "[workspace]\nmembers = [\"m\"]\n"),
        ("[workspace]\nmembers = [\"m\"]\n[workspace.dependencies.log]\nversion = \"0.4\"\n",
         "[workspace]\nmembers = [\"m\"]\n"),
        ("[workspace]\nmembers = [\"m\"]\ndependencies.log = \"0.4\"\n",
         "[workspace]\nmembers = [\"m\"]\n"),
        ("workspace = { members = [\"m\"], dependencies = { log = \"0.4\" } }\n",
         "workspace = { members = [\"m\"], dependencies = {} }\n"),
    ] {
        let mut files = example();
        files[0] = file("Cargo.toml", base, remover, base);
        assert_found(base, &files, "m/Cargo.toml", 8);
    }
}

#[test]
fn reports_a_new_crate() {
    let new = format!("{MEMBER}log.workspace = true\n");
    let mut files = example_in(&with_members("[\"crates/*\"]"), "crates/m/Cargo.toml");
    files[1] = file("crates/m/Cargo.toml", "", "", &new);
    assert_found("new crate", &files, "crates/m/Cargo.toml", 8);
}

#[test]
fn reports_the_root_package() {
    let package = "[package]\nname = \"r\"\n\n[workspace]\n\n[workspace.dependencies]\nlog = \"0.4\"\nserde = \"1\"\n\n[dependencies]\nserde.workspace = true\n";
    let mut root = root("Cargo.toml", package);
    root.adder.push_str("log.workspace = true\n");
    // The line is the one in the merge.
    assert_found("root package", &[root], "Cargo.toml", 11);
}

#[test]
fn reports_in_a_nested_workspace() {
    let mut files = example();
    for f in &mut files {
        f.path = format!("rust/{}", f.path);
    }
    let at = ("rust/Cargo.toml", "rust/m/Cargo.toml", 8);
    assert_found_in("nested", &files, &[], at);
    // Another workspace above it does not matter.
    files.push(same("Cargo.toml", ROOT));
    assert_found_in("two workspaces", &files, &[], at);
}

#[test]
fn reads_a_byte_order_mark_and_windows_line_ends() {
    let mut files = example();
    for text in files.iter_mut().flat_map(File::sides) {
        *text = format!("{}{}", '\u{feff}', text.replace('\n', "\r\n"));
    }
    assert_found("BOM and CRLF", &files, "m/Cargo.toml", 8);
}

#[test]
fn reports_below_a_plain_package() {
    let files = example_in(&with_members("[\"a/m\"]"), "a/m/Cargo.toml");
    let at = ("Cargo.toml", "a/m/Cargo.toml", 8);
    assert_found_in("unchanged", &files, &[("a/Cargo.toml", MEMBER)], at);
    let files = [files, vec![same("a/Cargo.toml", MEMBER)]].concat();
    assert_found_in("in the merge", &files, &[], at);
    // The text of the crate roots does not matter.
    let roots = [("src/lib.rs", "mod log;\n"), ("a/m/src/lib.rs", "mod log;\n")];
    assert_found_in("crate roots", &files, &roots, at);
}

// ---------------------------------------------------------------- Quiet

#[test]
fn quiet_for_a_crate_outside_the_workspace() {
    for members in [
        "[]",
        "[\"other\"]",
        "[\"m/*\"]",
        "[\"m\"]\nexclude = [\"m\"]",
        "[\"m\"]\nexclude = [\"./m/\"]",
        // Not certain.
        "[\"m\"]\nexclude = [\"x/../m\"]",
        "[\"m\"]\nexclude = \"m\"",
        "\"m\"",
        "[\"m\", 1]",
        "[\"m\\u0020\", \"m\"]",
        "[\"{m}\"]",
        "[\"[m]\"]",
        "[\"/m\"]",
    ] {
        assert_quiet(members, &example_in(&with_members(members), "m/Cargo.toml"));
    }
    let excluded = with_members("[\"a/*\"]\nexclude = [\"a\"]");
    assert_quiet("parent excluded", &example_in(&excluded, "a/m/Cargo.toml"));
    let one_deep = with_members("[\"a/*\"]");
    assert_quiet("too deep", &example_in(&one_deep, "a/b/m/Cargo.toml"));
    assert_quiet("no members", &example_in(&ROOT.replace("members = [\"m\"]\n", ""), "m/Cargo.toml"));
    // Only a member on the removing side: it was broken on the other.
    let mut files = example_in(&with_members("[]"), "m/Cargo.toml");
    files[0].remover = files[0].remover.replace("[]", "[\"m\"]");
    assert_quiet("member on one side", &files);
}

#[test]
fn quiet_when_the_root_is_unknown() {
    assert_quiet("no root", &example()[1..]);
    let mut files = example();
    files[0].merged = Some(String::new());
    assert_quiet("root deleted", &files);
    let mut files = example();
    for text in files[1].sides() {
        *text = text.replace("[dependencies]", "workspace = \"../other\"\n[dependencies]");
    }
    assert_quiet("package.workspace", &files);
    let mut files = example();
    files[0].merged = Some(format!("{}[", files[0].remover));
    assert_quiet("unreadable root", &files);
    let mut files = example();
    files[1].merged = Some(format!("{}[", files[1].adder));
    assert_quiet("unreadable member", &files);
    let mut files = example();
    for text in files[1].sides() {
        *text = text.replace("name = \"m\"\n", "");
    }
    assert_quiet("no package", &files);
}

#[test]
fn quiet_below_a_nearer_root() {
    let files = example_in(&with_members("[\"a/m\"]"), "a/m/Cargo.toml");
    for nearer in [
        "[workspace]\nmembers = [\"m\"]\n",
        "[[workspace.metadata.x]]\na = 1\n",
        "[package]\nname = \"a\"\nworkspace = \"../b\"\n",
        "[package",
    ] {
        assert_quiet_in(nearer, &files, &[("a/Cargo.toml", nearer)]);
        let files = [files.clone(), vec![same("a/Cargo.toml", nearer)]].concat();
        assert_quiet(nearer, &files);
    }
}

#[test]
fn quiet_when_the_merged_root_still_lists_it() {
    let mut files = example();
    files[0].merged = Some(ROOT.to_string());
    assert_quiet("kept", &files);
    let mut files = example();
    files[0].remover = ROOT.replace("0.4", "0.5");
    assert_quiet("version bump", &files);
    // Another key was removed.
    let mut files = example();
    files[0].remover = ROOT.replace("serde = \"1\"\n", "");
    files[1] = file("m/Cargo.toml", "", "", &MEMBER.replace("serde", "log"));
    assert_quiet("other key", &files);
    for (base, remover) in [("a-b", "a_b"), ("a_b", "a-b")] {
        let base_root = ROOT.replace("log", base);
        let files = [
            file("Cargo.toml", &base_root, &ROOT.replace("log", remover), &base_root),
            member("m/Cargo.toml", &format!("{base}.workspace = true\n")),
        ];
        assert_quiet(base, &files);
    }
}

#[test]
fn quiet_when_it_was_broken_before() {
    let used = format!("{MEMBER}log.workspace = true\n");
    // In base, so the removing side broke it alone.
    let mut files = example();
    files[1] = same("m/Cargo.toml", &used);
    assert_quiet("in base", &files);
    // The removing side inherits it too, also in another table.
    let mut files = example();
    files[1].remover = used.clone();
    assert_quiet("both added it", &files);
    let mut files = example();
    files[1].remover = MEMBER.replace(
        "[dependencies]",
        "[build-dependencies]\nlog.workspace = true\n\n[dependencies]",
    );
    assert_quiet("in another table", &files);
    // The adding side's root never had it, or lost it as well.
    let mut files = example();
    files[0] = same("Cargo.toml", &ROOT.replace("log = \"0.4\"\n", ""));
    assert_quiet("never listed", &files);
    let mut files = example();
    files[0].adder = files[0].remover.clone();
    assert_quiet("both removed it", &files);
    // Cargo wants the exact key.
    let files = [
        root("Cargo.toml", &ROOT.replace("serde = \"1\"\n", "a-b = \"1\"\n")),
        member("m/Cargo.toml", "a_b.workspace = true\n"),
    ];
    let mut files = files.to_vec();
    files[0].remover = files[0].remover.replace("a-b = \"1\"\n", "");
    assert_quiet("other spelling", &files);
}

#[test]
fn quiet_without_an_inherited_use_in_the_merge() {
    let mut files = example();
    files[1].merged = Some(MEMBER.to_string());
    assert_quiet("use dropped", &files);
    let mut files = example();
    files[1].merged = Some(String::new());
    assert_quiet("member deleted", &files);
    for lines in [
        "log = \"0.4\"\n",
        "log = { workspace = false, version = \"0.4\" }\n",
        "[features]\nlog = []\n",
        "[dev_dependencies]\nlog.workspace = true\n",
        "# log.workspace = true\n",
    ] {
        assert_quiet(lines, &example_adding(lines));
    }
}

// ---------------------------------------------------------------- Odd texts

#[test]
fn odd_manifests_do_not_panic() {
    for text in [
        "", "\n", "[", "[]", "[[", "[[]]", "[[workspace]]", "]", "\"", "'", "=", "a", "a =",
        "a = {", "a = \"\\", "[workspace", "[workspace.]", "[workspace.dependencies",
        "[workspace.dependencies.]", "workspace = 1", "[workspace]\nmembers", "\u{e9} = \"",
        "[workspace.dependencies]\n\"\u{e9}\" = 1", "[\u{e9}]", "a = \"\"\"\n\"\"\"\n", "#",
        "[package]\nworkspace", "[dependencies]\nlog.workspace", "a = 1 # \u{e9}",
    ] {
        for (which, slot) in [0, 1].into_iter().flat_map(|w| (0..4).map(move |s| (w, s))) {
            for prefix in ["", ROOT, MEMBER] {
                let mut files = example();
                files[0].merged = Some(files[0].remover.clone());
                files[1].merged = Some(files[1].adder.clone());
                let f = &mut files[which];
                let odd = format!("{prefix}{text}");
                match slot {
                    0 => f.base = odd,
                    1 => f.remover = odd,
                    2 => f.adder = odd,
                    _ => f.merged = Some(odd),
                }
                // Only that nothing panics: some of these are valid.
                run(text, &files, None);
            }
        }
    }
}

#[test]
fn odd_members_do_not_panic() {
    for value in [
        "[\"\"]", "[\"/\"]", "[\".\"]", "[\"***\"]", "[\"**\"]", "[\"\u{e9}*\"]", "[,]", "[[]]",
        "[\"m\" \"m\"]", "[\"m\",,]", "{}", "1", "''", "[\"\\\\\"]", "[\"?\"]",
    ] {
        for key in ["members", "exclude"] {
            let text = ROOT.replace("members = [\"m\"]", &format!("{key} = {value}"));
            run(value, &example_in(&text, "m/Cargo.toml"), None);
        }
    }
}
