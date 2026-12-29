//! Bead yonk-1lp83.381: one side renames or removes a feature of the crate in
//! `y`, the other adds `liby = { path = "../y", features = ["fast"] }` to
//! another manifest. The merge is clean and cargo finds no `liby` with that
//! feature. Every case runs with the removal on either side.

use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const ROOT: &str = "Cargo.toml";
const USER: &str = "a/Cargo.toml";
const TARGET: &str = "y/Cargo.toml";

const WORKSPACE: &str = "[workspace]\nmembers = [\"a\", \"y\"]\nresolver = \"2\"\n";
const A: &str = "[package]\nname = \"a\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const Y: &str = "[package]\nname = \"liby\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const FAST: &str = "\n[features]\nfast = []\n";
const QUICK: &str = "\n[features]\nquick = []\n";
const USE: &str = "\n[dependencies]\nliby = { path = \"../y\", features = [\"fast\"] }\n";

const RENAMED: &str = "{R} renamed the feature `fast` to `quick` in y/Cargo.toml, \
    but {A} added it to the dependency `liby` in a/Cargo.toml";

/// One file: its path, and its base, removing and adding version.
type Case = (&'static str, [String; 3]);

fn file(path: &'static str, texts: [&str; 3]) -> Case {
    (path, texts.map(String::from))
}

/// A manifest, each version with the package `head` above it.
fn manifest(path: &'static str, head: &str, texts: [&str; 3]) -> Case {
    (path, texts.map(|t| format!("{head}{t}")))
}

/// The crate `liby`, whose removing side renamed `fast` to `quick`.
fn renamed() -> Case {
    manifest(TARGET, Y, [FAST, QUICK, FAST])
}

/// The crate `a`, whose adding side has `added` at its end.
fn user(added: &str) -> Case {
    manifest(USER, A, ["", "", added])
}

fn versions<'a>(path: &'a str, v: [&'a str; 4], remover: MergeSide) -> FileVersions<'a> {
    let [base, removing, adding, merged] = v;
    let (ours, theirs) = match remover {
        MergeSide::Ours => (removing, adding),
        MergeSide::Theirs => (adding, removing),
    };
    FileVersions {
        path,
        base,
        ours,
        theirs,
        merged,
    }
}

fn merged([base, removing, adding]: &[String; 3], remover: MergeSide) -> String {
    let (ours, theirs) = match remover {
        MergeSide::Ours => (removing, adding),
        MergeSide::Theirs => (adding, removing),
    };
    let merge = merge_lines(base, ours, theirs, &Labels::default());
    assert!(merge.is_clean(), "not a clean merge:\n{}", merge.text);
    merge.text
}

fn found(cases: &[Case], side: MergeSide) -> Vec<Finding> {
    let texts: Vec<String> = cases.iter().map(|(_, c)| merged(c, side)).collect();
    let files: Vec<FileVersions> = cases
        .iter()
        .zip(&texts)
        .map(|((path, [base, removing, adding]), text)| {
            versions(path, [base, removing, adding, text], side)
        })
        .collect();
    check_merge(&files)
}

/// Exactly these findings, for `fast` in each path, in both side orders. The
/// messages have `{R}` and `{A}` for the removing and the adding side.
fn reports_all(name: &str, cases: &[Case], want: &[(&str, &str)]) {
    for side in SIDES {
        let (r, a) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let finding = |(path, message): &(&str, &str)| Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: "fast".to_string(),
            side: Some(side),
            message: message.replace("{R}", r).replace("{A}", a),
        };
        let want: Vec<Finding> = want.iter().map(finding).collect();
        assert_eq!(found(cases, side), want, "{name}, removed by {r}");
    }
}

fn reports(name: &str, cases: &[Case], message: &str) {
    reports_all(name, cases, &[(USER, message)]);
}

fn silent(name: &str, cases: &[Case]) {
    for side in SIDES {
        assert_eq!(found(cases, side), [], "{name}, {side:?}");
    }
}

/// No finding for the merges `texts` of the crate and of the user.
fn silent_merged(name: &str, cases: [&Case; 2], texts: [&str; 2]) {
    for side in SIDES {
        let mut files = Vec::new();
        for ((path, [base, removing, adding]), text) in cases.into_iter().zip(texts) {
            files.push(versions(path, [base, removing, adding, text], side));
        }
        assert_eq!(check_merge(&files), [], "{name}, {side:?}");
    }
}

#[test]
fn a_renamed_feature_is_reported() {
    let root = file(ROOT, [WORKSPACE; 3]);
    reports("bead", &[root, user(USE), renamed()], RENAMED);
    reports("other order", &[renamed(), user(USE)], RENAMED);
    let crlf = |(path, texts): Case| (path, texts.map(|t| t.replace('\n', "\r\n")));
    reports("CRLF", &[crlf(renamed()), crlf(user(USE))], RENAMED);
}

#[test]
fn a_removed_feature_is_reported() {
    let message = "{R} removed the feature `fast` from y/Cargo.toml, \
        but {A} added it to the dependency `liby` in a/Cargo.toml";
    let none = manifest(TARGET, Y, [FAST, "", FAST]);
    reports("no table left", &[none, user(USE)], message);
    let two = "\n[features]\nquick = []\nspeed = []\n";
    let two = manifest(TARGET, Y, [FAST, two, FAST]);
    reports("two new ones", &[two, user(USE)], message);
}

#[test]
fn every_form_of_the_dependency_is_reported() {
    for added in [
        "\n[dependencies.liby]\npath = \"../y\"\nfeatures = [\"fast\"]\n",
        "\n[dependencies]\nliby.path = \"../y\"\nliby.features = ['fast']\n",
        "\n[dependencies]\nliby = { path = \"../y\", features = [\n  \"z\", # both\n  \"fast\",\n] }\n",
        "\n[dependencies]\nliby = { version = \"0.1\", path = \"../y\", features = [\"fast\"] }\n",
        "\n[dependencies]\nliby = { path = \"../y\", optional = true, features = [\"fast\"] }\n",
        "\n[dev-dependencies]\nliby = { path = \"../y\", features = [\"fast\"] }\n",
        "\n[build-dependencies]\nliby = { path = \"../y\", features = [\"fast\"] }\n",
        "\n[target.'cfg(unix)'.dependencies]\nliby = { path = \"../y\", features = [\"fast\"] }\n",
        "\n[target.'cfg(unix)'.dev-dependencies.liby]\nfeatures = [\"fast\"]\npath = \"../y\"\n",
        "\n[dependencies]\nliby = { path = \"./../y/\", features = [\"fast\"] }\n",
    ] {
        reports(added, &[renamed(), user(added)], RENAMED);
    }
    let key = "\n[dependencies]\nk = { package = \"liby\", path = \"../y\", features = [\"fast\"] }\n";
    let message = RENAMED.replace("`liby`", "`k`");
    reports("package", &[renamed(), user(key)], &message);
    // Two tables with it are one finding.
    let dev = USE.replace("dependencies", "dev-dependencies");
    reports("twice", &[renamed(), user(&format!("{USE}{dev}"))], RENAMED);
}

#[test]
fn every_layout_is_reported() {
    let new = format!("{A}{USE}");
    reports("new manifest", &[renamed(), file(USER, ["", "", &new])], RENAMED);

    let with = |list: &str| format!("\n[dependencies]\nliby = {{ path = \"../y\"{list} }}\n");
    let (none, fast) = (with(""), with(", features = [\"fast\"]"));
    let existing = manifest(USER, A, [&none, &none, &fast]);
    reports("existing dependency", &[renamed(), existing], RENAMED);

    let from_root = USE.replace("../y", "y");
    let root = manifest(ROOT, A, ["", "", &from_root]);
    let message = RENAMED.replace("a/Cargo.toml", ROOT);
    reports_all("root uses", &[renamed(), root], &[(ROOT, &message)]);

    let root = manifest(ROOT, Y, [FAST, QUICK, FAST]);
    let up = USE.replace("../y", "..");
    let message = RENAMED.replace("y/Cargo.toml", ROOT);
    reports("root loses", &[root, user(&up)], &message);

    // The crate depends on itself for its tests.
    let own = "\n[dev-dependencies]\nliby = { path = \".\", features = [\"fast\"] }\n";
    let texts = [FAST, QUICK, FAST].map(|t| format!("{t}a = []\nb = []\n"));
    let [base, quick, _] = &texts;
    let both = manifest(TARGET, Y, [base, quick, &format!("{base}{own}")]);
    let message = RENAMED.replace("a/Cargo.toml", TARGET);
    reports_all("itself", &[both], &[(TARGET, &message)]);

    let b = manifest("b/Cargo.toml", &A.replace("\"a\"", "\"b\""), ["", "", USE]);
    let message = RENAMED.replace("a/Cargo.toml", "b/Cargo.toml");
    let want = [(USER, RENAMED), ("b/Cargo.toml", message.as_str())];
    reports_all("two users", &[b, renamed(), user(USE)], &want);
}

#[test]
fn an_optional_dependency_and_default_are_silent() {
    for table in [
        "\n[dependencies]\nfast = { version = \"1\", optional = true }\n",
        "\n[dependencies.fast]\nversion = \"1\"\noptional = true\n",
        "\n[target.'cfg(unix)'.dependencies]\nfast = { version = \"1\", optional = true }\n",
    ] {
        let quick = format!("{QUICK}{table}");
        let target = manifest(TARGET, Y, [FAST, &quick, FAST]);
        silent(table, &[target, user(USE)]);
    }
    let texts = [FAST, QUICK, FAST].map(|t| t.replace("fast", "default"));
    let target = manifest(TARGET, Y, texts.each_ref().map(String::as_str));
    silent("default", &[target, user(&USE.replace("fast", "default"))]);
}

#[test]
fn a_dependency_without_its_own_path_is_silent() {
    let shared = format!("{WORKSPACE}\n[workspace.dependencies]\nliby = {{ path = \"y\" }}\n");
    let root = || file(ROOT, [WORKSPACE, WORKSPACE, &shared]);
    for added in [
        "\n[dependencies]\nliby = { workspace = true, features = [\"fast\"] }\n",
        "\n[dependencies]\nliby = { workspace = true, path = \"../y\", features = [\"fast\"] }\n",
        "\n[dependencies]\nliby = { version = \"0.1\", features = [\"fast\"] }\n",
        "\n[dependencies]\nliby = { git = \"https://x.org/y\", features = [\"fast\"] }\n",
        "\n[dependencies]\nliby = { git = \"https://x.org/y\", path = \"../y\", features = [\"fast\"] }\n",
        "\n[dependencies]\nliby = { base = \"x\", path = \"../y\", features = [\"fast\"] }\n",
    ] {
        silent(added, &[root(), renamed(), user(added)]);
    }
    let list = "\n[workspace.dependencies]\nliby = { path = \"y\", features = [\"fast\"] }\n";
    let root = manifest(ROOT, A, ["", "", list]);
    silent("workspace.dependencies", &[renamed(), root]);
}

#[test]
fn what_the_merge_did_not_cause_is_silent() {
    let users = |texts: [&str; 3]| manifest(USER, A, texts);
    silent("one side", &[renamed(), users(["", USE, ""])]);
    silent("both add it", &[renamed(), users(["", USE, USE])]);
    let more = format!("{USE}z = \"1\"\n");
    silent("in base", &[renamed(), users([USE, USE, &more])]);
    let both = manifest(TARGET, Y, [FAST, QUICK, QUICK]);
    silent("both renamed it", &[both, user(USE)]);
    silent("the use alone", &[user(USE)]);
    silent("the rename alone", &[renamed()]);

    // The removing side uses it in another crate, or may.
    let quoted = USE.replace("../y", "..\\u002fy");
    let text = format!("{USE}z = \"\"\"\n\"\"\"\n");
    let shared = "\n[dependencies]\nliby = { workspace = true, features = [\"fast\"] }\n";
    for left in [USE, &quoted, &text, shared] {
        let b = manifest("b/Cargo.toml", A, ["", left, ""]);
        silent(left, &[renamed(), user(USE), b]);
    }
    // Its own list still has it.
    let quick = format!("{QUICK}full = [\"fast\"]\n");
    let listed = manifest(TARGET, Y, [FAST, &quick, FAST]);
    silent("list left", &[listed, user(USE)]);
    // Another crate's `fast` is no use of this one.
    let other = USE.replace("liby", "libz").replace("../y", "../z");
    let b = manifest("b/Cargo.toml", A, ["", &other, ""]);
    reports("another crate", &[renamed(), user(USE), b], RENAMED);

    // The resolution put the feature back, or left the use out.
    let [y_fast, y_quick] = [FAST, QUICK].map(|t| format!("{Y}{t}"));
    let used = format!("{A}{USE}");
    let cases = [&renamed(), &user(USE)];
    silent_merged("feature restored", cases, [&y_fast, &used]);
    silent_merged("use dropped", cases, [&y_quick, A]);
}

#[test]
fn an_unclear_dependency_is_silent() {
    for (from, to) in [
        ("../y", "../z"),
        ("../y", "../../y"),
        ("../y", "/y"),
        ("../y", ""),
        ("../y", "..\\\\y"),
        ("liby =", "other ="),
        ("path =", "package = \"other\", path ="),
        ("path =", "path = \"../y\", path ="),
        ("[\"fast\"]", "\"fast\""),
        ("\"fast\"", "\"dep:fast\""),
        ("\"fast\"", "\"fast/x\""),
        ("\"fast\"", "\"faster\""),
        ("[dependencies]", "[dev_dependencies]"),
        ("[dependencies]", "[x.dependencies]"),
        ("[dependencies]", "[[dependencies]]"),
    ] {
        let added = USE.replacen(from, to, 1);
        assert_ne!(added, USE);
        silent(&added, &[renamed(), user(&added)]);
    }
    let (_, texts) = renamed();
    silent("another file", &[("y/xCargo.toml", texts), user(USE)]);
}

#[test]
fn an_unclear_manifest_is_silent() {
    for more in [
        "\n[package.metadata]\nx = \"\"\"\ny\n\"\"\"\n",
        "\n[package.metadata]\nx = {\n",
        "\n<<<<<<< ours\n",
    ] {
        let texts = [FAST, QUICK, FAST].map(|t| format!("{t}{more}"));
        let target = manifest(TARGET, Y, texts.each_ref().map(String::as_str));
        silent(more, &[target, user(USE)]);
        silent(more, &[renamed(), user(&format!("{USE}{more}"))]);
    }
    let head = Y.replace("liby", "libz");
    let [base, _, adding] = renamed().1;
    let quick = format!("{head}{QUICK}");
    let moved = file(TARGET, [&base, &quick, &adding]);
    silent("the crate's name changed", &[moved, user(USE)]);
    let nameless = file(TARGET, [FAST, QUICK, FAST]);
    silent("no package", &[nameless, user(USE)]);
    let virtual_ = file(USER, ["", "", USE]);
    silent("no package in the user", &[renamed(), virtual_]);
}

#[test]
fn cut_text_never_panics() {
    let odd = "\"é\" = { path = \"../ü\", features = ['é'] }\nliby.x = 1\n";
    for newline in ["\n", "\r\n"] {
        let own = |t: String| t.replace('\n', newline);
        let target = [FAST, QUICK, FAST, QUICK].map(|t| own(format!("# é\n{Y}{t}")));
        let user = ["", "", USE, USE].map(|t| {
            let more = if t.is_empty() { "" } else { odd };
            own(format!("# é\n{A}{t}{more}"))
        });
        let full = [target, user];
        for f in 0..2 {
            for v in 0..4 {
                for (i, _) in full[f][v].char_indices() {
                    let mut cut = full.each_ref().map(|t| t.each_ref().map(String::as_str));
                    cut[f][v] = &full[f][v][..i];
                    check_merge(&[
                        versions(TARGET, cut[0], MergeSide::Ours),
                        versions(USER, cut[1], MergeSide::Ours),
                    ]);
                }
            }
        }
    }
}
