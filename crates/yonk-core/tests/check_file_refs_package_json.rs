//! New `bin`, `main`, `module`, `types` and `exports` paths in a
//! `package.json` that name a file the other side moved or deleted (bead
//! yonk-1lp83.191). `check_file_refs.rs` has the other uses.
use std::cell::RefCell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

const JS: &str = "console.log(1)\nconsole.log(2)\n";
const PKG: &str = "package.json";

/// One file: its path, and its text in base, on the side that removes the
/// script and on the side that adds the use (`""`: no such file).
#[derive(Clone)]
struct File {
    path: String,
    base: String,
    remover: String,
    adder: String,
}

fn file(path: &str, base: &str, remover: &str, adder: &str) -> File {
    let [path, base, remover, adder] = [path, base, remover, adder].map(str::to_string);
    File {
        path,
        base,
        remover,
        adder,
    }
}

/// A file only the removing side changed.
fn removed(path: &str, base: &str, remover: &str) -> File {
    file(path, base, remover, base)
}

/// A file only the adding side changed.
fn added(path: &str, base: &str, adder: &str) -> File {
    file(path, base, base, adder)
}

/// A `package.json` with `fields` after its name and version.
fn package(fields: &str) -> String {
    let comma = if fields.is_empty() { "" } else { ",\n  " };
    format!("{{\n  \"name\": \"p\",\n  \"version\": \"1.0.0\"{comma}{fields}\n}}\n")
}

/// The move of `old` to `new` (`""`: its deletion).
fn moved(old: &str, new: &str) -> Vec<File> {
    let mut files = vec![removed(old, JS, "")];
    if !new.is_empty() {
        files.push(removed(new, "", JS));
    }
    files
}

/// `old` moved to `new`, and `fields` added to the root's `package.json`.
fn moved_and(old: &str, new: &str, fields: &str) -> Vec<File> {
    let mut files = moved(old, new);
    files.push(added(PKG, &package(""), &package(fields)));
    files
}

/// The repository's unchanged files, recording what is read.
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

fn run_as(name: &str, files: &[File], repo: Option<&Repo>, remover: MergeSide) -> Vec<Finding> {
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
            let m = merge_lines(&f.base, ours, theirs, &Labels::default());
            assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
            m.text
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
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
}

/// The findings with the removing side as ours, then as theirs.
fn run(name: &str, files: &[File], repo: Option<&Repo>) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|r| (r, run_as(name, files, repo, r)))
}

/// Asserts that both side orders give exactly the one finding, with and
/// without a repository. `yonk check` exits 2 for every kind but
/// `BothEdited`.
fn assert_found(name: &str, files: &[File], path: &str, symbol: &str, change: &str, line: &str) {
    let repo = Repo::new(&[]);
    for repo in [None, Some(&repo)] {
        for (remover, found) in run(name, files, repo) {
            let (x, y) = match remover {
                MergeSide::Ours => ("ours", "theirs"),
                MergeSide::Theirs => ("theirs", "ours"),
            };
            let want = Finding {
                path: Some(path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: symbol.to_string(),
                side: Some(remover),
                message: format!("{x} {change}, but {y} added {line}"),
            };
            assert_eq!(found, [want], "{name}, {remover:?} removes");
        }
    }
}

fn assert_quiet(name: &str, files: &[File]) {
    let repo = Repo::new(&[]);
    for repo in [None, Some(&repo)] {
        for (remover, found) in run(name, files, repo) {
            assert_eq!(found, [], "{name}, {remover:?} removes");
        }
    }
}

/// Asserts that `fields` is reported with `line` when `old` moves to `new`.
fn assert_moved(fields: &str, old: &str, new: &str, line: &str) {
    let change = match new {
        "" => format!("deleted `{old}`"),
        _ => format!("moved `{old}` to `{new}`"),
    };
    assert_found(fields, &moved_and(old, new, fields), PKG, old, &change, line);
}

/// A repository whose unchanged files are `repo`.
fn assert_quiet_in(name: &str, files: &[File], repo: &[(&str, &str)]) {
    for (remover, found) in run(name, files, Some(&Repo::new(repo))) {
        assert_eq!(found, [], "{name}, {remover:?} removes");
    }
}

#[test]
fn reports_the_beads_example() {
    let files = moved_and("cli.js", "src/cli.js", r#""bin": "cli.js""#);
    assert_moved(r#""bin": "cli.js""#, "cli.js", "src/cli.js", r#"`"bin": "cli.js"` (line 4)"#);
    assert_eq!(
        run_as("bin", &files, None, MergeSide::Ours)[0].message,
        "ours moved `cli.js` to `src/cli.js`, but theirs added `\"bin\": \"cli.js\"` (line 4)"
    );
}

#[test]
fn reports_every_field() {
    for (fields, old, line) in [
        (r#""bin": {"p": "cli.js"}"#, "cli.js", r#"`"p": "cli.js"` (line 4)"#),
        (r#""bin": "./cli.js""#, "cli.js", r#"`"bin": "./cli.js"` (line 4)"#),
        (r#""main": "cli.js""#, "cli.js", r#"`"main": "cli.js"` (line 4)"#),
        (r#""module": "cli.mjs""#, "cli.mjs", r#"`"module": "cli.mjs"` (line 4)"#),
        (r#""types": "a.d.ts""#, "a.d.ts", r#"`"types": "a.d.ts"` (line 4)"#),
        (r#""exports": "./cli.js""#, "cli.js", r#"`"exports": "./cli.js"` (line 4)"#),
        (
            "\"exports\": {\n    \"./x\": \"./cli.js\"\n  }",
            "cli.js",
            r#"`"./x": "./cli.js"` (line 5)"#,
        ),
        (
            "\"exports\": {\n    \".\": {\n      \"import\": \"./cli.js\"\n    }\n  }",
            "cli.js",
            r#"`"import": "./cli.js"` (line 6)"#,
        ),
        (r#""main": "lib/main""#, "lib/main.js", r#"`"main": "lib/main"` (line 4)"#),
        (r#""main": "lib""#, "lib/index.js", r#"`"main": "lib"` (line 4)"#),
        (r#""bin": "src/@a/b+c.js""#, "src/@a/b+c.js", r#"`"bin": "src/@a/b+c.js"` (line 4)"#),
    ] {
        assert_moved(fields, old, "other/new.js", line);
        assert_moved(fields, old, "", line);
    }
}

#[test]
fn reports_in_other_layouts() {
    let change = "moved `packages/a/cli.js` to `packages/a/src/cli.js`";
    let line = r#"`"bin": "cli.js"` (line 4)"#;
    let (path, new) = ("packages/a/package.json", package(r#""bin": "cli.js""#));
    let mut files = moved("packages/a/cli.js", "packages/a/src/cli.js");
    files.push(added(path, &package(""), &new));
    assert_found("nested", &files, path, "packages/a/cli.js", change, line);

    let change = "moved `cli.js` to `src/cli.js`";
    for (name, base, adder, line) in [
        ("one line", r#"{"name":"p"}"#.to_string(), r#"{"name":"p","bin":"cli.js"}"#.to_string(), 1),
        ("new file", String::new(), package(r#""bin": "cli.js""#), 4),
        ("byte order mark", format!("\u{feff}{}", package("")), format!("\u{feff}{new}"), 4),
        ("CRLF", package("").replace('\n', "\r\n"), new.replace('\n', "\r\n"), 4),
    ] {
        let mut files = moved("cli.js", "src/cli.js");
        files.push(added(PKG, &base, &adder));
        let line = format!(r#"`"bin": "cli.js"` (line {line})"#);
        assert_found(name, &files, PKG, "cli.js", change, &line);
    }
}

/// One finding for a file, on the use that surely needs it.
#[test]
fn reports_a_file_once() {
    let fields = "\"main\": \"cli.js\",\n  \"bin\": \"cli.js\"";
    assert_moved(fields, "cli.js", "src/cli.js", r#"`"bin": "cli.js"` (line 5)"#);
    // The `main` has a fallback, the `bin` has none.
    let files = moved_and("cli.js", "src/cli.js", fields);
    for (_, found) in run("fallback", &files, Some(&Repo::new(&[("index.js", JS)]))) {
        assert_eq!(found.len(), 1);
    }
}

/// The remover moved the file with the `main` that base has.
#[test]
fn reports_a_new_use_beside_an_updated_one() {
    let package = |main: &str, bin: &str| {
        format!("{{\n  \"main\": \"{main}\",\n  \"name\": \"p\",\n  \"version\": \"1\",\n  \"a\": 1{bin}\n}}\n")
    };
    let mut files = moved("cli.js", "src/cli.js");
    let base = package("cli.js", "");
    let adder = package("cli.js", ",\n  \"bin\": \"cli.js\"");
    files.push(file(PKG, &base, &package("src/cli.js", ""), &adder));
    let change = "moved `cli.js` to `src/cli.js`";
    assert_found("updated", &files, PKG, "cli.js", change, r#"`"bin": "cli.js"` (line 6)"#);
}

#[test]
fn ignores_a_path_in_no_version_or_with_a_star() {
    for fields in [
        r#""bin": "dist/x.js""#,
        r#""main": "dist/x""#,
        r#""exports": "./src/*.js""#,
        r#""exports": {"./*": "./*.js"}"#,
        r#""bin": "*.js""#,
    ] {
        assert_quiet(fields, &moved_and("cli.js", "src/cli.js", fields));
    }
}

#[test]
fn ignores_a_main_that_still_finds_a_file() {
    let fields = r#""main": "lib/main""#;
    let files = moved_and("lib/main.js", "src/main.js", fields);
    for left in ["lib/main.json", "lib/main/index.js", "lib/main.ts", "lib/main.mjs", "index.js"] {
        assert_quiet_in(left, &files, &[(left, "{}")]);
        let mut files = files.clone();
        files.push(file(left, "1\n", "1\n", "2\n"));
        assert_quiet(left, &files);
    }
    let files = moved_and("cli.js", "src/cli.js", r#""main": "cli.js""#);
    assert_quiet_in("index.js", &files, &[("index.js", JS)]);
    let files = moved_and("a.d.ts", "src/a.d.ts", r#""types": "a.d.ts""#);
    assert_quiet_in("index.d.ts", &files, &[("index.d.ts", JS)]);
}

#[test]
fn ignores_doubtful_paths() {
    for fields in [
        r#""bin": ["cli.js"]"#,
        r#""bin": {"p": {"q": "cli.js"}}"#,
        r#""main": ["cli.js"]"#,
        r#""main": {"a": "cli.js"}"#,
        r#""exports": ["./cli.js"]"#,
        r#""exports": {".": ["./cli.js", "./b.js"]}"#,
        r#""exports": "cli.js""#,
        r#""bin": "/cli.js""#,
        r#""bin": "cli.js/""#,
        r#""bin": "../cli.js""#,
        r#""bin": "src/../cli.js""#,
        r#""bin": "./cli\u002ejs""#,
        r#""bin": "cli%2ejs""#,
        r#""bin": "cli.js ""#,
        r#""bin": """#,
        r#""main": ".""#,
        r#""module": "cli""#,
        r#""types": "cli""#,
        r#""typings": "cli.js""#,
        r#""browser": "cli.js""#,
        r#""browser": {"./a.js": "./cli.js"}"#,
        r##""imports": {"#a": "./cli.js"}"##,
        r#""files": ["cli.js"]"#,
        r#""name2": "cli.js""#,
    ] {
        assert_quiet(fields, &moved_and("cli.js", "src/cli.js", fields));
    }
}

#[test]
fn ignores_likely_build_output() {
    for (old, new) in [
        ("cli.js", "cli.ts"),
        ("cli.js", "src/cli.ts"),
        ("a.d.ts", "a.ts"),
        ("a.d.mts", "src/a.mts"),
        ("dist/cli.js", ""),
        ("lib/esm/cli.js", ""),
    ] {
        let fields = format!(r#""bin": "{old}""#);
        assert_quiet(&fields, &moved_and(old, new, &fields));
    }
    // An unchanged source beside it.
    let files = moved_and("cli.js", "", r#""bin": "cli.js""#);
    assert_quiet_in("source", &files, &[("cli.ts", JS)]);
    // A declaration made from a script.
    let mut files = moved_and("a.d.ts", "", r#""types": "a.d.ts""#);
    files.push(removed("src/a.js", "1\n", "2\n"));
    assert_quiet("declaration", &files);
    // A side that stopped tracking the file.
    let mut files = moved_and("cli.js", "", r#""bin": "cli.js""#);
    files.push(removed(".gitignore", "a\n", "a\ncli.js\n"));
    assert_quiet("ignored", &files);
    // A moved file is no build output, wherever it was.
    let line = r#"`"bin": "dist/cli.js"` (line 4)"#;
    assert_moved(r#""bin": "dist/cli.js""#, "dist/cli.js", "src/cli.js", line);
}

#[test]
fn ignores_what_is_not_broken_by_both_sides() {
    let [none, bin, main] = ["", r#""bin": "cli.js""#, r#""main": "cli""#].map(package);
    let more = package("\"bin\": \"cli.js\",\n  \"a\": 1");
    let object = package(r#""bin": {"p": "cli.js"}"#);
    let doubtful = package("\"browser\": \"cli.js\",\n  \"a\": 1");
    let renamed = package("\"module\": \"cli.js\",\n  \"a\": 1");
    for (name, user) in [
        ("in base", added(PKG, &bin, &more)),
        ("same side", removed(PKG, &none, &bin)),
        ("both added it", file(PKG, &none, &bin, &bin)),
        ("string to object", added(PKG, &bin, &object)),
        ("doubtful in base", added(PKG, &doubtful, &renamed)),
        ("base can't be read", added(PKG, "{\n", &bin)),
    ] {
        let mut files = moved("cli.js", "src/cli.js");
        files.push(user);
        assert_quiet(name, &files);
    }
    // The remover still has a use, here or in another package.
    let both = |main: &str, bin: &str| format!("{{\n{main}  \"a\": 1,\n  \"b\": 2,\n  \"c\": 3{bin}\n}}\n");
    let old = both("  \"main\": \"cli\",\n", "");
    let changed = both("  \"main\": \"cli\",\n  \"d\": 4,\n", "");
    let new = both("  \"main\": \"cli\",\n", ",\n  \"bin\": \"cli.js\"");
    let mut files = moved("cli.js", "src/cli.js");
    files.push(file(PKG, &old, &changed, &new));
    assert_quiet("still used", &files);
    let mut files = moved("a/cli.js", "a/src/cli.js");
    files.push(added("a/package.json", &none, &bin));
    files.push(removed(PKG, &none, &package(r#""bin": "a/cli.js""#)));
    assert_quiet("used by another package", &files);
    // Nothing to lose: both deleted it, no side did, or base lacks it.
    for (name, script) in [
        ("both deleted", Some(file("cli.js", JS, "", ""))),
        ("not deleted", Some(removed("cli.js", JS, "1\n"))),
        ("not in base", None),
    ] {
        for text in [&bin, &main] {
            let mut files = vec![added(PKG, &none, text)];
            files.extend(script.clone());
            assert_quiet(name, &files);
        }
    }
    // Something is at the path after all.
    let mut files = moved_and("cli.js", "", r#""bin": "cli.js""#);
    files.push(removed("cli.js/a.js", "", "1\n"));
    assert_quiet("directory", &files);
}

/// A finding is what asks the repository for the file, so without a lost file
/// or a new use of it nothing does.
#[test]
fn reads_the_repository_only_for_a_finding() {
    let used = r#""bin": "cli.js""#;
    let kept = [added(PKG, &package(""), &package(used))];
    let other = moved_and("cli.js", "src/cli.js", r#""bin": "tools/other.js""#);
    let reads = |repo: &Repo, path: &str| repo.reads.borrow().iter().flatten().any(|p| p == path);
    for (name, files) in [("nothing deleted", &kept[..]), ("no use added", &other)] {
        let repo = Repo::new(&[]);
        run(name, files, Some(&repo));
        assert!(!reads(&repo, "cli.js"), "{name}: {:?}", repo.reads);
    }
    // Ours still has the file, so it was emptied, not deleted.
    let files = moved_and("cli.js", "src/cli.js", used);
    let repo = Repo::new(&[("cli.js", "")]);
    assert_eq!(run_as("emptied", &files, Some(&repo), MergeSide::Ours), []);
    assert!(reads(&repo, "cli.js"));
}

#[test]
fn survives_odd_texts() {
    let whole = package(
        "\"bin\": {\"p\u{e9}\": \"./cli.js\"},\n  \"main\": \"cli\",\n  \"exports\": \
         {\".\": [{\"import\": \"./cli.js\"}, null]}",
    );
    let mut texts: Vec<String> = whole.char_indices().map(|(i, _)| whole[..i].to_string()).collect();
    texts.extend(["\u{feff}", "[]", "null", "1", "\"cli.js\""].map(str::to_string));
    texts.push(package("\"bin\": 1,\n  \"main\": 2,\n  \"types\": true,\n  \"exports\": 3"));
    let deep = format!("{}\"./cli.js\"{}", "{\"a\":".repeat(200), "}".repeat(200));
    texts.push(package(&format!("\"exports\": {deep}")));
    for text in &texts {
        for user in [added(PKG, "", text), added(PKG, text, &whole)] {
            let mut files = moved("cli.js", "src/cli.js");
            files.push(user);
            run("odd", &files, None);
        }
    }
}
