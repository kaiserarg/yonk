//! A Go name one side moved to another package, and a use of it through the
//! old package the other side adds (bead yonk-1lp83.25; grafana 7e0f33dc5 and
//! 46c8a51c7).
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
    MAX_FILE_BYTES,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that moves the name
/// and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    moved: String,
    used: String,
}

fn file(path: &'static str, base: &str, moved: &str, used: &str) -> File {
    File {
        path,
        base: base.to_string(),
        moved: moved.to_string(),
        used: used.to_string(),
    }
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

const TYPE: &str = "type GroupDelta struct{}";
const USE: &str = "func g(d *rulestore.GroupDelta) {}";
const API: &str = "package api

import rulestore \"example.com/m/store\"

func f(s *rulestore.Store) {}
";

fn go_mod() -> File {
    same("go.mod", "module example.com/m\n\ngo 1.22\n")
}

/// `store/deltas.go`, which has `decl` in base and `left` once it moved.
fn store(decl: &str, left: &str) -> File {
    let text = |decl: &str| format!("package store\n\ntype Store struct{{}}\n\n{decl}\n");
    file("store/deltas.go", &text(decl), &text(left), &text(decl))
}

/// `models/deltas.go`, which gains `decl`.
fn models(decl: &str) -> File {
    let base = "package models\n\ntype Rule struct{}\n";
    let moved = format!("{base}\n{decl}\n");
    file("models/deltas.go", base, &moved, base)
}

/// A file with the text `base`, to which `added` is added.
fn user(path: &'static str, base: &str, added: &str) -> File {
    file(path, base, base, &format!("{base}\n{added}\n"))
}

/// The bead's case, with `api/api.go` gaining `added`.
fn bead(added: &str) -> Vec<File> {
    vec![
        go_mod(),
        store(TYPE, ""),
        models(TYPE),
        user("api/api.go", API, added),
    ]
}

/// The bead's case and one more file.
fn bead_and(extra: File) -> Vec<File> {
    let mut files = bead(USE);
    files.push(extra);
    files
}

/// The bead's case with one file replaced.
fn bead_with(at: usize, f: File) -> Vec<File> {
    let mut files = bead(USE);
    files[at] = f;
    files
}

/// Git's merged texts, clean, the same in both side orders and parseable.
fn merged(name: &str, files: &[File]) -> Vec<String> {
    let merge = |f: &File, ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    files
        .iter()
        .map(|f| {
            let text = merge(f, &f.moved, &f.used);
            assert_eq!(text, merge(f, &f.used, &f.moved), "{name}");
            if f.path.ends_with(".go") && text.len() <= MAX_FILE_BYTES {
                let lang = Language::from_path(Path::new(f.path)).unwrap();
                for src in [&f.base, &f.moved, &f.used, &text] {
                    let parsed = parse_entities(lang, src);
                    assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
                }
            }
            text
        })
        .collect()
}

/// Every finding, of any kind, when `side` moves the name.
fn findings(
    files: &[File],
    merged: &[String],
    side: MergeSide,
    repo: Option<&dyn RepoFiles>,
) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.moved, &f.used),
                MergeSide::Theirs => (&f.used, &f.moved),
            };
            FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
}

fn want(path: &str, symbol: &str, local: &str, side: MergeSide) -> Finding {
    let (mover, user) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::BrokenReference,
        symbol: symbol.to_string(),
        side: Some(side),
        message: format!(
            "{mover} moved `{symbol}` out of package `store`, but {user} added a use of \
             `{local}.{symbol}`"
        ),
    }
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Exactly one finding in both side orders.
fn assert_found(name: &str, files: &[File], path: &str, symbol: &str, local: &str) {
    let merged = merged(name, files);
    for side in SIDES {
        assert_eq!(
            findings(files, &merged, side, None),
            [want(path, symbol, local, side)],
            "{name} ({side:?})"
        );
    }
}

fn not_found(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        let merged = merged(name, &files);
        for side in SIDES {
            let found = findings(&files, &merged, side, None);
            assert_eq!(found, [], "{name} ({side:?})");
        }
    }
}

#[test]
fn the_beads_case_is_reported_once() {
    let files = bead(USE);
    assert_found("bead", &files, "api/api.go", "GroupDelta", "rulestore");
    let merged = merged("bead", &files);
    assert_eq!(
        findings(&files, &merged, MergeSide::Theirs, None)[0].message,
        "theirs moved `GroupDelta` out of package `store`, but ours added a use of \
         `rulestore.GroupDelta`"
    );
}

#[test]
fn several_uses_in_a_file_are_one_finding() {
    let added = format!("{USE}\n\nvar d = rulestore.GroupDelta{{}}");
    let files = bead(&added);
    assert_found("two uses", &files, "api/api.go", "GroupDelta", "rulestore");
}

/// A parameter is in scope only in the body, so its type is the package's.
#[test]
fn a_parameter_named_like_the_package_does_not_hide_its_own_type() {
    let files = bead("func g(rulestore *rulestore.GroupDelta) {}");
    assert_found("own type", &files, "api/api.go", "GroupDelta", "rulestore");
}

#[test]
fn an_import_without_an_alias_is_reported() {
    let api = API.replace("rulestore \"", "\"").replace("rulestore", "store");
    let api = user("api/api.go", &api, "func g(d *store.GroupDelta) {}");
    let files = bead_with(3, api);
    assert_found("no alias", &files, "api/api.go", "GroupDelta", "store");
}

#[test]
fn a_use_in_a_new_file_is_reported() {
    let new = format!("{API}\n{USE}\n");
    let files = bead_with(3, file("api/new.go", "", "", &new));
    assert_found("new file", &files, "api/new.go", "GroupDelta", "rulestore");
}

#[test]
fn a_use_in_a_test_file_is_reported() {
    let files = bead_with(3, user("api/api_test.go", API, USE));
    assert_found("test", &files, "api/api_test.go", "GroupDelta", "rulestore");
}

/// `--no-renames` shows a renamed file as one removed and one added.
#[test]
fn a_whole_file_that_moved_is_reported() {
    let old = format!("package store\n\n{TYPE}\n");
    let new = format!("package models\n\n{TYPE}\n");
    let files = [
        go_mod(),
        file("store/deltas.go", &old, "", &old),
        same("store/store.go", "package store\n\ntype Store struct{}\n"),
        file("models/deltas.go", "", &new, ""),
        user("api/api.go", API, USE),
    ];
    assert_found("file", &files, "api/api.go", "GroupDelta", "rulestore");
}

#[test]
fn every_kind_of_declaration_is_reported() {
    let cases = [
        ("func", "func F() {}", "", "func g() { rulestore.F() }", "F"),
        (
            "grouped type",
            "type (\n\tKeep struct{}\n\tGroupDelta struct{}\n)",
            "type (\n\tKeep struct{}\n)",
            USE,
            "GroupDelta",
        ),
        ("var", "var F = 1", "", "var g = rulestore.F", "F"),
        (
            "grouped const",
            "const (\n\tE = 1\n\tF = 2\n)",
            "const (\n\tE = 1\n)",
            "var g = rulestore.F",
            "F",
        ),
        (
            "grouped var",
            "var (\n\tE = 1\n\tF = 2\n)",
            "var (\n\tE = 1\n)",
            "var g = rulestore.F",
            "F",
        ),
    ];
    for (name, decl, left, added, symbol) in cases {
        let gained = match symbol {
            "F" if name != "func" => "const F = 1",
            "F" => decl,
            _ => TYPE,
        };
        let files = [
            go_mod(),
            store(decl, left),
            models(gained),
            user("api/api.go", API, added),
        ];
        assert_found(name, &files, "api/api.go", symbol, "rulestore");
    }
}

/// The repository's unchanged files.
struct Repo(Vec<(&'static str, &'static str)>);

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| self.0.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

#[test]
fn an_unchanged_go_mod_is_read_from_the_repository() {
    let files = &bead(USE)[1..];
    let merged = merged("repo", files);
    let root = ("go.mod", "module example.com/m\n");
    let nested = ("api/go.mod", "module example.com/m/api\n");
    for side in SIDES {
        let found = |repo: Repo| findings(files, &merged, side, Some(&repo));
        let want = want("api/api.go", "GroupDelta", "rulestore", side);
        assert_eq!(found(Repo(vec![root])), [want]);
        assert_eq!(found(Repo(vec![root, nested])), []);
        assert_eq!(found(Repo(vec![])), []);
    }
}

#[test]
fn a_package_that_keeps_the_name_is_not_reported() {
    let import = "import \"example.com/m/models\"\n\n";
    let alias = |left: &str| {
        let mut f = store(TYPE, left);
        f.moved = f.moved.replacen("type Store", &format!("{import}type Store"), 1);
        f
    };
    not_found(vec![
        ("alias", bead_with(1, alias("type GroupDelta = models.GroupDelta"))),
        (
            "grouped alias",
            bead_with(1, alias("type (\n\tGroupDelta = models.GroupDelta\n)")),
        ),
        (
            "alias in another file",
            bead_and(file(
                "store/alias.go",
                "",
                &format!("package store\n\n{import}type GroupDelta = models.GroupDelta\n"),
                "",
            )),
        ),
        (
            "moved within the package",
            bead_and(file(
                "store/other.go",
                "",
                &format!("package store\n\n{TYPE}\n"),
                "",
            )),
        ),
    ]);
}

#[test]
fn a_local_with_the_packages_name_is_not_reported() {
    let uses = [
        ("parameter", "func g(rulestore T) { _ = rulestore.GroupDelta }"),
        (
            "variable",
            "func g(t T) {\n\trulestore := t\n\t_ = rulestore.GroupDelta\n}",
        ),
        (
            "var",
            "func g() {\n\tvar rulestore T\n\t_ = rulestore.GroupDelta\n}",
        ),
        (
            "loop variable",
            "func g(ts []T) {\n\tfor _, rulestore := range ts {\n\t\t_ = rulestore.GroupDelta\n\t}\n}",
        ),
    ];
    let with = |used: &str| bead(&format!("type T struct{{ GroupDelta int }}\n\n{used}"));
    not_found(uses.map(|(name, used)| (name, with(used))).to_vec());
    // The package is visible again after the function.
    let files = with(&format!("{}\n\n{USE}", uses[0].1));
    assert_found("both", &files, "api/api.go", "GroupDelta", "rulestore");
}

#[test]
fn a_declaration_in_a_constrained_file_is_not_reported() {
    let tagged = |tag: &str| format!("{tag}\n\npackage store\n\n{TYPE}\n");
    let at = |path: &'static str| {
        let mut f = store(TYPE, "");
        f.path = path;
        f
    };
    let mut lost_with_tag = store(TYPE, "");
    for text in [
        &mut lost_with_tag.base,
        &mut lost_with_tag.moved,
        &mut lost_with_tag.used,
    ] {
        text.insert_str(0, "//go:build linux\n\n");
    }
    let cgo = |import: &str| {
        let mut f = store(TYPE, "");
        for text in [&mut f.base, &mut f.moved, &mut f.used] {
            *text = text.replacen("type Store", &format!("{import}\n\ntype Store"), 1);
        }
        f
    };
    not_found(vec![
        ("cgo", bead_with(1, cgo("import \"C\""))),
        (
            "cgo in a group",
            bead_with(1, cgo("import (\n\t\"C\"\n\t\"fmt\"\n)")),
        ),
        (
            "cgo in a group, with a comment",
            bead_with(1, cgo("import (\n\t\"C\" // cgo\n\t\"fmt\"\n)")),
        ),
        (
            "cgo in a group on one line",
            bead_with(1, cgo("import (\"C\")")),
        ),
        (
            "go:build",
            bead_and(same("store/tagged.go", &tagged("//go:build linux"))),
        ),
        (
            "+build",
            bead_and(same("store/tagged.go", &tagged("// +build linux"))),
        ),
        ("file name", bead_and(same("store/x_linux.go", &tagged("")))),
        ("moved out of a tagged file", bead_with(1, lost_with_tag)),
        (
            "moved out of a platform's file",
            bead_with(1, at("store/x_windows.go")),
        ),
        (
            "use in a tagged file",
            bead_with(
                3,
                user("api/api.go", &format!("//go:build linux\n\n{API}"), USE),
            ),
        ),
        (
            "use in a `_` directory",
            bead_with(3, user("_examples/api.go", API, USE)),
        ),
        (
            "use in a `.` directory",
            bead_with(3, user(".tools/api.go", API, USE)),
        ),
    ]);
}

#[test]
fn a_package_the_merge_does_not_fully_show_is_not_reported() {
    let huge = format!(
        "package store\n\n{TYPE}\n\n//{}\n",
        "x".repeat(MAX_FILE_BYTES)
    );
    not_found(vec![
        ("declaration never shown", bead_with(1, store("", ""))),
        (
            "the package still uses it",
            bead_and(same(
                "store/use.go",
                "package store\n\nfunc h(d GroupDelta) {}\n",
            )),
        ),
        ("oversized file", bead_and(same("store/huge.go", &huge))),
    ]);
}

#[test]
fn an_uncertain_module_is_not_reported() {
    let nested = same("api/go.mod", "module example.com/m/api\n");
    let other = API.replace("example.com/m/store", "example.com/other/store");
    not_found(vec![
        ("no go.mod", bead(USE)[1..].to_vec()),
        (
            "another module's package",
            bead_with(3, user("api/api.go", &other, USE)),
        ),
        ("use in a nested module", bead_and(nested)),
    ]);
}

/// The moving side switched a use of base to the new package, and the merge
/// was resolved to the old one: the other side added nothing.
#[test]
fn a_use_of_base_that_the_merge_kept_is_not_reported() {
    let old = format!("{API}\n{USE}\n");
    let switched = old
        .replace("import rulestore \"example.com/m/store\"", "import (\n\t\"example.com/m/models\"\n\trulestore \"example.com/m/store\"\n)")
        .replace("rulestore.GroupDelta", "models.GroupDelta");
    let files = |used: &str| bead_with(3, file("api/api.go", &old, &switched, used));
    let texts = |files: &[File], api: &str| {
        let mut texts = merged("kept", &files[..3]);
        texts.push(api.to_string());
        texts
    };
    let kept = files(&old);
    // The control: one more use than base is an added one.
    let more = format!("{old}\nvar more rulestore.GroupDelta\n");
    let added = files(&more);
    for side in SIDES {
        assert_eq!(findings(&kept, &texts(&kept, &old), side, None), []);
        assert_eq!(
            findings(&added, &texts(&added, &more), side, None),
            [want("api/api.go", "GroupDelta", "rulestore", side)]
        );
    }
}

#[test]
fn a_merge_with_conflict_markers_is_not_reported() {
    let files = bead(USE);
    let mut texts = merged("conflict", &files);
    // The control: without the markers it is reported.
    for side in SIDES {
        let want = want("api/api.go", "GroupDelta", "rulestore", side);
        assert_eq!(findings(&files, &texts, side, None), [want]);
    }
    texts[3] = format!("{API}\n<<<<<<< ours\n{USE}\n=======\nfunc h() {{}}\n>>>>>>> theirs\n");
    for side in SIDES {
        assert_eq!(findings(&files, &texts, side, None), [], "{side:?}");
    }
}

/// A field of the old package with the name; only a key of it is uncertain.
const FIELD: &str = "package store\n\ntype K struct{ GroupDelta int }\n";

#[test]
fn a_field_with_the_name_in_the_old_package_does_not_hide_the_move() {
    let files = bead_and(same("store/key.go", FIELD));
    assert_found("field", &files, "api/api.go", "GroupDelta", "rulestore");
}

#[test]
fn other_uncertain_moves_are_not_reported() {
    let method = "func (Store) GroupDelta() {}";
    let old_use = format!("{API}\n{USE}\n").replace("func g", "func old");
    let switched = "package api

import \"example.com/m/models\"

func g(d *models.GroupDelta) {}
";
    not_found(vec![
        (
            "the moving side still uses it",
            bead_and(same("cmd/old.go", &old_use)),
        ),
        (
            "a method",
            vec![
                go_mod(),
                store(method, ""),
                models("func (Rule) GroupDelta() {}"),
                user("api/api.go", API, "func g(s T) { s.GroupDelta() }"),
            ],
        ),
        (
            "the use is of the new package",
            bead_with(3, file("api/new.go", "", "", switched)),
        ),
        (
            "a struct key, which could be a constant's",
            bead_and(same("store/key.go", &format!("{FIELD}\nvar k = K{{GroupDelta: 1}}\n"))),
        ),
        (
            "two package names",
            bead_and(same("store/gen.go", "package gen\n")),
        ),
        (
            "the new package had it before",
            bead_with(
                2,
                same("models/deltas.go", &format!("package models\n\n{TYPE}\n")),
            ),
        ),
    ]);
}
