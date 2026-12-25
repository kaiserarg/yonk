//! Bead yonk-1lp83.202: one side renames or removes an `ARG` or `ENV` of a
//! Dockerfile stage, the other adds a use of it to that stage. The merge is
//! clean and the value is silently empty. Every case runs with the removal on
//! either side.

use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions};

const PATH: &str = "Dockerfile";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];
const CURL: &str = "RUN curl x/$VER\n";
const RENAMED: &str = "{R} renamed `ARG VER` to `ARG VERSION`, but {A} added `RUN .. $VER`";
const REMOVED: &str = "{R} removed `ARG VER`, but {A} added `RUN .. $VER`";

/// A stage from `a` with `set` at its top and `added` at its end.
fn file(set: &str, added: &str) -> String {
    format!("FROM a\n{set}RUN one\nRUN two\nRUN three\nRUN four\n{added}")
}

/// Base, removing and adding side: `ARG VER=1` becomes `ARG VERSION=1`.
fn case(added: &str) -> [String; 3] {
    change("ARG VER=1\n", "ARG VERSION=1\n", added)
}

fn change(from: &str, to: &str, added: &str) -> [String; 3] {
    [file(from, ""), file(to, ""), file(from, added)]
}

/// `text` above the first stage of all versions.
fn above(text: &str, case: [String; 3]) -> [String; 3] {
    case.map(|s| format!("{text}{s}"))
}

/// The findings for base, removing side, adding side and merge.
fn check(all: [&str; 4], side: MergeSide) -> Vec<Finding> {
    let [base, removing, adding, merged] = all;
    let (ours, theirs) = match side {
        MergeSide::Ours => (removing, adding),
        MergeSide::Theirs => (adding, removing),
    };
    check_merge(&[FileVersions {
        path: PATH,
        base,
        ours,
        theirs,
        merged,
    }])
}

fn found(case: &[String; 3], side: MergeSide) -> Vec<Finding> {
    let [base, removing, adding] = case;
    let (ours, theirs) = match side {
        MergeSide::Ours => (removing, adding),
        MergeSide::Theirs => (adding, removing),
    };
    let merge = merge_lines(base, ours, theirs, &Labels::default());
    assert!(merge.is_clean(), "not a clean merge:\n{}", merge.text);
    check([base, removing, adding, &merge.text], side)
}

/// The finding expected. `message` has `{R}` and `{A}` for the removing and the
/// adding side.
fn finding(symbol: &str, message: &str, side: MergeSide) -> Finding {
    let (r, a) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(PATH.to_string()),
        kind: FindingKind::BrokenReference,
        symbol: symbol.to_string(),
        side: Some(side),
        message: message.replace("{R}", r).replace("{A}", a),
    }
}

fn reports(name: &str, case: &[String; 3], message: &str) {
    for side in SIDES {
        let want = finding("VER", message, side);
        assert_eq!(found(case, side), [want], "{name}, {side:?}");
    }
}

fn silent(name: &str, case: &[String; 3]) {
    for side in SIDES {
        assert_eq!(found(case, side), [], "{name}, {side:?}");
    }
}

/// Each of `added` is no use of a lost `VER`. The same stage with a plain use
/// is reported, so the silence comes from `added` alone.
fn silent_uses(added: &[&str]) {
    reports("control", &case(CURL), RENAMED);
    for added in added {
        silent(added, &case(added));
    }
}

#[test]
fn a_use_of_a_renamed_arg_is_reported() {
    let bead = change(
        "ARG VER=1\nRUN echo $VER\n",
        "ARG VERSION=1\nRUN echo $VERSION\n",
        CURL,
    );
    reports("bead", &bead, RENAMED);

    // The same through the merge that `yonk merge` runs.
    let [base, removing, adding] = &bead;
    for (ours, theirs, side) in [
        (removing, adding, MergeSide::Ours),
        (adding, removing, MergeSide::Theirs),
    ] {
        let opts = MergeOptions::default();
        let out = merge_files(Path::new(PATH), base, ours, theirs, &opts).unwrap();
        let got = check([base, removing, adding, out.text()], side);
        assert_eq!(got, [finding("VER", RENAMED, side)], "{}", out.text());
    }

    reports("CRLF", &bead.map(|s| s.replace('\n', "\r\n")), RENAMED);
}

#[test]
fn every_kind_of_declaration_is_reported() {
    let env = "{R} renamed `ENV VER` to `ENV VERSION`, but {A} added `RUN .. $VER`";
    let no_env = "{R} removed `ENV VER`, but {A} added `RUN .. $VER`";
    for (from, to, message) in [
        ("ARG VER=1\n", "", REMOVED),
        ("ARG VER\n", "", REMOVED),
        ("ARG VER\n", "ARG VERSION\n", RENAMED),
        ("arg VER=1\n", "arg VERSION=1\n", RENAMED),
        ("ARG A VER=1\n", "ARG A VERSION=1\n", RENAMED),
        // Which one it became can't be told.
        ("ARG VER=1\n", "ARG B=1 C=1\n", REMOVED),
        ("ARG VER=1 B=1\n", "ARG C=1\n", REMOVED),
        ("ARG VER=1\n", "ARG VERSION=2\n", REMOVED),
        ("ARG VER=1\n", "ENV VERSION=1\n", REMOVED),
        ("ENV VER=1\n", "ENV VERSION=1\n", env),
        ("ENV VER 1 2\n", "ENV VERSION 1 2\n", env),
        ("ENV A=\"x y\" VER='1 2'\n", "ENV A=\"x y\" VERSION='1 2'\n", env),
        ("ENV VER=1\n", "", no_env),
        ("ENV A=1 VER=1\n", "ENV A=1\n", no_env),
    ] {
        reports(from, &change(from, to, CURL), message);
    }
}

#[test]
fn every_kind_of_use_is_reported() {
    for (added, used) in [
        ("RUN curl x/${VER}\n", "RUN .. ${VER}"),
        ("run curl x/$VER\n", "RUN .. $VER"),
        ("RUN echo \"it's $VER\"\n", "RUN .. $VER"),
        ("RUN echo 'a' \"$VER\" # it's\n", "RUN .. $VER"),
        ("RUN echo \"$(cat $VER)\"\n", "RUN .. $VER"),
        ("RUN echo \\$VER $VER\n", "RUN .. $VER"),
        ("RUN a#b $VER\n", "RUN .. $VER"),
        ("RUN export A=1 && echo $VER\n", "RUN .. $VER"),
        ("RUN --network=none curl $VER\n", "RUN .. $VER"),
        ("RUN a && \\\n  # why\n  curl \\\n  x/$VER\n", "RUN .. $VER"),
        ("COPY --chown=a:b x-$VER /x\n", "COPY .. $VER"),
        ("ADD http://x/$VER /x\n", "ADD .. $VER"),
        ("WORKDIR /x/$VER\n", "WORKDIR .. $VER"),
        ("USER $VER\n", "USER $VER"),
        ("LABEL v=\"$VER\"\n", "LABEL .. $VER"),
        ("ENV X=$VER\n", "ENV .. $VER"),
        ("ARG X=${VER}\n", "ARG .. ${VER}"),
    ] {
        let message = RENAMED.replace("RUN .. $VER", used);
        reports(added, &case(added), &message);
    }
    reports("posix", &case(&format!("SHELL [\"/bin/bash\", \"-c\"]\n{CURL}")), RENAMED);
}

#[test]
fn each_stage_has_its_own_variables() {
    let first = "FROM b AS one\nRUN zero\n\n";
    reports("second stage", &above(first, case(CURL)), RENAMED);
    // An `ARG` above the first `FROM` is not set inside a stage.
    let global = change("ARG VER\n", "", CURL);
    reports("global", &above("ARG VER=1\n", global), REMOVED);
    let platform = case(CURL).map(|s| s.replace("FROM a", "FROM --platform=$BUILDPLATFORM a"));
    reports("platform", &platform, RENAMED);
    // Another stage that sets it is no help.
    reports("other stage", &above("FROM b AS one\nARG VER=1\n\n", case(CURL)), RENAMED);

    let twice = [("ARG VER=1\n", ""), ("ARG VERSION=1\n", ""), ("ARG VER=1\n", CURL)]
        .map(|(set, added)| format!("{0}\n{0}", file(set, added)));
    reports("in two stages", &twice, RENAMED);

    let next = |set: &str, added: &str| format!("{}\nFROM b\nRUN x\n{added}", file(set, ""));
    let other = [next("ARG VER=1\n", ""), next("", ""), next("ARG VER=1\n", CURL)];
    silent("use in another stage", &other);
}

#[test]
fn a_form_with_a_default_is_silent() {
    silent_uses(&[
        "RUN echo ${VER:-x}\n",
        "RUN echo ${VER-x}\n",
        "RUN echo ${VER:?e}\n",
        "RUN echo ${VER+x}\n",
        "RUN echo ${VER%.*}\n",
        "RUN echo ${#VER}\n",
        "RUN : ${VER:=x}; echo $VER\n",
        "WORKDIR /x/${VER:-x}\n",
    ]);
}

#[test]
fn a_name_the_command_sets_is_silent() {
    silent_uses(&[
        "RUN VER=2; echo $VER\n",
        "RUN export VER=2 && echo $VER\n",
        "RUN cat v | while read VER; do echo $VER; done\n",
        "RUN for VER in 1 2; do echo $VER; done\n",
        "RUN . ./env && echo $VER\n",
        "RUN (. ./env; echo $VER)\n",
        "RUN source env && echo $VER\n",
        "RUN eval \"$(env.sh)\" && echo $VER\n",
        "RUN export $(cat .env) && echo $VER\n",
        "RUN export \"$(cat .env)\" && echo $VER\n",
        "RUN export `cat .env` && echo $VER\n",
        "RUN --mount=type=secret,id=v,env=VER echo $VER\n",
    ]);
}

#[test]
fn a_name_that_is_set_elsewhere_is_silent() {
    for name in [
        "HTTP_PROXY",
        "https_proxy",
        "no_proxy",
        "TARGETARCH",
        "BUILDPLATFORM",
        "BUILDKIT_INLINE_CACHE",
        "SOURCE_DATE_EPOCH",
        "PATH",
        "LC_ALL",
        "NODE_VERSION",
    ] {
        let named = change(&format!("ARG {name}=1\n"), "", &format!("RUN echo ${name}\n"));
        silent(name, &named);
    }
    // Close to such a name, but not one.
    let near = change("ARG MY_PROXY=1\n", "", "RUN echo $MY_PROXY\n");
    for side in SIDES {
        let message = "{R} removed `ARG MY_PROXY`, but {A} added `RUN .. $MY_PROXY`";
        assert_eq!(found(&near, side), [finding("MY_PROXY", message, side)]);
    }

    // The old value came from the image.
    let from_image = change("ENV VER=/x:$VER\n", "", CURL);
    silent("in its own value", &from_image);
    silent("above", &change("RUN echo $VER\nENV VER=1\n", "RUN echo\n", CURL));
}

#[test]
fn a_base_stage_that_sets_it_is_silent() {
    let on = |image: &str, first: &str| {
        above(first, case(CURL).map(|s| s.replace("FROM a", &format!("FROM {image}"))))
    };
    for set in ["ARG VER=1", "ENV VER=1", "ENV VER 1", "ONBUILD ARG VER=1"] {
        let parent = format!("FROM x AS one\n{set}\n\n");
        silent(set, &on("one", &parent));
        silent(set, &on("ONE", &parent));
        silent(set, &on("two", &format!("{parent}FROM one AS two\nRUN x\n\n")));
    }
    reports("the parent doesn't", &on("one", "FROM x AS one\nARG B\n\n"), RENAMED);
}

#[test]
fn quoted_and_escaped_text_is_silent() {
    silent_uses(&[
        "RUN echo '$VER'\n",
        "RUN sh -c 'echo ${VER}'\n",
        "RUN echo \\$VER\n",
        "RUN echo \"\\$VER\"\n",
        "RUN echo \"$(echo '$VER')\"\n",
        "RUN echo \"`echo '$VER'`\"\n",
        "RUN echo $'$VER'\n",
        "ENV X='$VER'\n",
        "ENV X=\\$VER\n",
    ]);
}

#[test]
fn what_is_no_certain_use_is_silent() {
    silent_uses(&[
        "RUN echo $VERSION\n",
        "RUN echo $MY_VER\n",
        "RUN echo $ver\n",
        "RUN echo $$VER\n",
        "RUN echo x # $VER\n",
        "# RUN echo $VER\n",
        "RUN [\"echo\", \"$VER\"]\n",
        "COPY [\"$VER\", \"/x\"]\n",
        "COPY --chown=$VER x /x\n",
        "CMD echo $VER\n",
        "ENTRYPOINT echo $VER\n",
        "HEALTHCHECK CMD echo $VER\n",
        "ONBUILD RUN echo $VER\n",
        "RUN echo \"$VER\n",
        "RUN echo $VERé\n",
        "SHELL [\"pwsh\", \"-c\"]\nRUN echo $VER\n",
        "SHELL [\n RUN echo $VER\n",
    ]);

    for image in ["$IMAGE", "mcr.microsoft.com/windows/servercore", "x/nanoserver"] {
        silent(image, &case(CURL).map(|s| s.replace("FROM a", &format!("FROM {image}"))));
    }
    // The new image may set it.
    let [base, removing, adding] = case(CURL);
    let kept = |s: &str| s.replace("FROM a\n", "FROM a\nRUN zero\nRUN zero2\n");
    let moved = kept(&removing).replace("FROM a", "FROM b");
    silent("changed image", &[kept(&base), moved, kept(&adding)]);
}

#[test]
fn one_side_alone_or_broken_before_is_silent() {
    let set = "ARG VER=1\n";
    let new = "ARG VERSION=1\n";
    let other = file(set, "").replace("RUN two", "RUN 2");
    silent("both on one side", &[file(set, ""), file(new, CURL), other.clone()]);
    silent("only the rename", &[file(set, ""), file(new, ""), other.clone()]);
    silent("only the use", &[file(set, ""), other, file(set, CURL)]);

    let with = |set: &str, added: &str| file(set, added).replace("RUN one\n", "RUN x $VER\n");
    // The removing side leaves a use, so it was broken by itself.
    silent("left its own use", &[with(set, ""), with(new, ""), with(set, CURL)]);
    let edited = with(set, "").replace("RUN three", "RUN 3");
    silent("use in base", &[with(set, ""), with(new, ""), edited]);

    let late = |set: &str, first: &str| format!("FROM a\n{first}RUN one\nRUN two\n{set}RUN three\n");
    let above = [late(set, ""), late(new, ""), late(set, CURL)];
    silent("use above the ARG", &above);

    let again = format!("ARG VER=2\n{CURL}");
    silent("still declared", &case(&again));
    silent("arg became env", &change(set, "ENV VER=1\n", CURL));
    silent("never declared", &change("ARG B=1\n", "ARG C=1\n", CURL));
}

#[test]
fn doubt_about_variables_keeps_the_stage_finding() {
    let with = |name: &str, set: &str, added: &str| {
        format!("FROM a AS {name}\nRUN zero\n\n{}", file(set, added))
    };
    let added = format!("COPY --from=build /x /x\n{CURL}");
    let both = [
        with("build", "ARG VER=1\n", ""),
        with("builder", "ARG VERSION=1\n", ""),
        with("build", "ARG VER=1\n", &added),
    ];
    let message = "{R} renamed the stage `build` to `builder`, but {A} added `COPY --from=build`";
    for side in SIDES {
        assert_eq!(found(&both, side), [finding("build", message, side)]);
    }
}

#[test]
fn odd_text_does_not_panic() {
    let odd = [
        "ARG", "ENV", "ENV =", "ENV A", "ARG \"", "ARG =1", "ARG é=1", "ENV A=\\", "RUN $",
        "RUN ${", "RUN ${}", "RUN ${VER", "RUN '", "RUN \"$", "RUN é$VERé", "RUN $é", "RUN --",
        "RUN --x", "COPY --$VER", "SHELL", "SHELL [", "SHELL [\"", "SHELL []",
    ];
    let good = case(CURL);
    let [base, removing, adding] = &good;
    let merged = file("ARG VERSION=1\n", CURL);
    for text in odd {
        for i in 0..4 {
            let mut all = [base, removing, adding, &merged].map(String::clone);
            if let Some(version) = all.get_mut(i) {
                *version = version.replace("RUN two\n", &format!("RUN two\n{text}\n"));
            }
            for side in SIDES {
                check([&all[0], &all[1], &all[2], &all[3]], side);
            }
        }
        // Nothing but the odd line in the stage, and nothing else at all.
        for around in ["FROM a\n", ""] {
            let all = [1, 2, 3, 4].map(|n| format!("{around}{}{text}", "ARG VER\n".repeat(n)));
            for side in SIDES {
                assert_eq!(check([&all[0], &all[1], &all[2], &all[3]], side), [], "{text}");
            }
        }
    }
}
