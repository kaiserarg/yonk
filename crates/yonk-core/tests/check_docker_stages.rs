//! Bead yonk-1lp83.109: one side renames or removes a build stage of a
//! Dockerfile, the other adds a use of it. The merge is clean and Docker looks
//! for an image of that name. Every case runs with the removal on either side.

use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions};

const PATH: &str = "Dockerfile";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const BUILD: &str = "FROM alpine AS build\nRUN echo 1\n\n";
const BUILDER: &str = "FROM alpine AS builder\nRUN echo 1\n\n";
const COPY: &str = "COPY --from=build /x /x\n";

const RENAMED: &str = "{R} renamed the stage `build` to `builder`, but {A} added `COPY --from=build`";

/// The bead's file, with `first` as its first stage and `added` before `CMD`.
fn file(first: &str, added: &str) -> String {
    format!(
        "{first}FROM alpine AS tools\nRUN echo 2\n\n\
         FROM alpine\nRUN echo 3\nRUN echo 4\n{added}CMD [\"sh\"]\n"
    )
}

/// Base, removing and adding side: `build` becomes `builder`, `added` is added.
fn case(added: &str) -> [String; 3] {
    [file(BUILD, ""), file(BUILDER, ""), file(BUILD, added)]
}

/// The findings for base, removing side, adding side and merge.
fn check_at(path: &str, [base, removing, adding, merged]: [&str; 4], side: MergeSide) -> Vec<Finding> {
    let (ours, theirs) = match side {
        MergeSide::Ours => (removing, adding),
        MergeSide::Theirs => (adding, removing),
    };
    check_merge(&[FileVersions {
        path,
        base,
        ours,
        theirs,
        merged,
    }])
}

fn found_at(path: &str, case: &[String; 3], side: MergeSide) -> Vec<Finding> {
    let [base, removing, adding] = case;
    let (ours, theirs) = match side {
        MergeSide::Ours => (removing, adding),
        MergeSide::Theirs => (adding, removing),
    };
    let merge = merge_lines(base, ours, theirs, &Labels::default());
    assert!(merge.is_clean(), "not a clean merge:\n{}", merge.text);
    check_at(path, [base, removing, adding, &merge.text], side)
}

/// The one finding expected. `message` has `{R}` and `{A}` for the removing
/// and the adding side.
fn finding(path: &str, message: &str, side: MergeSide) -> Finding {
    let (r, a) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::BrokenReference,
        symbol: "build".to_string(),
        side: Some(side),
        message: message.replace("{R}", r).replace("{A}", a),
    }
}

fn reports_at(path: &str, name: &str, case: &[String; 3], message: &str) {
    for side in SIDES {
        let want = finding(path, message, side);
        assert_eq!(found_at(path, case, side), [want], "{name}, {side:?}");
    }
}

fn reports(name: &str, case: &[String; 3], message: &str) {
    reports_at(PATH, name, case, message);
}

fn silent(name: &str, case: &[String; 3]) {
    for side in SIDES {
        assert_eq!(found_at(PATH, case, side), [], "{name}, {side:?}");
    }
}

#[test]
fn a_copy_from_a_renamed_stage_is_reported() {
    let bead = case(COPY);
    reports("bead", &bead, RENAMED);

    // The same through the merge that `yonk merge` runs.
    let [base, removing, adding] = &bead;
    for (ours, theirs, side) in [
        (removing, adding, MergeSide::Ours),
        (adding, removing, MergeSide::Theirs),
    ] {
        let opts = MergeOptions::default();
        let out = merge_files(Path::new(PATH), base, ours, theirs, &opts).unwrap();
        let got = check_at(PATH, [base, removing, adding, out.text()], side);
        assert_eq!(got, [finding(PATH, RENAMED, side)], "{}", out.text());
    }

    reports("CRLF", &bead.clone().map(|s| s.replace('\n', "\r\n")), RENAMED);
    reports("BOM", &bead.clone().map(|s| format!("\u{feff}{s}")), RENAMED);
    reports("no last newline", &bead.clone().map(|s| s.trim_end().to_string()), RENAMED);
    for path in [
        "docker/Dockerfile",
        "Dockerfile.dev",
        "api.Dockerfile",
        "api.dockerfile",
        "Containerfile",
    ] {
        reports_at(path, path, &bead, RENAMED);
    }
}

#[test]
fn every_kind_of_change_and_use_is_reported() {
    let uses = [
        ("COPY --chown=a:b --from=build /x /x\n", "COPY --from=build"),
        ("copy --from=build /x /x\n", "COPY --from=build"),
        (
            "COPY --chown=a:b \\\n  # why\n\n  --from=build /x /x\n",
            "COPY --from=build",
        ),
        ("COPY --from=bu\\\nild /x /x\n", "COPY --from=build"),
        (
            "RUN --mount=type=bind,from=build,target=/x ls\n",
            "RUN --mount=..,from=build",
        ),
        (
            "RUN --network=none --mount=type=cache,target=/c,From=build ls\n",
            "RUN --mount=..,from=build",
        ),
        ("FROM build AS test\n", "FROM build"),
        ("FROM --platform=$P build\n", "FROM build"),
        // One finding for a name, for its first use.
        (
            "COPY --from=build /x /x\nRUN --mount=from=build ls\n",
            "COPY --from=build",
        ),
    ];
    for (added, shown) in uses {
        let message = format!("{{R}} renamed the stage `build` to `builder`, but {{A}} added `{shown}`");
        reports(added, &case(added), &message);

        let mut removed = case(added);
        removed[1] = file("", "");
        let message = format!("{{R}} removed the stage `build`, but {{A}} added `{shown}`");
        reports(added, &removed, &message);
    }
}

#[test]
fn only_a_certain_rename_is_called_one() {
    let removed = "{R} removed the stage `build`, but {A} added `COPY --from=build`";
    for first in [
        "FROM debian AS builder\nRUN echo 1\n\n", // another image
        "FROM alpine\nRUN echo 1\n\n",            // no name
    ] {
        reports(first, &[file(BUILD, ""), file(first, ""), file(BUILD, COPY)], removed);
    }
}

#[test]
fn names_are_compared_without_case() {
    let first = "FROM alpine as Build\nRUN echo 1\n\n";
    let added = file(first, "COPY --from=BUILD /x /x\n");
    reports(
        "case",
        &[file(first, ""), file(BUILDER, ""), added],
        "{R} renamed the stage `build` to `builder`, but {A} added `COPY --from=BUILD`",
    );
    let recased = "FROM alpine AS BUILD\nRUN echo 1\n\n";
    silent("only the case changed", &[file(BUILD, ""), file(recased, ""), file(BUILD, COPY)]);
}

#[test]
fn a_second_use_is_reported_when_the_first_was_renamed() {
    let with = |name: &str, added: &str| {
        format!(
            "FROM alpine AS {name}\nRUN echo 1\n\nFROM alpine\nCOPY --from={name} /a /a\n\
             RUN echo 3\nRUN echo 4\n{added}CMD [\"sh\"]\n"
        )
    };
    let (base, removing) = (with("build", ""), with("builder", ""));
    for added in [COPY, "COPY --from=build /a /a\n"] {
        reports(added, &[base.clone(), removing.clone(), with("build", added)], RENAMED);
    }
}

#[test]
fn what_is_no_use_of_the_stage_is_silent() {
    for added in [
        "COPY --from=busybox /x /x\n", // an image: never a stage
        "COPY --from=build:1 /x /x\n",
        "COPY --from=org/build /x /x\n",
        "COPY --from=0 /x /x\n",
        "COPY --from=$S /x /x\n",
        "COPY --from=${S} /x /x\n",
        "RUN --mount=type=bind,from=$S,target=/x ls\n",
        "COPY --from=build\\\ner /x /x\n",
        "COPY build /x\n",
        "COPY -- --from=build /x\n",
        "RUN tool --from=build\n",
        "# COPY --from=build /x /x\n",
    ] {
        silent(added, &case(added));
    }
}

#[test]
fn a_use_before_the_stage_is_silent() {
    let with = |first: &str, name: &str| {
        format!("FROM alpine\nRUN echo 0\n{first}RUN echo 1\n\nFROM alpine AS {name}\nRUN echo 2\nRUN echo 3\n")
    };
    let above = [with("", "build"), with("", "builder"), with(COPY, "build")];
    silent("above", &above);

    let with = |name: &str, last: &str| {
        format!("FROM alpine\nRUN echo 0\n\nFROM alpine AS {name}\nRUN echo 2\nRUN echo 3\n{last}")
    };
    let inside = [with("build", ""), with("builder", ""), with("build", COPY)];
    silent("inside the stage itself", &inside);

    // The same instruction above and below: which one is new can't be told.
    let with = |name: &str, first: &str, last: &str| {
        format!(
            "FROM alpine\nRUN echo 0\n{first}RUN echo 1\n\nFROM alpine AS {name}\nRUN echo 2\n\n\
             FROM alpine\nRUN echo 3\n{last}"
        )
    };
    let both = [
        with("build", "", ""),
        with("builder", "", ""),
        with("build", COPY, COPY),
    ];
    silent("above and below", &both);
}

#[test]
fn one_side_alone_or_broken_before_is_silent() {
    let other = file(BUILD, "").replace("echo 2", "echo two");
    silent("both on one side", &[file(BUILD, ""), file(BUILDER, COPY), other.clone()]);
    silent("only the rename", &[file(BUILD, ""), file(BUILDER, ""), other.clone()]);
    silent("only the use", &[file(BUILD, ""), other, file(BUILD, COPY)]);

    // Base has a use, and the removing side leaves it.
    let with = |first: &str, added: &str| {
        file(first, added).replace("RUN echo 2\n", "RUN echo 2\nCOPY --from=build /a /a\n")
    };
    silent("left its own use", &[with(BUILD, ""), with(BUILDER, ""), with(BUILD, COPY)]);
    // The using side adds nothing new.
    let other = with(BUILD, "").replace("echo 3", "echo three");
    silent("use in base", &[with(BUILD, ""), with(BUILDER, ""), other]);

    // `build` was no stage in base, or on the using side.
    let tools = "FROM alpine AS other\nRUN echo 1\n\n";
    silent("undeclared in base", &[file(tools, ""), file(BUILDER, ""), file(tools, COPY)]);

    // The using side declares the stage a second time, so the merge has it.
    let again = format!("FROM alpine AS build\n{COPY}");
    silent("still declared", &case(&again));
}

#[test]
fn what_cannot_be_read_is_silent() {
    for line in [
        "RUN cat <<EOF\nCOPY --from=build /x /x\nEOF\n",
        "# Escape = `\n",
        "{{ include \"x\" }}\n",
        "FROM a b\n",
        "FROM a AS $S\n",
        "FROM a AS b c\n",
        "FROM \"a\"\n",
        "RUN echo \\\\\n",
        "COPY --from=\"build\" /x /x\n",
    ] {
        // In all versions, and only where the use is added.
        silent(line, &case(COPY).map(|s| format!("{line}{s}")));
        silent(line, &case(&format!("{line}{COPY}")));
    }

    let [base, removing, adding] = case(COPY);
    let marked = file(BUILDER, &format!("<<<<<<< ours\n=======\n{COPY}>>>>>>> theirs\n"));
    for side in SIDES {
        let got = check_at(PATH, [&base, &removing, &adding, &marked], side);
        assert_eq!(got, [], "conflict markers");
        for path in ["notes.txt", "Dockerfiles", "MyDockerfile", "Dockerfile/x"] {
            assert_eq!(found_at(path, &case(COPY), side), [], "{path}");
        }
    }
}

#[test]
fn odd_text_does_not_panic() {
    let odd = [
        "",
        "FROM",
        "FROM --",
        "FROM x AS",
        "COPY",
        "COPY --from=",
        "COPY --from=build /x /x",
        "RUN --mount=",
        "RUN --mount=,=,from=",
        "RUN --mount=from=build",
        "\\",
        "\\\n\\",
        "--",
        "é",
        "COPY --from=é",
        "#",
        "\u{feff}",
    ];
    let good = file(BUILD, "");
    for text in odd {
        for (i, side) in (0..5).zip(SIDES.into_iter().cycle()) {
            let changed = [1, 2, 3].map(|n| format!("{text}\n{}", "RUN a\n".repeat(n)));
            let mut all = [text, &changed[0], &changed[1], &changed[2]];
            // One version at a time is a good file; at 4, none is.
            if let Some(version) = all.get_mut(i) {
                *version = &good;
            }
            assert_eq!(check_at(PATH, all, side), [], "{text:?}");
        }
    }
}
