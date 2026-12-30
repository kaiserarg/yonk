//! Both sides add one name to a block of a `.prisma` file, at places git's
//! line merge keeps apart: its clean merge holds the name twice, which
//! `prisma validate` refuses. Yonk conflicts. It also conflicts where git's
//! clean merge puts a name one side added into another block than that side did,
//! or loses it from its own block because a similar one already has it.
//! Everything else stays exactly as git merges it.

use std::path::Path;

use yonk_core::line::{self, merge_lines_with_options, DiffAlgorithm, Labels};
use yonk_core::merge::{merge_files_report, MergeReport};
use yonk_core::{MergeOptions, MergeOutcome};

const PATH: &str = "prisma/schema.prisma";
const DIFFS: [DiffAlgorithm; 2] = [DiffAlgorithm::Myers, DiffAlgorithm::Histogram];

/// The block of the bead's case.
const HEAD: &str = "model T {\n";
const BODY: &str = "  id Int @id\n  c Int\n  d Int\n  e Int\n";
const TAIL: &str = "}\n";

fn options(diff_algorithm: DiffAlgorithm) -> MergeOptions {
    MergeOptions {
        line: line::MergeOptions {
            diff_algorithm,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn report([b, o, t]: [&str; 3], diff: DiffAlgorithm) -> MergeReport {
    merge_files_report(Path::new(PATH), b, o, t, &options(diff)).expect("merges")
}

fn git([b, o, t]: [&str; 3], diff: DiffAlgorithm) -> line::LineMerge {
    merge_lines_with_options(b, o, t, &Labels::default(), &options(diff).line)
}

/// Run `check` for both side orders and both line diffs.
fn each([b, o, t]: [&str; 3], mut check: impl FnMut([&str; 3], DiffAlgorithm)) {
    for diff in DIFFS {
        check([b, o, t], diff);
        check([b, t, o], diff);
    }
}

fn refs(s: &[String; 3]) -> [&str; 3] {
    [&s[0], &s[1], &s[2]]
}

/// `head`, `body` and `tail`, with `top` added above the body by one side and
/// `end` below it by the other.
fn within(head: &str, body: &str, tail: &str, top: &str, end: &str) -> [String; 3] {
    [
        format!("{head}{body}{tail}"),
        format!("{head}{top}{body}{tail}"),
        format!("{head}{body}{end}{tail}"),
    ]
}

/// [`within`] the bead's model.
fn in_model(top: &str, end: &str) -> [String; 3] {
    within(HEAD, BODY, TAIL, top, end)
}

/// Git merges `sides` cleanly with both additions; Yonk refuses that with one
/// conflict that names `key`.
fn assert_refused(sides: &[String; 3], key: &str) {
    each(refs(sides), |sides, diff| {
        let lm = git(sides, diff);
        assert!(lm.is_clean(), "git is clean: {sides:?}");
        let both = sides[1].len() + sides[2].len() - sides[0].len();
        assert_eq!(lm.text.len(), both, "git keeps both: {sides:?}");
    });
    assert_conflicts(sides, key);
}

/// Git merges `sides` cleanly; Yonk refuses that with one conflict that names
/// `key`.
fn assert_conflicts(sides: &[String; 3], key: &str) {
    each(refs(sides), |sides, diff| {
        assert!(git(sides, diff).is_clean(), "git is clean: {sides:?}");
        let r = report(sides, diff);
        let MergeOutcome::Conflict { merged, conflicts } = &r.outcome else {
            panic!("{diff:?}: {r:?}");
        };
        assert_eq!(*conflicts, 1);
        assert!(merged.contains(sides[1]), "keeps ours");
        assert!(merged.contains(sides[2]), "keeps theirs");
        let marker = format!(
            "<<<<<<< ours (yonk: git's line merge doubles, misplaces or loses key `{key}`)"
        );
        assert_eq!(merged.lines().next(), Some(marker.as_str()));
        assert!(r.refused_clean);
        assert_eq!(r.line_conflicts, Some(0));
        assert_eq!((r.breaks, &r.config_break), (0, &None));
    });
}

/// Git merges `sides` cleanly, and Yonk keeps that byte for byte.
fn assert_as_git(sides: &[String; 3]) {
    each(refs(sides), |sides, diff| {
        let lm = git(sides, diff);
        assert!(lm.is_clean(), "git is clean: {sides:?}");
        let r = report(sides, diff);
        assert_eq!(r.outcome, MergeOutcome::Clean(lm.text), "{diff:?}");
        assert!(!r.refused_clean);
    });
}

#[test]
fn different_types_conflict() {
    let crlf = |s: String| s.replace('\n', "\r\n");
    let values = "  A\n  B\n  C\n  D\n";
    for (sides, key) in [
        (in_model("  n Int\n", "  n String\n"), "T.n"),
        (in_model("  n Int @id\n", "  n String?\n"), "T.n"),
        // The marker names the first of several names.
        (in_model("  z Int\n  n Int\n", "  n Int[]\n  z Int[]\n"), "T.n"),
        (
            within("type T {\n", BODY, TAIL, "  n Int\n", "  n String\n"),
            "T.n",
        ),
        (
            within("view T {\n", BODY, TAIL, "  n Int\n", "  n String\n"),
            "T.n",
        ),
        (
            within("enum E {\n", values, TAIL, "  N\n", "  N @map(\"n\")\n"),
            "E.N",
        ),
    ] {
        assert_refused(&sides, key);
        assert_refused(&sides.map(crlf), key);
    }
}

/// Prisma has no nested blocks: the nearest is a block among others.
#[test]
fn a_block_among_others_conflicts() {
    let head = "// a } \" comment\n\
        datasource db {\n  provider = \"postgresql\"\n  url = \"postgres://u:p@h/{db}\"\n}\n\n\
        generator client {\n  provider = \"prisma-client-js\"\n  previewFeatures = [\n    \"views\",\n    \"n\"\n  ]\n}\n\n\
        enum E {\n  n\n}\n\nmodel T {\n";
    let tail = "}\n\nmodel U {\n  id Int @id\n  n Int\n}\n";
    let sides = within(head, BODY, tail, "  n Int\n", "  n String\n");
    assert_refused(&sides, "T.n");
}

#[test]
fn brackets_strings_and_comments_hide_nothing() {
    for extra in [
        "  @@index([\n    c,\n    d\n  ])\n",
        "  s String @default(\"} // {\")\n",
        "  s String @default(\"\\\"}\")\n",
        "  /* } */\n",
        "  /* {\n  } \" */\n",
        "  // } \" /*\n",
        "  /// it's {\n",
        "  r R @relation(\n    fields: [c],\n    references: [id]\n  )\n",
    ] {
        for body in [
            format!("{extra}{BODY}"),
            format!("{BODY}{extra}"),
            format!("  a Int\n  b Int\n{extra}{BODY}"),
        ] {
            let sides = within(HEAD, &body, TAIL, "  n Int\n", "  n String\n");
            assert_refused(&sides, "T.n");
        }
    }
}

#[test]
fn a_renamed_block_conflicts_under_its_new_name() {
    let mut sides = in_model("  n Int\n", "  n String\n");
    sides[1] = sides[1].replace("model T", "model Renamed");
    assert_refused(&sides, "Renamed.n");
}

#[test]
fn two_blocks_are_not_mixed_up() {
    let a = "model A {\n  id Int @id\n  c Int\n";
    let b = "}\n\nmodel B {\n  x Int @id\n  y Int\n  z Int\n";
    // Each block gets the name once.
    assert_as_git(&[
        format!("{a}{b}}}\n"),
        format!("{a}  n Int\n{b}}}\n"),
        format!("{a}{b}  n String\n}}\n"),
    ]);
    // Only the second gets it twice.
    let head = "model A {\n  id Int @id\n  n Int\n}\n\nmodel B {\n";
    let sides = within(head, BODY, TAIL, "  n Int\n", "  n String\n");
    assert_refused(&sides, "B.n");
}

#[test]
fn the_same_line_is_never_kept_twice() {
    assert_refused(&in_model("  n Int\n", "  n Int\n"), "T.n");
    // Added at the same place, git keeps it once.
    let mut same = in_model("  a Int\n", "  n Int\n");
    same[1] = format!("{HEAD}  a Int\n{BODY}  n Int\n{TAIL}");
    assert_as_git(&same);
    each(refs(&same), |sides, diff| {
        let r = report(sides, diff);
        assert_eq!(r.outcome.text().matches("  n Int\n").count(), 1, "{r:?}");
    });
}

/// A `model` with `fields`, one per line.
fn model(name: &str, fields: &[&str]) -> String {
    let fields: String = fields.iter().map(|f| format!("  {f}\n")).collect();
    format!("model {name} {{\n{fields}}}\n")
}

const ID: &str = "id Int @id";
const NAME: &str = "name String";
const CREATED: &str = "createdAt DateTime";
const SLUG: &str = "slug String";
const TITLE: &str = "title String";
const MADE: &str = "made DateTime";

/// Ours adds a `User` like `Post` just above it and changes `Post`; theirs adds
/// `slug` to `Post`. Git matches base's `Post` with `User`.
fn similar_model_above() -> [String; 3] {
    let user = model("User", &[ID, NAME, CREATED]);
    [
        model("Post", &[ID, NAME, CREATED]),
        format!("{user}\n{}", model("Post", &[ID, TITLE])),
        model("Post", &[ID, NAME, CREATED, SLUG]),
    ]
}

/// The bead's case, on its own, with git's wrong result written out.
#[test]
fn a_field_in_a_similar_model_above_conflicts() {
    let sides = similar_model_above();
    let wrong = format!(
        "{}\n{}",
        model("User", &[ID, NAME, CREATED, SLUG]),
        model("Post", &[ID, TITLE])
    );
    each(refs(&sides), |sides, diff| {
        assert_eq!(git(sides, diff).text, wrong, "{diff:?}");
    });
    assert_refused(&sides, "User.slug");
}

#[test]
fn a_name_in_the_wrong_block_conflicts() {
    let crlf = |s: String| s.replace('\n', "\r\n");
    let [base, ours, theirs] = similar_model_above();
    let user = model("User", &[ID, NAME, CREATED]);
    let among = |s: String| {
        let (tag, zed) = (model("Tag", &[ID, "t Int"]), model("Zed", &[ID, "z Int"]));
        format!("{tag}\n{s}\n{zed}")
    };
    let values = |name: &str, values: &str| format!("enum {name} {{\n{values}}}\n");
    for (sides, key) in [
        // `Post` only loses a field.
        (
            [
                base.clone(),
                format!("{user}\n{}", model("Post", &[ID, NAME])),
                theirs,
            ],
            "User.slug",
        ),
        // The new field is not the last one.
        (
            [base, ours, model("Post", &[ID, NAME, SLUG, CREATED])],
            "User.slug",
        ),
        (similar_model_above().map(among), "User.slug"),
        (
            [
                values("A", "  X\n  Y\n  Z\n"),
                format!(
                    "{}\n{}",
                    values("B", "  X\n  Y\n  Z\n"),
                    values("A", "  X\n  Q\n")
                ),
                values("A", "  X\n  Y\n  Z\n  N\n"),
            ],
            "B.N",
        ),
    ] {
        assert_refused(&sides, key);
        assert_refused(&sides.map(crlf), key);
    }
    assert_refused(&similar_model_above().map(crlf), "User.slug");
}

/// The similar model already has the new field: git takes the two added lines
/// for one, and `Post` never gets its own.
#[test]
fn a_field_lost_to_a_similar_model_conflicts() {
    let crlf = |s: String| s.replace('\n', "\r\n");
    let base = model("Post", &[ID, NAME, CREATED]);
    let post = model("Post", &[ID, TITLE]);
    let early = [ID, SLUG, NAME, CREATED];
    let late = [ID, NAME, CREATED, SLUG];
    for (ours, theirs) in [
        // `User` above `Post`, and below it.
        (
            format!("{}\n{post}", model("User", &early)),
            model("Post", &early),
        ),
        (
            format!("{post}\n{}", model("User", &late)),
            model("Post", &late),
        ),
    ] {
        let sides = [base.clone(), ours, theirs];
        // Git's wrong result is all of ours, without a trace of theirs.
        for diff in DIFFS {
            assert_eq!(git(refs(&sides), diff).text, sides[1], "{diff:?}");
        }
        assert_conflicts(&sides, "Post.slug");
        assert_conflicts(&sides.clone().map(crlf), "Post.slug");
        // The same where the merge is neither side.
        let tag = model("Tag", &[ID, "t Int"]);
        let [b, o, t] = sides.map(|s| format!("{tag}\n{s}"));
        let t = t.replace("  t Int\n", "  t Int\n  u Int\n");
        assert_conflicts(&[b, o, t], "Post.slug");
    }
}

#[test]
fn a_field_in_its_own_model_stays_clean() {
    let tag = model("Tag", &[ID, "t Int"]);
    let post = model("Post", &[ID, NAME, CREATED]);
    let slug = model("Post", &[ID, NAME, CREATED, SLUG]);
    let zed = model("Zed", &[ID, "z Int"]);
    let user = model("User", &[ID, NAME, CREATED]);
    let article = post.replace("Post", "Article");
    let base = format!("{tag}\n{post}\n{zed}");
    let theirs = format!("{tag}\n{slug}\n{zed}");
    let mut cases = Vec::new();
    // Ours, and the block that holds the new field.
    for (ours, block) in [
        // A field in another model.
        (
            format!("{tag}\n{post}\n{}", model("Zed", &[ID, "z Int", "y Int"])),
            slug.clone(),
        ),
        // A whole new model above.
        (format!("{tag}\n{user}\n{post}\n{zed}"), slug.clone()),
        // Renamed, also with a new model below that shares no field with it.
        (
            format!("{tag}\n{article}\n{zed}"),
            slug.replace("Post", "Article"),
        ),
        (
            format!("{tag}\n{article}\n{}\n{zed}", model("New", &["code Int @id", "q Int"])),
            slug.replace("Post", "Article"),
        ),
        // Moved up.
        (format!("{post}\n{tag}\n{zed}"), slug.clone()),
    ] {
        cases.push(([base.clone(), ours, theirs.clone()], block));
    }
    // Moved down: long enough that git takes `Zed` as the block that moved.
    let (body, likes) = ("body String", "likes Int");
    let post = model("Post", &[ID, NAME, CREATED, body, likes]);
    let slug = model("Post", &[ID, NAME, SLUG, CREATED, body, likes]);
    cases.push((
        [
            format!("{tag}\n{post}\n{zed}"),
            format!("{tag}\n{zed}\n{post}"),
            format!("{tag}\n{slug}\n{zed}"),
        ],
        slug,
    ));
    for (sides, block) in cases {
        assert_as_git(&sides);
        each(refs(&sides), |sides, diff| {
            let r = report(sides, diff);
            assert!(r.outcome.text().contains(&block), "{r:?}");
        });
    }
}

/// One side renames a model, and the other removes or renames a field in it.
#[test]
fn a_change_to_a_renamed_model_stays_clean() {
    let crlf = |s: String| s.replace('\n', "\r\n");
    let among = |s: String| {
        let (tag, zed) = (model("Tag", &[ID, "t Int"]), model("Zed", &[ID, "z Int"]));
        format!("{tag}\n{s}\n{zed}")
    };
    let fields = [ID, NAME, CREATED];
    let base = model("Post", &fields);
    let ours = model("Article", &fields);
    let (less, made) = ([ID, NAME], [ID, NAME, MADE]);
    let removal = [base.clone(), ours.clone(), model("Post", &less)];
    let rename = [base.clone(), ours.clone(), model("Post", &made)];
    let below = format!("{ours}\n{}", model("New", &["code Int @id", "q Int"]));
    // The versions, and the fields of the merged `Article`.
    let cases: [(_, &[&str]); 6] = [
        (removal.clone(), &less),
        (rename.clone(), &made),
        // Both renamed the model.
        ([base.clone(), ours, model("Article", &less)], &less),
        (removal.map(among), &less),
        (rename.map(among), &made),
        // Also with a new model below that shares no field with it.
        ([base, below, model("Post", &less)], &less),
    ];
    for (sides, fields) in cases {
        let article = model("Article", fields);
        for (sides, article) in [
            (sides.clone(), article.clone()),
            (sides.map(crlf), crlf(article)),
        ] {
            assert_as_git(&sides);
            each(refs(&sides), |sides, diff| {
                let r = report(sides, diff);
                assert!(r.outcome.text().contains(&article), "{r:?}");
            });
        }
    }
}

/// Theirs removes or renames a field of `Post`, and git does that in the new
/// `User` instead.
#[test]
fn a_change_that_lands_in_a_similar_model_conflicts() {
    let fields = [ID, NAME, CREATED];
    let user = model("User", &fields);
    let ours = format!("{user}\n{}", model("Post", &[ID, TITLE]));
    for (theirs, key) in [
        (model("Post", &[ID, NAME]), "User.createdAt"),
        (model("Post", &[ID, NAME, MADE]), "User.made"),
    ] {
        assert_conflicts(&[model("Post", &fields), ours.clone(), theirs], key);
    }
}

/// Ours adds a `User` like `Post`, and renames and reworks `Post` to `Article`.
/// Git makes theirs' change to `Post` in `User`. The names look the same as
/// `Post` renamed to `User` beside a new `Article`, so neither is certain.
#[test]
fn a_similar_model_beside_a_renamed_one_conflicts() {
    let crlf = |s: String| s.replace('\n', "\r\n");
    let fields = [ID, NAME, CREATED];
    let base = model("Post", &fields);
    let user = model("User", &fields);
    let article = model("Article", &[ID, TITLE]);
    let above = format!("{user}\n{article}");
    let below = format!("{article}\n{user}");
    // `Post` renamed, with a new model that shares only `id`.
    let new = format!(
        "{}\n{}",
        model("Article", &fields),
        model("New", &[ID, "q Int"])
    );
    let slug = model("Post", &[ID, NAME, CREATED, SLUG]);
    let less = model("Post", &[ID, NAME]);
    let made = model("Post", &[ID, NAME, MADE]);

    let sides = [base.clone(), above.clone(), slug.clone()];
    let wrong = format!(
        "{}\n{article}",
        model("User", &[ID, NAME, CREATED, SLUG])
    );
    each(refs(&sides), |sides, diff| {
        assert_eq!(git(sides, diff).text, wrong, "{diff:?}");
    });

    for (ours, theirs, key) in [
        (&above, &slug, "User.slug"),
        (&below, &slug, "User.slug"),
        (&new, &slug, "Article.slug"),
    ] {
        let sides = [base.clone(), ours.clone(), theirs.clone()];
        assert_refused(&sides, key);
        assert_refused(&sides.map(crlf), key);
    }
    for (ours, theirs, key) in [
        (&above, &less, "User.createdAt"),
        (&above, &made, "User.made"),
        (&below, &less, "User.createdAt"),
        (&new, &less, "Article.createdAt"),
    ] {
        let sides = [base.clone(), ours.clone(), theirs.clone()];
        assert_conflicts(&sides, key);
        assert_conflicts(&sides.map(crlf), key);
    }
}

/// Ours only renames two models that share a field, and theirs changes one.
#[test]
fn a_change_beside_two_renamed_models_stays_clean() {
    let crlf = |s: String| s.replace('\n', "\r\n");
    let fields = [ID, NAME, CREATED];
    let two = |post: &str, fields: &[&str], tag: &str| {
        format!("{}\n{}", model(post, fields), model(tag, &[ID, "t Int"]))
    };
    let changes: [&[&str]; 2] = [&[ID, NAME, CREATED, SLUG], &[ID, NAME]];
    for changed in changes {
        let sides = [
            two("Post", &fields, "Tag"),
            two("Article", &fields, "Label"),
            two("Post", changed, "Tag"),
        ];
        let want = two("Article", changed, "Label");
        for (sides, want) in [(sides.clone(), want.clone()), (sides.map(crlf), crlf(want))] {
            assert_as_git(&sides);
            each(refs(&sides), |sides, diff| {
                assert_eq!(report(sides, diff).outcome.text(), want, "{diff:?}");
            });
        }
    }
}

#[test]
fn a_wrong_block_is_not_judged_in_a_file_that_cant_be_read() {
    assert_as_git(&similar_model_above().map(|s| format!("table X {{\n}}\n{s}")));
    assert_as_git(&similar_model_above().map(|s| format!("{s}/* x\n")));
}

#[test]
fn everything_else_stays_as_git_merges_it() {
    let repeated = format!("  n Int\n  n String\n{BODY}");
    let once = format!("  n Int\n{BODY}");
    let (top, end) = ("  n Int\n", "  n String\n");
    let mut cases = vec![
        // Different names.
        in_model(top, "  m Int\n"),
        in_model(top, "  N Int\n"),
        // Comments and attributes are not fields.
        in_model("  // n Int\n", end),
        in_model("  /* n Int */\n", end),
        in_model("  @@index([c])\n", "  @@index([d])\n"),
        in_model(top, "  @@index([\n    n,\n    c\n  ])\n"),
        // Base repeats the name.
        within(HEAD, &repeated, TAIL, "  a Int\n", "  z Int\n"),
        // One side repeats it.
        in_model("  n Int\n  n String\n", "  z Int\n"),
        within(HEAD, &once, TAIL, "  a Int\n", end),
    ];
    // Nothing is judged in a file that can't be read.
    for head in [
        "table T {\n",
        "T {\n",
        "table X {\n}\nmodel T {\n",
        "model T {\n  { x\n",
        "model T {\n  s String @default(\"x)\n",
        "model T {\n  ?\n",
    ] {
        cases.push(within(head, BODY, TAIL, top, end));
    }
    for tail in ["", "}\n/* x\n", "}\n}\n", "}\nmodel U {\n"] {
        cases.push(within(HEAD, BODY, tail, top, end));
    }
    for sides in &cases {
        assert_as_git(sides);
    }
}

/// Where git conflicts, its conflicts are kept byte for byte.
#[test]
fn a_conflict_stays_the_same_conflict() {
    let model = |fields: &str| format!("{HEAD}{fields}{TAIL}");
    let cases = [
        ["  a Int\n", "  a String\n", "  a Float\n"],
        ["  a Int\n", "  a Int\n  n Int\n", "  a Int\n  n String\n"],
        ["", "  n Int\n", "  n String\n"],
        // Also where a name is added twice elsewhere.
        [
            "  a Int\n  b Int\n  c Int\n  d Int\n  e Int\n",
            "  n Int\n  a Int\n  b Int\n  c String\n  d Int\n  e Int\n",
            "  a Int\n  b Int\n  c Float\n  d Int\n  e Int\n  n String\n",
        ],
    ];
    for case in cases {
        each(refs(&case.map(model)), |sides, diff| {
            let lm = git(sides, diff);
            assert!(!lm.is_clean(), "{sides:?}");
            let want = MergeOutcome::Conflict {
                merged: lm.text,
                conflicts: lm.conflicts,
            };
            assert_eq!(report(sides, diff).outcome, want, "{sides:?}");
        });
    }
}

#[test]
fn odd_input_never_panics() {
    let odd = [
        "", "\"", "\\", "\"\\", "/*", "*/", "/", "//", "@@", "@", "(", "]", "{", "}", "é", "é É",
        "\r", "a\r\n", "\u{feff}", "model", "model T {", ":",
    ];
    for b in odd {
        for o in odd {
            for t in odd {
                report([b, o, t], DiffAlgorithm::Myers);
            }
        }
    }
    // The merge only reads names once git's result is clean: make it so.
    for x in odd {
        for y in odd {
            let sides = in_model(&format!("{x}\n  n Int\n"), &format!("  n String\n{y}\n"));
            each(refs(&sides), |sides, diff| {
                report(sides, diff);
            });
        }
    }
}
