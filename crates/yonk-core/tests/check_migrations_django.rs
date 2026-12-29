//! Two Django migrations that both sides added on the same parent (bead
//! yonk-m51lv). Git merges two new files clean; Django then refuses to run.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind};
use yonk_core::{parse::parse_entities, Language};

/// A path and its base, ours, theirs and merged text; "" where it is absent.
type File = (String, [String; 4]);

const A: &str = "app/migrations/0002_a.py";
const B: &str = "app/migrations/0002_b.py";
const INITIAL: &str = r#"("app", "0001_initial")"#;

/// A migration with this `dependencies` list and these further class lines.
fn migration_with(dependencies: &str, extra: &str) -> String {
    format!(
        "from django.db import migrations\n\n\nclass Migration(migrations.Migration):\n    \
         dependencies = {dependencies}\n    operations = []\n{extra}"
    )
}

fn migration(dependencies: &str) -> String {
    migration_with(&format!("[{dependencies}]"), "")
}

fn file(path: &str, versions: [&str; 4]) -> File {
    (path.to_string(), versions.map(str::to_string))
}

fn ours(path: &str, text: &str) -> File {
    file(path, ["", text, "", text])
}

fn theirs(path: &str, text: &str) -> File {
    file(path, ["", "", text, text])
}

/// Added by the merge itself.
fn merged_only(path: &str, text: &str) -> File {
    file(path, ["", "", "", text])
}

/// The bead's example: `0002_a` from ours, `0002_b` from theirs.
fn siblings() -> Vec<File> {
    vec![
        ours(A, &migration(INITIAL)),
        theirs(B, &migration(INITIAL)),
    ]
}

fn siblings_and(file: File) -> Vec<File> {
    let mut files = siblings();
    files.push(file);
    files
}

fn findings(files: &[File]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|(path, [base, ours, theirs, merged])| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    check_merge(&versions)
}

fn swapped(files: &[File]) -> Vec<File> {
    files
        .iter()
        .cloned()
        .map(|(path, [base, ours, theirs, merged])| (path, [base, theirs, ours, merged]))
        .collect()
}

fn assert_parses(name: &str, files: &[File]) {
    for (path, versions) in files.iter().filter(|(p, _)| p.ends_with(".py")) {
        for text in versions.iter().filter(|t| !t.is_empty()) {
            assert!(
                parse_entities(Language::Python, text).is_ok(),
                "{name}: {path} does not parse:\n{text}"
            );
        }
    }
}

/// One finding, naming ours' leaf `a`, theirs' leaf `b` and the parent, in both
/// side orders.
fn reports(name: &str, files: &[File], a: &str, b: &str) {
    assert_parses(name, files);
    for (files, a, b) in [(files.to_vec(), a, b), (swapped(files), b, a)] {
        let want = Finding {
            path: Some(format!("app/migrations/{b}.py")),
            kind: FindingKind::DuplicateDefinition,
            symbol: "app.0001_initial".into(),
            side: None,
            message: format!(
                "both sides added a migration after `app.0001_initial`: `{a}` (ours) and `{b}` \
                 (theirs); Django stops with conflicting migrations until one depends on the other"
            ),
        };
        assert_eq!(findings(&files), [want], "{name}");
    }
}

fn silent_unparsed(name: &str, files: &[File]) {
    assert_eq!(findings(files), [], "{name}");
    assert_eq!(findings(&swapped(files)), [], "{name}, sides swapped");
}

fn silent(name: &str, files: &[File]) {
    assert_parses(name, files);
    silent_unparsed(name, files);
}

#[test]
fn two_leaf_migrations() {
    reports("the bead's example", &siblings(), "0002_a", "0002_b");
}

#[test]
fn other_shapes_that_clash() {
    let mut chain = siblings();
    chain.push(ours(
        "app/migrations/0003_c.py",
        &migration(r#"("app", "0002_a")"#),
    ));
    reports("a chain on one side", &chain, "0003_c", "0002_b");

    let auth = migration(&format!(
        "\n        (\"auth\", \"0001_initial\"),  # users\n        {INITIAL},\n    "
    ));
    reports(
        "another app's migration too",
        &[ours(A, &auth), theirs(B, &auth)],
        "0002_a",
        "0002_b",
    );

    let first = migration("");
    reports(
        "a parent both sides added",
        &siblings_and(file(
            "app/migrations/0001_initial.py",
            ["", &first, &first, &first],
        )),
        "0002_a",
        "0002_b",
    );
}

#[test]
fn a_merge_migration_joins_them() {
    let both = migration(r#"("app", "0002_a"), ("app", "0002_b")"#);
    let path = "app/migrations/0003_merge.py";
    silent("by the merge", &siblings_and(merged_only(path, &both)));
    silent("by one side", &siblings_and(ours(path, &both)));
}

#[test]
fn parents_that_were_already_leaves() {
    let on = |names: &[&str]| {
        let items: Vec<String> = names.iter().map(|n| format!("(\"app\", \"{n}\")")).collect();
        migration(&items.join(", "))
    };
    let (c, d) = ("app/migrations/0003_c.py", "app/migrations/0003_d.py");
    silent(
        "one each",
        &[ours(c, &on(&["0002_x"])), theirs(d, &on(&["0002_y"]))],
    );
    let both = on(&["0002_x", "0002_y"]);
    silent("both on both", &[ours(c, &both), theirs(d, &both)]);
}

#[test]
fn dependencies_that_cannot_be_read() {
    let list = format!("[{INITIAL}]");
    let texts = [
        (
            "run_before",
            migration_with(&list, "    run_before = [(\"app\", \"0002_a\")]\n"),
        ),
        (
            "replaces",
            migration_with(&list, "    replaces = [(\"app\", \"0002_a\")]\n"),
        ),
        (
            "swappable",
            migration(&format!(
                "migrations.swappable_dependency(settings.AUTH_USER_MODEL), {INITIAL}"
            )),
        ),
        ("a name", migration(&format!("{INITIAL}, LATEST"))),
        ("a name in a pair", migration(r#"(APP, "0001_initial")"#)),
        ("an f-string", migration(r#"("app", f"0001_initial")"#)),
        (
            "joined strings",
            migration(&format!(r#"{INITIAL}, ("app", "0002" "_a")"#)),
        ),
        ("an escape", migration(r#"("app", "0001\x5finitial")"#)),
        ("a splat", migration(&format!("{INITIAL}, *MORE"))),
        ("a sum", migration_with(&format!("{list} + MORE"), "")),
        (
            "changed later",
            migration_with(&list, "\n\nMigration.dependencies += MORE\n"),
        ),
        (
            "changed in the class",
            migration_with(&list, "    dependencies += MORE\n"),
        ),
    ];
    for (name, text) in &texts {
        silent(name, &[ours(A, &migration(INITIAL)), theirs(B, text)]);
    }
}

#[test]
fn classes_that_may_not_be_djangos() {
    let plain = migration(INITIAL);
    let texts = [
        (
            "another base",
            plain.replace("(migrations.Migration)", "(BaseMigration)"),
        ),
        (
            "two bases",
            plain.replace("(migrations.Migration)", "(Mixin, migrations.Migration)"),
        ),
        ("another package", plain.replace("django.db", "south.db")),
        (
            "another name imported",
            plain.replace("import migrations", "import models"),
        ),
        ("decorated", plain.replace("class ", "@patched\nclass ")),
        ("two classes", format!("{plain}\n\n{plain}")),
    ];
    for (name, text) in &texts {
        assert_ne!(*text, plain, "{name}");
        silent(name, &[ours(A, &migration(INITIAL)), theirs(B, text)]);
    }
}

#[test]
fn different_apps_never_clash() {
    let text = migration(INITIAL);
    silent(
        "two apps",
        &[ours(A, &text), theirs("shop/migrations/0002_b.py", &text)],
    );
    silent(
        "two directories named alike",
        &[ours(A, &text), theirs("old/app/migrations/0002_b.py", &text)],
    );
}

#[test]
fn one_side_only_or_broken_before() {
    let text = migration(INITIAL);
    silent("one file", &[ours(A, &text)]);
    silent("both files on one side", &[ours(A, &text), ours(B, &text)]);
    silent(
        "the same file on both sides",
        &[file(A, ["", &text, &text, &text])],
    );
    silent(
        "one side already has two leaves",
        &siblings_and(ours("app/migrations/0002_c.py", &text)),
    );
    let commented = format!("# Reviewed.\n{text}");
    silent(
        "the parent already had a child",
        &siblings_and(file(
            "app/migrations/0002_old.py",
            [&text, &commented, &text, &commented],
        )),
    );
}

#[test]
fn settled_or_changed_by_the_merge() {
    let first = migration("");
    silent(
        "the parent is gone",
        &siblings_and(file(
            "app/migrations/0001_initial.py",
            [&first, "", &first, ""],
        )),
    );
    silent(
        "the merge made one depend on the other",
        &[
            ours(A, &migration(INITIAL)),
            file(
                B,
                [
                    "",
                    "",
                    &migration(INITIAL),
                    &migration(r#"("app", "0002_a")"#),
                ],
            ),
        ],
    );
    silent_unparsed(
        "a merge migration that does not parse",
        &siblings_and(merged_only(
            "app/migrations/0003_merge.py",
            "class Migration(:\n    dependencies = [(\"app\", \"0002_a\"), (\"app\", \"0002_b\")\n",
        )),
    );
    silent(
        "a file in another language names one of them",
        &siblings_and(merged_only("tools/graph.lua", "join(\"0002_a\")\n")),
    );
}

#[test]
fn files_that_are_not_migrations_of_an_app() {
    let text = migration(INITIAL);
    for path in [
        "app/migrations/__init__.py",
        "app/migrations/_draft.py",
        "app/migrations/versions/x.py",
        "app/0002_b.py",
        "migrations/0002_b.py",
    ] {
        silent(path, &[ours(A, &text), theirs(path, &text)]);
    }
    silent(
        "no app directory",
        &[
            ours("migrations/0002_a.py", &text),
            theirs("migrations/0002_b.py", &text),
        ],
    );
}
