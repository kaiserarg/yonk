//! Bead yonk-1lp83.378: one side renames or removes a service of a Compose
//! file, the other adds `extends: {file: compose.yml, service: db}` to another
//! file. The merge is clean and Compose rejects the second file. Every case
//! runs with the removal on either side.

use std::cell::RefCell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

const COMPOSE: &str = "compose.yml";
const USER: &str = "c2.yml";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const BASE: &str =
    "services:\n  db:\n    image: x\n  m:\n    image: y\n  n:\n    image: z\n";
const RENAMED: &str =
    "services:\n  pg:\n    image: x\n  m:\n    image: y\n  n:\n    image: z\n";
const REMOVED: &str = "services:\n  m:\n    image: y\n  n:\n    image: z\n";
const EMPTY: &str = "services: {}\n";
const USE: &str =
    "services:\n  t:\n    extends:\n      file: compose.yml\n      service: db\n";

/// One file: its path, and its base, removing and adding version.
type Change = (String, [String; 3]);

fn change(path: &str, [base, removing, adding]: [&str; 3]) -> Change {
    (path.into(), [base.into(), removing.into(), adding.into()])
}

/// `db` is renamed; the other side changes [`USER`] from `before` to `after`.
fn renamed(before: &str, after: &str) -> Vec<Change> {
    vec![
        change(COMPOSE, [BASE, RENAMED, BASE]),
        change(USER, [before, before, after]),
    ]
}

/// `db` is renamed and [`USER`] gets a service `t` with these lines.
fn service(lines: &str) -> Vec<Change> {
    renamed(EMPTY, &format!("services:\n  t:\n{lines}"))
}

/// The bead's case with this text as the value of `file`.
fn file(value: &str) -> Vec<Change> {
    renamed(EMPTY, &USE.replace("compose.yml", value))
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

/// The findings, with `merged` in place of the real merge where given.
fn check(
    changes: &[Change],
    remover: MergeSide,
    repo: Option<&Repo>,
    resolved: Option<[&str; 2]>,
) -> Vec<Finding> {
    let texts: Vec<String> = changes
        .iter()
        .map(|(path, v)| match resolved {
            Some([p, text]) if p == path => text.to_string(),
            _ => merged(v, remover),
        })
        .collect();
    let files: Vec<FileVersions> = changes
        .iter()
        .zip(&texts)
        .map(|((path, [base, removing, adding]), merged)| {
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
        })
        .collect();
    match repo {
        Some(repo) => check_merge_in(&files, repo),
        None => check_merge(&files),
    }
}

/// Exactly one finding in both side orders: in the last file, on `db`, with
/// this `change` in the message and the service `user`.
fn reports(changes: &[Change], change: &str, user: &str) {
    for side in SIDES {
        let (r, a) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: changes.last().map(|(path, _)| path.clone()),
            kind: FindingKind::BrokenReference,
            symbol: "db".to_string(),
            side: Some(side),
            message: format!("{r} {change}, but {a} added an `extends` of it to `{user}`"),
        };
        let got = check(changes, side, None, None);
        assert_eq!(got, [want], "{:?}", changes.last());
    }
}

const RENAME: &str = "renamed the service `db` to `pg` in compose.yml";

fn silent(name: &str, changes: &[Change]) {
    for side in SIDES {
        assert_eq!(check(changes, side, None, None), [], "{name}, {side:?}");
    }
}

/// An empty repository that counts how often it was asked.
#[derive(Default)]
struct Repo(RefCell<usize>);

impl RepoFiles for Repo {
    fn files_under(&self, _: &str) -> Option<Vec<String>> {
        *self.0.borrow_mut() += 1;
        Some(Vec::new())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        *self.0.borrow_mut() += 1;
        vec![None; paths.len()]
    }
}

#[test]
fn an_extends_of_a_renamed_or_removed_service_is_reported() {
    let bead = renamed(EMPTY, USE);
    reports(&bead, RENAME, "t");

    let mut removal = bead.clone();
    removal[0] = change(COMPOSE, [BASE, REMOVED, BASE]);
    reports(&removal, "removed the service `db` from compose.yml", "t");

    let crlf = |(path, v): &Change| (path.clone(), v.clone().map(|s| s.replace('\n', "\r\n")));
    let crlf: Vec<Change> = bead.iter().map(crlf).collect();
    reports(&crlf, RENAME, "t");

    // A new file.
    reports(&renamed("", USE), RENAME, "t");

    // An existing service, with no `extends` or with another one.
    let plain = "services:\n  a:\n    image: x\n  t:\n    init: true\n";
    let added = format!("{plain}    extends:\n      file: compose.yml\n      service: db\n");
    reports(&renamed(plain, &added), RENAME, "t");
    reports(&renamed(&USE.replace("db", "m"), USE), RENAME, "t");
}

#[test]
fn every_readable_form_is_read() {
    for lines in [
        "    extends: {file: compose.yml, service: db}\n",
        "    extends: { service: 'db', file: \"compose.yml\" } # c\n",
        "    extends:\n      service: \"db\" # c\n      file: 'compose.yml'\n",
        "    image: x\n    extends:\n      file: ./compose.yml\n      service: db\n    init: true\n",
    ] {
        reports(&service(lines), RENAME, "t");
    }
}

#[test]
fn any_file_name_and_a_main_file_in_a_directory_are_read() {
    let mut changes = file("common.yml");
    changes[0].0 = "common.yml".into();
    let rename = RENAME.replace("compose.yml", "common.yml");
    reports(&changes, &rename, "t");

    let mut changes = file("../common.yml");
    changes[0].0 = "common.yml".into();
    changes[1].0 = "a/compose.yml".into();
    reports(&changes, &rename, "t");

    let mut changes = file("b/common.yml");
    changes[0].0 = "a/b/common.yml".into();
    changes[1].0 = "a/compose.yml".into();
    reports(&changes, &rename.replace("common.yml", "a/b/common.yml"), "t");
}

#[test]
fn one_finding_per_file_and_name() {
    let more = "  u:\n    extends:\n      file: compose.yml\n      service: db\n";
    reports(&renamed(EMPTY, &format!("{USE}{more}")), RENAME, "t");
}

#[test]
fn a_file_that_is_not_a_plain_path_in_the_merge_is_silent() {
    for value in [
        "/compose.yml",
        "${D}/compose.yml",
        "${D:-.}/compose.yml",
        "~/compose.yml",
        "https://x/compose.yml",
        "other.yml",
        "../compose.yml",
        "a/../compose.yml",
        ".//compose.yml",
        "compose.yml/",
        "\"\"",
        "c2.yml",
    ] {
        silent(value, &file(value));
    }
    // With `-f compose.yml -f a/dev.yml`, the path starts at the root.
    for (value, target) in [("compose.yml", "a/compose.yml"), ("../compose.yml", COMPOSE)] {
        let mut changes = file(value);
        changes[0].0 = target.into();
        changes[1].0 = "a/dev.yml".into();
        silent(value, &changes);
    }
}

#[test]
fn a_target_that_may_define_more_is_silent() {
    let extra = |text: &str| {
        let compose = [BASE, RENAMED, BASE].map(|s| format!("{text}{s}"));
        vec![(COMPOSE.to_string(), compose), change(USER, [EMPTY, EMPTY, USE])]
    };
    // The helper itself still gives a finding.
    reports(&extra("name: p\n"), RENAME, "t");
    for text in [
        "include:\n  - db.yml\n",
        "x-a: &a\n  init: true\n",
        "{% if x %}\n",
        "name: \"{{ x }}\"\n",
        "# {{ x }}\n",
    ] {
        silent(text, &extra(text));
    }
    // Only the removing side has it.
    for text in ["include:\n  - db.yml\n", "x-a: &a\n  init: true\n", "# {{ x }}\n"] {
        let mut changes = renamed(EMPTY, USE);
        changes[0].1[1].insert_str(0, text);
        silent(text, &changes);
    }
}

#[test]
fn what_the_merge_did_not_cause_is_silent() {
    let use_ = change(USER, [EMPTY, EMPTY, USE]);
    let compose = change(COMPOSE, [BASE, RENAMED, BASE]);

    silent("one side did both", &[compose.clone(), change(USER, [EMPTY, USE, EMPTY])]);
    silent("both added it", &[compose.clone(), change(USER, [EMPTY, USE, USE])]);
    silent("both renamed it", &[change(COMPOSE, [BASE, RENAMED, RENAMED]), use_.clone()]);
    silent("both removed it", &[change(COMPOSE, [BASE, REMOVED, REMOVED]), use_.clone()]);

    // An old use that the adding side only kept, or moved to another service.
    let edited = format!("{USE}    init: true\n");
    silent("old use", &renamed(USE, &edited));
    silent("moved use", &renamed(USE, &USE.replace("t:", "u:")));

    // The removing side still has one, in this file or a third.
    let more = "  u:\n    extends:\n      file: compose.yml\n      service: db\n";
    silent("left in the file", &renamed(USE, &format!("{USE}{more}")));
    for left in [
        USE.to_string(),
        USE.replace("compose.yml", "${D}/compose.yml"),
        "services:\n  t: {extends: {file: compose.yml, service: db}}\n".to_string(),
        format!("x-a: {{{{ x }}}}\n{USE}"),
    ] {
        let third = change("c3.yml", [&left, &format!("{left}# c\n"), &left]);
        silent(&left, &[compose.clone(), third, use_.clone()]);
    }
    // Another service, or the same name in another file, is no such use.
    for left in [USE.replace("db", "m # db"), USE.replace("compose.yml", "o.yml")] {
        let third = change("c3.yml", [&left, &format!("{left}# c\n"), &left]);
        reports(&[compose.clone(), third, use_.clone()], RENAME, "t");
    }
}

#[test]
fn a_resolution_that_settles_it_is_silent() {
    let marks = "<<<<<<< ours\n=======\n>>>>>>> theirs\n";
    for side in SIDES {
        for resolved in [
            [COMPOSE, BASE],
            [USER, EMPTY],
            [COMPOSE, &format!("{RENAMED}{marks}")],
            [USER, &format!("{USE}{marks}")],
        ] {
            let got = check(&renamed(EMPTY, USE), side, None, Some(resolved));
            assert_eq!(got, [], "{resolved:?}");
        }
    }
}

#[test]
fn an_unclear_extends_is_silent() {
    for lines in [
        "    extends:\n      file: compose.yml\n      service: ${S}\n",
        "    extends: *x\n",
        "    <<: *x\n    extends:\n      file: compose.yml\n      service: db\n",
        "    extends: db\n",
        "    extends:\n      service: db\n",
        "    extends:\n      file: compose.yml\n",
        "    extends:\n      file: compose.yml\n      service: db\n      x: y\n",
        "    extends:\n      file: compose.yml\n      service: db\n      service: db\n",
        "    extends: {file: compose.yml, service: db, service: m}\n",
        "    extends: {file: compose.yml, service: db\n      }\n",
        "    extends: {file: compose.yml, service: [db]}\n",
        "    extends:\n      - file: compose.yml\n        service: db\n",
        "    image: &i x\n    extends:\n      file: compose.yml\n      service: db\n",
        "    image: \"{{ x }}\"\n    extends:\n      file: compose.yml\n      service: db\n",
        "    # extends: {file: compose.yml, service: db}\n    image: x\n",
        "    extends:\n      file: compose.yml\n      service: m # db\n",
    ] {
        silent(lines, &service(lines));
    }
    let include = format!("include:\n  - o.yml\n{USE}");
    silent("include", &renamed(EMPTY, &include));
    let other = USE.replace("services:", "x-services:");
    silent("not in services", &renamed(EMPTY, &other));
}

#[test]
fn the_repository_is_never_asked() {
    let edited = BASE.replace("image: x", "image: x2");
    let mut nothing_lost = renamed(EMPTY, USE);
    nothing_lost[0] = change(COMPOSE, [BASE, &edited, BASE]);
    for (changes, want) in [(renamed(EMPTY, USE), 1), (nothing_lost, 0)] {
        for side in SIDES {
            let repo = Repo::default();
            assert_eq!(check(&changes, side, Some(&repo), None).len(), want);
            assert_eq!(*repo.0.borrow(), 0);
        }
    }
}

#[test]
fn cut_off_text_never_panics() {
    let flow = "  é:\n    extends: {file: './compose.yml', service: \"db\"} # ü\n";
    let changes = renamed(EMPTY, &format!("{USE}    image: 'ö'\n{flow}"));
    for (at, (path, v)) in changes.iter().enumerate() {
        let texts = [&v[0], &v[1], &v[2], &merged(v, MergeSide::Ours)].map(String::clone);
        for (which, full) in texts.iter().enumerate() {
            for (i, _) in full.char_indices() {
                let mut cut = changes.clone();
                let mut resolved = [path.as_str(), texts[3].as_str()];
                match which {
                    3 => resolved[1] = &full[..i],
                    _ => cut[at].1[which] = full[..i].to_string(),
                }
                // The other file must still merge cleanly; this one is given.
                check(&cut, MergeSide::Ours, None, Some(resolved));
                check(&cut, MergeSide::Theirs, None, Some(resolved));
            }
        }
    }
}
