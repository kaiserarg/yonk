//! Bead yonk-qwbww: one side removes a service, network or volume from a
//! Docker Compose file, the other adds a use of it. The merge is clean and
//! Compose rejects the file. Every case runs with the removal on either side.

use std::cell::RefCell;
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions};

const PATH: &str = "docker-compose.yml";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const DB: &str = "  db:\n    image: pg\n";
const WEB: &str = "  web:\n    image: w\n    ports:\n      - \"80:80\"\n";
const JOB: &str = "  job:\n    image: j\n    depends_on:\n      - db\n";

const SERVICE: &str = "{R} removed the service `db`, but {A} added a `depends_on` of it to `job`";
const NETWORK: &str = "{R} removed the network `back`, but {A} added a use of it to `job`";
const VOLUME: &str = "{R} removed the volume `data`, but {A} added a use of it to `job`";

/// A Compose file with these services.
fn file(services: &[&str]) -> String {
    format!("services:\n{}", services.concat())
}

/// A service `job` with these lines below its image.
fn job(lines: &str) -> String {
    format!("  job:\n    image: j\n{lines}")
}

/// Base, removing and adding side: `db` is removed, `job` is added.
fn service_case(job: &str) -> [String; 3] {
    [file(&[DB, WEB]), file(&[WEB]), file(&[DB, WEB, job])]
}

/// The same for the entry `lost` (whole lines) of the top-level `section`,
/// which keeps another entry.
fn section_case(section: &str, lost: &str, job: &str) -> [String; 3] {
    let head = |lost: &str| format!("{section}:\n  kept: {{}}\n{lost}\n");
    [
        head(lost) + &file(&[WEB]),
        head("") + &file(&[WEB]),
        head(lost) + &file(&[WEB, job]),
    ]
}

/// The unchanged files of a repository, and the paths asked for.
#[derive(Default)]
struct Repo {
    files: Vec<(String, String)>,
    reads: RefCell<Vec<Vec<String>>>,
}

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.reads.borrow_mut().push(paths.to_vec());
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.clone()))
            .collect()
    }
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

fn check_at(path: &str, v: [&str; 4], remover: MergeSide) -> Vec<Finding> {
    check_merge(&[versions(path, v, remover)])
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

fn found(case: &[String; 3], side: MergeSide) -> Vec<Finding> {
    let text = merged(case, side);
    let [base, removing, adding] = case;
    check_at(PATH, [base, removing, adding, &text], side)
}

/// Exactly one finding in both side orders. `message` has `{R}` and `{A}`
/// for the removing and the adding side.
fn reports(name: &str, case: &[String; 3], message: &str) {
    for side in SIDES {
        let (r, a) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(PATH.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: message.split('`').nth(1).unwrap().to_string(),
            side: Some(side),
            message: message.replace("{R}", r).replace("{A}", a),
        };
        assert_eq!(found(case, side), [want], "{name}, removed by {r}");
    }
}

fn silent(name: &str, case: &[String; 3]) {
    for side in SIDES {
        assert_eq!(found(case, side), [], "{name}, {side:?}");
    }
}

#[test]
fn a_dependency_on_a_removed_service_is_reported() {
    let case = service_case(JOB);
    reports("bead", &case, SERVICE);

    // The same through the merge that `yonk merge` runs.
    let [base, removing, adding] = &case;
    for (ours, theirs, side) in [
        (removing, adding, MergeSide::Ours),
        (adding, removing, MergeSide::Theirs),
    ] {
        let opts = MergeOptions::default();
        let out = merge_files(Path::new(PATH), base, ours, theirs, &opts).unwrap();
        let got = check_at(PATH, [base, removing, adding, out.text()], side);
        assert_eq!(got.len(), 1, "{}", out.text());
    }

    reports("CRLF", &case.clone().map(|s| s.replace('\n', "\r\n")), SERVICE);
    reports("BOM", &case.clone().map(|s| format!("\u{feff}{s}")), SERVICE);
    reports("---", &case.clone().map(|s| format!("# é\n---\n{s}")), SERVICE);

    // The other names of the main file, in any directory.
    for side in SIDES {
        let text = merged(&case, side);
        for path in ["compose.yml", "a/compose.yaml", "a/b/docker-compose.yaml"] {
            let got = check_at(path, [base, removing, adding, &text], side);
            assert_eq!(got.len(), 1, "{path}");
        }
    }
}

#[test]
fn every_form_of_depends_on_is_read() {
    for lines in [
        "    depends_on: [web, db]\n",
        "    depends_on: [web, \"db\"] # both\n",
        "    depends_on: [\n      web,\n      db\n      ]\n",
        "    depends_on:\n      - web\n      - 'db' # first\n",
        "    depends_on:\n    - db\n    - web\n",
        "    depends_on:\n      db:\n        condition: service_healthy\n",
        "    depends_on:\n      db:\n        condition: service_started\n        required: true # yes\n",
    ] {
        reports(lines, &service_case(&job(lines)), SERVICE);
    }
}

#[test]
fn a_dependency_added_to_an_existing_service_is_reported() {
    let old = job("");
    let case = [
        file(&[DB, WEB, &old]),
        file(&[WEB, &old]),
        file(&[DB, WEB, JOB]),
    ];
    reports("existing", &case, SERVICE);
}

#[test]
fn a_use_of_a_removed_network_is_reported() {
    for lost in ["  back: {}\n", "  back:\n", "  back:\n    driver: bridge\n"] {
        for lines in [
            "    networks:\n      - back\n",
            "    networks: [kept, back]\n",
            "    networks:\n      back:\n        aliases:\n          - x\n",
            "    networks:\n      back: {}\n",
            "    networks:\n      back:\n",
        ] {
            let case = section_case("networks", lost, &job(lines));
            reports(&format!("{lost}{lines}"), &case, NETWORK);
        }
    }
}

#[test]
fn a_use_of_a_removed_volume_is_reported() {
    for lines in [
        "    volumes:\n      - data:/var/lib\n",
        "    volumes:\n      - ./x:/x\n      - \"data:/var/lib:ro\"\n",
        "    volumes: [\"data:/var/lib\"]\n",
        "    volumes:\n      - type: bind\n        source: ./x\n        target: /x\n      - type: volume\n        source: data\n        target: /d\n",
    ] {
        reports(lines, &section_case("volumes", "  data:\n", &job(lines)), VOLUME);
    }

    // The last volume went, and the key `volumes:` with it.
    let user = job("    volumes:\n      - data:/d\n");
    let head = "volumes:\n  data:\n\n";
    let case = [
        format!("{head}{}", file(&[WEB])),
        file(&[WEB]),
        format!("{head}{}", file(&[WEB, &user])),
    ];
    reports("whole section", &case, VOLUME);
}

#[test]
fn two_new_dependents_give_one_finding() {
    let second = JOB.replace("job:", "second:");
    reports("two", &service_case(&format!("{JOB}{second}")), SERVICE);
}

#[test]
fn extends_and_include_are_silent() {
    let extends = "    extends:\n      file: common.yml\n      service: x\n";
    silent("dependent", &service_case(&format!("{JOB}{extends}")));

    let db = format!("{DB}{extends}");
    let case = [file(&[&db, WEB]), file(&[WEB]), file(&[&db, WEB, JOB])];
    silent("removed service", &case);
    let db = "  db:\n    restart: always\n"; // completes one from elsewhere
    let case = [file(&[db, WEB]), file(&[WEB]), file(&[db, WEB, JOB])];
    silent("no image", &case);

    for include in ["include:\n  - db.yml\n", "include: [db.yml]\n"] {
        let case = service_case(JOB).map(|s| format!("{include}{s}"));
        silent(include, &case);
        // Only the removing side has it: the service moved there.
        let [base, removing, adding] = service_case(JOB);
        silent(include, &[base, format!("{include}{removing}"), adding]);
    }
}

#[test]
fn a_service_defined_in_another_file_of_the_merge_is_silent() {
    let case = service_case(JOB);
    let [base, removing, adding] = &case;
    let moved = file(&[DB]);
    for side in SIDES {
        let text = merged(&case, side);
        let main = versions(PATH, [base, removing, adding, &text], side);
        for (path, want) in [
            ("docker-compose.override.yml", 0),
            ("infra/db.yaml", 0),
            ("notes.txt", 1),
        ] {
            let other = versions(path, ["", &moved, "", &moved], side);
            let got = check_merge(&[main, other]);
            assert_eq!(got.len(), want, "{path}: {got:?}");
        }
    }
}

#[test]
fn an_unchanged_override_that_defines_it_is_silent() {
    let case = service_case(JOB);
    let [base, removing, adding] = &case;
    let including = "include:\n  - db.yml\n".to_string();
    for side in SIDES {
        let text = merged(&case, side);
        for (path, content, want) in [
            ("app/docker-compose.override.yml", file(&[DB]), 0),
            ("app/compose.override.yaml", file(&[DB]), 0),
            ("app/compose.override.yaml", including.clone(), 0),
            ("app/compose.override.yaml", file(&[WEB]), 1),
            ("compose.override.yaml", file(&[DB]), 1), // another project
        ] {
            let repo = Repo {
                files: vec![(path.to_string(), content)],
                ..Repo::default()
            };
            let v = [base.as_str(), removing, adding, &text];
            let got = check_merge_in(&[versions("app/docker-compose.yml", v, side)], &repo);
            assert_eq!(got.len(), want, "{path}: {got:?}");
            assert_eq!(repo.reads.borrow().len(), 1);
        }
    }
}

/// Other Compose files that may define `db`, not as a key at the start of a
/// line.
const FLOW: [&str; 7] = [
    "services: {db: {image: pg}}\n",
    "services:\n  {db: {image: pg}}\n",
    "services: {web: {image: w},\n  \"db\": {image: pg}}\n",
    "services: {web: {image: \"w #1\"}, db: {image: pg}}\n",
    "services:\n  ? db\n  : image: pg\n",
    "{include: [db.yml]}\n",
    "{services: {}, 'include': [db.yml]}\n",
];

/// Compose files that say nothing about `db`.
const UNRELATED: [&str; 3] = [
    "services: {web: {image: w}}\n",
    "services: {db-replica: {image: my_db}} # not db\n",
    "# include the db\nservices:\n  web:\n    image: w\n",
];

#[test]
fn a_flow_style_definition_in_an_unchanged_override_is_silent() {
    let case = service_case(JOB);
    let [base, removing, adding] = &case;
    for side in SIDES {
        let text = merged(&case, side);
        let main = versions(PATH, [base, removing, adding, &text], side);
        let count = |path: &str, content: &str| {
            let repo = Repo {
                files: vec![(path.to_string(), content.to_string())],
                ..Repo::default()
            };
            check_merge_in(&[main], &repo).len()
        };
        for path in ["docker-compose.override.yml", "compose.override.yaml"] {
            for content in FLOW {
                assert_eq!(count(path, content), 0, "{path}, {side:?}: {content}");
            }
            for content in UNRELATED {
                assert_eq!(count(path, content), 1, "{path}, {side:?}: {content}");
            }
        }
    }
}

#[test]
fn a_service_moved_in_flow_style_is_silent() {
    let case = service_case(JOB);
    let [base, removing, adding] = &case;
    for side in SIDES {
        let text = merged(&case, side);
        let main = versions(PATH, [base, removing, adding, &text], side);
        // The removing side adds the other file, or changes it.
        let count = |old: &str, new: &str| {
            let other = versions("compose.dev.yaml", [old, new, old, new], side);
            check_merge(&[main, other]).len()
        };
        for old in ["", "services: {}\n"] {
            for new in FLOW {
                assert_eq!(count(old, new), 0, "{side:?}: {new}");
            }
            for new in UNRELATED {
                assert_eq!(count(old, new), 1, "{side:?}: {new}");
            }
        }
    }
}

#[test]
fn an_optional_dependency_is_silent() {
    for lines in [
        "    depends_on:\n      db:\n        condition: service_started\n        required: false\n",
        "    depends_on:\n      db:\n        required: ${NEED_DB}\n",
        "    depends_on:\n      db: {condition: service_started, required: false}\n",
    ] {
        silent(lines, &service_case(&job(lines)));
    }
}

#[test]
fn an_external_network_or_volume_is_silent() {
    for external in ["true", "false", "\n      name: other"] {
        let network = format!("  back:\n    external: {external}\n");
        let user = job("    networks:\n      - back\n");
        silent(&network, &section_case("networks", &network, &user));

        let volume = format!("  data:\n    external: {external}\n");
        let user = job("    volumes:\n      - data:/d\n");
        silent(&volume, &section_case("volumes", &volume, &user));
    }
}

#[test]
fn what_cannot_be_read_with_certainty_is_silent() {
    for lines in [
        "    depends_on:\n      - ${DB}\n      - db\n",
        "    depends_on: !reset [db]\n",
        "    depends_on: *deps\n",
        "    depends_on: &deps [db]\n",
        "    <<: *defaults\n    depends_on: [db]\n",
        "    depends_on: [we\n      b, db]\n",
        "    depends_on: [db\n",
        "    # {% if db %}\n    depends_on: [db]\n",
        // Not a dependency at all.
        "    # depends_on: [db]\n",
        "    depends_on: [web] # db\n",
        "    depends_on: [db-replica]\n",
        "    command: |\n      depends_on:\n        - db\n",
        "    labels:\n      depends_on: db\n",
    ] {
        silent(lines, &service_case(&job(lines)));
    }
    for source in ["./data", "/data", "~/data", "${data}", "data2", "../data"] {
        let user = job(&format!("    volumes:\n      - {source}:/d\n"));
        silent(source, &section_case("volumes", "  data:\n", &user));
    }
    for lines in [
        "    volumes:\n      - data\n",
        "    volumes:\n      - type: bind\n        source: data\n        target: /d\n",
        "    volumes:\n      - ${X}\n      - data:/d\n",
    ] {
        let case = section_case("volumes", "  data:\n", &job(lines));
        silent(lines, &case);
    }
    let drive = job("    volumes:\n      - c:/data:/d\n");
    silent("drive", &section_case("volumes", "  c:\n", &drive));

    // Compose makes the network `default` itself.
    let user = job("    networks:\n      - default\n");
    let default = "  default:\n    driver: bridge\n";
    silent("default", &section_case("networks", default, &user));

    // An anchor elsewhere in the file.
    let anchor = |s: String| s.replace("image: w", "image: &w w");
    silent("anchor", &service_case(JOB).map(anchor));
}

#[test]
fn partial_files_and_unresolved_merges_are_silent() {
    let case = service_case(JOB);
    let [base, removing, adding] = &case;
    for side in SIDES {
        let text = merged(&case, side);
        for path in [
            "docker-compose.dev.yml",
            "docker-compose.override.yml",
            "my-compose.yml",
            "compose.txt",
        ] {
            let got = check_at(path, [base, removing, adding, &text], side);
            assert_eq!(got, [], "{path}");
        }
        let marked = format!("{text}<<<<<<< ours\n=======\n>>>>>>> theirs\n");
        assert_eq!(check_at(PATH, [base, removing, adding, &marked], side), []);
        // The resolution put the service back.
        assert_eq!(check_at(PATH, [base, removing, adding, adding], side), []);
    }
}

#[test]
fn what_the_merge_did_not_cause_is_silent() {
    let [base, removing, adding] = service_case(JOB);
    let broken = file(&[WEB, JOB]);
    let own = |s: &str| s.to_string();
    silent("one side", &[own(&base), own(&broken), own(&base)]);
    silent("same change", &[own(&base), own(&broken), own(&broken)]);
    silent("both removed it", &[own(&base), own(&removing), own(&broken)]);

    // `old` still depends on it where it was removed.
    let old = JOB.replace("job:", "old:");
    let case = [
        file(&[DB, &old, WEB]),
        file(&[&old, WEB]),
        file(&[DB, &old, WEB, JOB]),
    ];
    silent("left behind", &case);

    // Never defined: only `other` was removed.
    let other = "  other:\n    image: o\n";
    let case = [
        file(&[other, WEB]),
        file(&[WEB]),
        file(&[other, WEB, JOB]),
    ];
    silent("never defined", &case);

    // The dependency was there before; the adding side changed something else.
    let case = [
        file(&[DB, WEB, JOB]),
        file(&[WEB, JOB]),
        adding.replace("image: j", "image: k"),
    ];
    silent("old dependency", &case);
}

#[test]
fn nothing_is_read_unless_something_is_wrong() {
    let [base, removing, adding] = service_case(JOB);
    let more = file(&[DB, WEB, &job("")]);
    let edited = base.replace("image: pg", "image: pg:16");
    for (name, case) in [
        ("nothing removed", [base.clone(), edited, adding]),
        ("not used", [base, removing, more]),
    ] {
        for side in SIDES {
            let text = merged(&case, side);
            let [base, removing, adding] = &case;
            let repo = Repo::default();
            let v = [base.as_str(), removing, adding, &text];
            assert_eq!(check_merge_in(&[versions(PATH, v, side)], &repo), []);
            assert!(repo.reads.borrow().is_empty(), "{name}");
        }
    }
}

#[test]
fn cut_off_text_never_panics() {
    let head = "\u{feff}volumes:\n  data: {}\n";
    let user = "  é:\n    image: \"ü\n    depends_on: [db, 'é\n    volumes:\n      - type: volume\n        source: data\n      - \"data:/é\"\n    networks:\n      ö: {}\n";
    let base = format!("{head}{}", file(&[DB, WEB]));
    let removing = file(&[WEB]);
    let adding = format!("{head}{}", file(&[DB, WEB, JOB, user]));
    let text = file(&[WEB, JOB, user]);
    let full = [&base, &removing, &adding, &text].map(|s| s.as_str());
    for v in 0..4 {
        for (i, _) in full[v].char_indices() {
            let mut cut = full;
            cut[v] = &full[v][..i];
            for side in SIDES {
                check_at(PATH, cut, side);
            }
        }
    }
}
