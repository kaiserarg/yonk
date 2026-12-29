//! Each side adds different fields at one place of a model in a `.prisma`
//! file, where git's line merge conflicts: Yonk keeps both, ours first.
//! Everything uncertain stays exactly git's conflict.

use std::path::Path;

use yonk_core::line::{self, merge_lines_with_options, DiffAlgorithm, Labels};
use yonk_core::merge::{merge_files_report, MergeReport};
use yonk_core::{MergeOptions, MergeOutcome};

const PATH: &str = "prisma/schema.prisma";
const DIFFS: [DiffAlgorithm; 2] = [DiffAlgorithm::Myers, DiffAlgorithm::Histogram];

/// The fields of `model Boat` in base.
const BOAT: &str = "  id Int @id\n  hull String\n";
/// One new field each, which git can't merge.
const MAST: &str = "  mast Int\n";
const SAIL: &str = "  sail String?\n";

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

/// A schema whose `model Boat` holds `fields`, between other blocks.
fn schema(fields: &str) -> String {
    format!(
        "// Boats }} \" {{\n\
         datasource db {{\n  provider = \"postgresql\"\n  url      = env(\"DATABASE_URL\")\n}}\n\n\
         enum Colour {{\n  RED\n  BLUE @map(\"blue\") // }} \"\n}}\n\n\
         model Boat {{\n{fields}}}\n\n\
         model Crew {{\n  id   Int    @id\n  name String\n\n  @@map(\"crew\")\n}}\n"
    )
}

/// Git conflicts on `sides`, and Yonk merges them to `want`; with the sides
/// swapped, to `swapped`.
#[track_caller]
fn assert_clean([b, o, t]: [&str; 3], want: &str, swapped: &str) {
    for diff in DIFFS {
        for (sides, want) in [([b, o, t], want), ([b, t, o], swapped)] {
            assert!(!git(sides, diff).is_clean(), "git conflicts: {sides:?}");
            let r = report(sides, diff);
            assert_eq!(r.outcome, MergeOutcome::Clean(want.to_owned()), "{diff:?}");
        }
    }
}

/// Git conflicts on `sides` in both orders, and Yonk keeps that byte for byte.
#[track_caller]
fn assert_conflict([b, o, t]: [&str; 3]) {
    for diff in DIFFS {
        for sides in [[b, o, t], [b, t, o]] {
            let lm = git(sides, diff);
            assert!(!lm.is_clean(), "git conflicts: {sides:?}");
            let want = MergeOutcome::Conflict {
                merged: lm.text,
                conflicts: lm.conflicts,
            };
            assert_eq!(report(sides, diff).outcome, want, "{diff:?}: {sides:?}");
        }
    }
}

/// [`assert_clean`] for fields added below [`BOAT`].
#[track_caller]
fn fields_clean(ours: &str, theirs: &str) {
    assert_clean(
        [
            &schema(BOAT),
            &schema(&format!("{BOAT}{ours}")),
            &schema(&format!("{BOAT}{theirs}")),
        ],
        &schema(&format!("{BOAT}{ours}{theirs}")),
        &schema(&format!("{BOAT}{theirs}{ours}")),
    );
}

/// [`assert_conflict`] for lines added below [`BOAT`].
#[track_caller]
fn fields_conflict(ours: &str, theirs: &str) {
    assert_conflict([
        &schema(BOAT),
        &schema(&format!("{BOAT}{ours}")),
        &schema(&format!("{BOAT}{theirs}")),
    ]);
}

/// [`assert_conflict`] for a pair of fields that would merge, and `ours` and
/// `theirs` as the whole rest of the file.
#[track_caller]
fn rest_conflicts(base: &str, ours: &str, theirs: &str) {
    assert_conflict([
        &format!("{}{base}", schema(BOAT)),
        &format!("{}{ours}", schema(&format!("{BOAT}{MAST}"))),
        &format!("{}{theirs}", schema(&format!("{BOAT}{SAIL}"))),
    ]);
}

// ------------------------------------------------------------ keeps both

#[test]
fn different_fields_at_one_place_are_both_kept() {
    fields_clean(MAST, SAIL);
    fields_clean(
        "  mast Int @default(1) // tall { \"\n",
        "  sails Crew[] @relation(\"a {( b\")\n",
    );
    // Several fields a side, scalar types and enums of the file repeated.
    fields_clean(
        "  mast Int\n  hue Colour\n  code String @unique @map(\"mast_code\")\n",
        "  keel Int\n  trim Colour @default(BLUE)\n  size Unsupported(\"circle\")?\n",
    );
}

#[test]
fn fields_between_others_are_both_kept() {
    let at = |new: &str| {
        schema(&format!(
            "  id Int @id\n{new}  hull String\n\n  @@index([hull])\n"
        ))
    };
    assert_clean(
        [&at(""), &at(MAST), &at(SAIL)],
        &at(&format!("{MAST}{SAIL}")),
        &at(&format!("{SAIL}{MAST}")),
    );
}

#[test]
fn aligned_columns_are_not_an_edit() {
    let base = schema(BOAT);
    let aligned = "  id       Int     @id\n  hull     String\n";
    let ours = schema(&format!("{aligned}  mastSize Int\n"));
    let theirs = schema(&format!("{BOAT}{SAIL}"));
    assert_clean(
        [&base, &ours, &theirs],
        &schema(&format!("{aligned}  mastSize Int\n{SAIL}")),
        &schema(&format!("{aligned}{SAIL}  mastSize Int\n")),
    );
    // Both sides aligned them: ours stays.
    let other = "\tid\tInt\t@id\n\thull\tString\n";
    let theirs = schema(&format!("{other}{SAIL}"));
    assert_clean(
        [&base, &ours, &theirs],
        &schema(&format!("{aligned}  mastSize Int\n{SAIL}")),
        &schema(&format!("{other}{SAIL}  mastSize Int\n")),
    );
}

/// The shape of the real file: one side also adds models, and fields to other
/// models.
#[test]
fn additions_elsewhere_are_kept() {
    let new = "\nmodel Dock {\n  id Int @id\n  boats Berth[]\n\n  @@index([id])\n}\n";
    let with = |fields: &str, rest: &str| format!("{}{rest}", schema(&format!("{BOAT}{fields}")));
    assert_clean(
        [&with("", ""), &with(MAST, new), &with(SAIL, "")],
        &with(&format!("{MAST}{SAIL}"), new),
        &with(&format!("{SAIL}{MAST}"), new),
    );
}

#[test]
fn lines_both_sides_added_are_kept_once() {
    let pair = |crew: &str, boat: &str| {
        format!(
            "{}model Pay {{\n  id Int @id\n{crew}}}\n",
            schema(&format!("{BOAT}{boat}"))
        )
    };
    let (wide, tight) = (
        "  sum   Int\n  @@index([sum])\n",
        "  sum Int\n  @@index([sum])\n",
    );
    let both = |a: &str, b: &str| format!("{a}{b}");
    assert_clean(
        [&pair("", ""), &pair(wide, MAST), &pair(tight, SAIL)],
        &pair(wide, &both(MAST, SAIL)),
        &pair(tight, &both(SAIL, MAST)),
    );
}

// ------------------------------------------------------ stays a conflict

#[test]
fn the_same_field_name_conflicts() {
    for (ours, theirs) in [
        ("  mast Int\n", "  mast String\n"),
        ("  mast Int\n", "  mast Int?\n"),
        ("  mast Int\n", "  mast Int @default(1)\n"),
        ("  mast Int\n", "  mast Int // tall\n"),
        ("  mast Int\n  keel Int\n", "  sail Int\n  mast Int\n"),
        // Padding in a string is content.
        (
            "  mast String @default(\"a  b\")\n",
            "  mast String @default(\"a b\")\n",
        ),
    ] {
        fields_conflict(ours, theirs);
    }
}

#[test]
fn the_same_name_at_two_places_conflicts() {
    let sides = |top: &str, end: &str| {
        schema(&format!(
            "{top}  id Int @id\n  a Int\n  b Int\n  c Int\n{end}"
        ))
    };
    assert_conflict([
        &sides("", ""),
        &sides("  keel Int\n", MAST),
        &sides("", &format!("{SAIL}  keel Int\n")),
    ]);
}

#[test]
fn two_block_attributes_of_one_kind_conflict() {
    fields_conflict("\n  @@index([id])\n", "\n  @@index([hull])\n");
    fields_conflict("  @@index([id])\n", "  @@index([hull])\n");
    fields_conflict("  @@map(\"a\")\n", "  @@map(\"b\")\n");
    // At two places, beside fields that would merge.
    let sides = |top: &str, mid: &str, end: &str| {
        schema(&format!(
            "{top}  id Int @id\n  a Int\n  b Int\n{mid}  c Int\n  d Int\n  e Int\n{end}"
        ))
    };
    assert_conflict([
        &sides("", "", ""),
        &sides("  @@index([a])\n", MAST, ""),
        &sides("", SAIL, "  @@index([b])\n"),
    ]);
}

#[test]
fn a_removed_or_renamed_model_conflicts() {
    let base = schema(BOAT);
    let ours = schema(&format!("{BOAT}{MAST}"));
    let model = format!("model Boat {{\n{BOAT}}}\n\n");
    assert_conflict([&base, &ours, &base.replace(&model, "")]);
    let renamed = schema(&format!("{BOAT}{SAIL}")).replace("model Boat", "model Ship");
    assert_conflict([&base, &ours, &renamed]);
    let kind = schema(&format!("{BOAT}{SAIL}")).replace("model Boat", "view Boat");
    assert_conflict([&base, &ours, &kind]);
}

#[test]
fn an_edit_elsewhere_conflicts() {
    let base = schema(BOAT);
    let ours = schema(&format!("{BOAT}{MAST}"));
    let theirs = schema(&format!("{BOAT}{SAIL}"));
    for (from, to) in [
        ("  name String\n", "  name String?\n"),
        ("  name String\n", ""),
        ("  RED\n", "  GREEN\n"),
        ("// Boats", "// Ships"),
        ("  hull String\n", "  hull Int\n"),
    ] {
        assert!(theirs.contains(from), "{from:?}");
        assert_conflict([&base, &ours, &theirs.replace(from, to)]);
    }
}

#[test]
fn other_lines_at_one_place_conflict() {
    fields_conflict("  // tall\n  mast Int\n", SAIL);
    fields_conflict("\n  mast Int\n", SAIL);
    fields_conflict("  mast Int\n  @@index([id])\n", SAIL);
    // Enum values, whole models, fields of a composite type and settings.
    let block =
        |head: &str, line: &str, new: &str| format!("{}{head} {{\n{line}{new}}}\n", schema(BOAT));
    for (head, line, ours, theirs) in [
        ("enum Size", "  S\n", "  M\n", "  L\n"),
        ("type Spot", "  x Int\n", "  y Int\n", "  z Int\n"),
        (
            "generator js",
            "  a = \"b\"\n",
            "  c = \"d\"\n",
            "  e = \"f\"\n",
        ),
    ] {
        assert_conflict([
            &block(head, line, ""),
            &block(head, line, ours),
            &block(head, line, theirs),
        ]);
    }
    let base = schema(BOAT);
    assert_conflict([
        &base,
        &format!("{base}model A {{\n  id Int @id\n}}\n"),
        &format!("{base}model B {{\n  id Int @id\n}}\n"),
    ]);
}

#[test]
fn fields_that_clash_by_more_than_their_name_conflict() {
    for (ours, theirs) in [
        // One column.
        ("  mast Int @map(\"m\")\n", "  sail Int @map(\"m\")\n"),
        ("  mast Int\n", "  sail Int @map(name: \"mast\")\n"),
        ("  mast Int\n", "  Mast Int\n"),
        // The name of a field that has another column.
        ("  mast Int @map(\"m\")\n", "  m Int @map(\"x\")\n"),
        // Two relations to one model.
        (
            "  mast Crew @relation(fields: [id], references: [id])\n",
            "  sail Crew[]\n",
        ),
        // One constraint name.
        (
            "  mast Int @unique(map: \"u\")\n",
            "  sail Int @unique(map: \"u\")\n",
        ),
        (
            "  mast Int @default(autoincrement())\n",
            "  sail Int @default(autoincrement())\n",
        ),
    ] {
        fields_conflict(ours, theirs);
    }
}

/// Models `P` and `Q` with the lines `p` and `q` at their ends.
fn two_models(p: &str, q: &str) -> String {
    format!(
        "model P {{\n  id Int @id\n  a Int\n  b Int\n{p}}}\n\n\
         model Q {{\n  id Int @id\n  a Int\n  b Int\n{q}}}\n"
    )
}

/// [`rest_conflicts`] for lines added to `P` by ours and to `Q` by theirs.
#[track_caller]
fn models_conflict(p: &str, q: &str) {
    rest_conflicts(&two_models("", ""), &two_models(p, ""), &two_models("", q));
}

#[test]
fn one_explicit_constraint_name_conflicts() {
    // `name` on an index is an old way to write `map`.
    models_conflict(
        "  @@index([a], name: \"i\")\n",
        "  @@index([b], name: \"i\")\n",
    );
    models_conflict(
        "  @@index([a], name: \"i\")\n",
        "  @@index([b], map: \"i\")\n",
    );
    // A blank before the colon.
    fields_conflict(
        "  mast Int @unique(map : \"u\")\n",
        "  sail Int @unique(map : \"u\")\n",
    );
    fields_conflict(
        "  mast Int @unique(map: \"u\")\n",
        "  sail Int @unique(map\t:\"u\")\n",
    );
    let relation = |line: &str| {
        format!("  pId Int\n  {line} @relation(fields: [pId], references: [id], map : \"f\")\n")
    };
    models_conflict(&relation("c Crew"), &relation("c Crew"));
    // An escape can spell any name.
    fields_conflict(
        "  mast Int @unique(map: \"u\")\n",
        "  sail Int @unique(map: \"\\u0075\")\n",
    );
}

#[test]
fn a_name_equal_to_a_default_name_conflicts() {
    fields_conflict(
        "  mast Int @unique\n",
        "  sail Int @unique(map: \"Boat_mast_key\")\n",
    );
    fields_conflict(
        "  mast Int @unique @map(\"m\")\n",
        "  sail Int @unique(map: \"Boat_m_key\")\n",
    );
    for (p, name) in [
        ("  @@index([a])\n", "P_a_idx"),
        ("  @@index(fields: [a(sort: Desc), b])\n", "P_a_b_idx"),
        ("  @@unique([a, b])\n", "P_a_b_key"),
        ("  @@unique([a, b], name: \"zed\")\n", "P_a_b_key"),
        (
            "  c Crew @relation(fields: [a], references: [id])\n",
            "P_a_fkey",
        ),
        ("  c Int @default(1)\n", "P_c_df"),
        // It moves the default names of old lines.
        ("  @@map(\"t\")\n", "t_pkey"),
    ] {
        models_conflict(p, &format!("  @@index([b], map: \"{name}\")\n"));
    }
    // Two default names, the second pair equal only once cut to 63 bytes.
    fields_conflict(
        "  a_b Int @unique\n",
        "  a Int\n  b Int\n  @@unique([a, b])\n",
    );
    let long = "x".repeat(60);
    fields_conflict(
        &format!("  {long}1 Int @unique\n"),
        &format!("  {long}2 Int @unique\n"),
    );
}

#[test]
fn a_default_name_of_the_primary_key_conflicts() {
    let new = "\nmodel N {\n  id Int @id\n}\n";
    let old = two_models("", "");
    let theirs = two_models("", "  @@index([b], map: \"N_pkey\")\n");
    rest_conflicts(&old, &format!("{new}{old}"), &theirs);
}

#[test]
fn a_custom_key_name_equal_to_a_field_conflicts() {
    let sides = |top: &str, end: &str| {
        two_models("", "").replacen(
            "  a Int\n  b Int\n",
            &format!("{top}  a Int\n  b Int\n{end}"),
            1,
        )
    };
    let base = sides("", "");
    for (key, field) in [
        ("  @@unique([a, b], name: \"zed\")\n", "  zed Int\n"),
        ("  @@unique([a, b], name : \"zed\")\n", "  zed Int\n"),
        // The client calls this key `a_b`.
        ("  @@unique([a, b])\n", "  a_b Int\n"),
        // Prisma refuses that name even when the key has its own.
        ("  @@unique([a, b], name: \"zed\")\n", "  a_b Int\n"),
        (
            "  @@unique([a, b], name: \"zed\")\n",
            "  a_b Int @map(\"m\")\n",
        ),
    ] {
        rest_conflicts(&base, &sides("", key), &sides(field, ""));
    }
    let no_id = |text: String| text.replacen("  id Int @id\n", "  id Int\n", 1);
    for field in ["  zed Int\n", "  a_b Int\n", "  a_b Int @map(\"m\")\n"] {
        rest_conflicts(
            &no_id(base.clone()),
            &no_id(sides("", "  @@id([a, b], name: \"zed\")\n")),
            &no_id(sides(field, "")),
        );
    }
}

#[test]
fn one_join_table_conflicts() {
    // Implicit many-to-many relations of one name between different models.
    let sides = |boat: &str, p: &str, q: &str| {
        format!("{}{}", schema(&format!("{BOAT}{boat}")), two_models(p, q))
    };
    assert_conflict([
        &sides("", "", ""),
        &sides(
            "  ps P[] @relation(\"T\")\n",
            "  boats Boat[] @relation(\"T\")\n",
            "",
        ),
        &sides(
            "  qs Q[] @relation(name: \"T\")\n",
            "",
            "  boats Boat[] @relation(name: \"T\")\n",
        ),
    ]);
}

#[test]
fn different_constraint_names_are_both_kept() {
    fields_clean("  mast Int @unique\n", "  sail Int @unique\n");
    fields_clean(
        "  mast Int @unique(map: \"u\")\n",
        "  sail Int @unique(map: \"v\")\n",
    );
    fields_clean("  mast Int @unique\n", "  sail Int @unique(map: \"v\")\n");
    let with = |boat: &str, rest: &str| format!("{}{rest}", schema(&format!("{BOAT}{boat}")));
    // Names the base repeats are no clash; one side's key beside other fields.
    let twice = |p: &str, q: &str| {
        two_models(
            &format!("  @@index([a], map: \"i\")\n{p}"),
            &format!("  @@index([a], map: \"i\")\n{q}"),
        )
    };
    let (p, q) = ("  @@unique([a, b], name: \"zed\")\n", "  zed Int\n");
    assert_clean(
        [
            &with("", &twice("", "")),
            &with(MAST, &twice(p, "")),
            &with(SAIL, &twice("", q)),
        ],
        &with(&format!("{MAST}{SAIL}"), &twice(p, q)),
        &with(&format!("{SAIL}{MAST}"), &twice(p, q)),
    );
}

#[test]
fn two_datasources_conflict() {
    let block = |name: &str| format!("datasource {name} {{\n  provider = \"sqlite\"\n}}\n");
    let plain = |fields: &str, top: &str, end: &str| {
        format!("{top}model Boat {{\n{BOAT}{fields}}}\n\nmodel C {{\n  id Int @id\n}}\n{end}")
    };
    assert_conflict([
        &plain("", "", ""),
        &plain(MAST, &block("a"), ""),
        &plain(SAIL, "", &block("b")),
    ]);
}

/// [`schema`] with `fields` below [`BOAT`], `setting` in its datasource, and
/// `rest` as the rest of the file.
fn with_setting(setting: &str, fields: &str, rest: &str) -> String {
    let provider = "  provider = \"postgresql\"\n";
    let text = schema(&format!("{BOAT}{fields}"));
    assert!(text.contains(provider));
    format!(
        "{}{rest}",
        text.replacen(provider, &format!("{provider}{setting}"), 1)
    )
}

#[test]
fn a_setting_one_side_adds_conflicts() {
    let old = two_models("", "");
    let looped = "  pId Int?\n  up P? @relation(\"t\", fields: [pId], references: [id])\n  down P[] @relation(\"t\")\n";
    for (setting, new) in [
        // Every model and enum then needs an `@@schema`.
        (
            "  schemas = [\"a\"]\n",
            format!("{old}\nmodel N {{\n  id Int @id\n}}\n"),
        ),
        (
            "  schemas = [\"a\"]\n",
            format!("{old}\nenum N {{\n  X\n}}\n"),
        ),
        // It refuses a self-relation without `onDelete: NoAction`.
        ("  relationMode = \"prisma\"\n", two_models(looped, "")),
    ] {
        assert_conflict([
            &with_setting("", "", &old),
            &with_setting(setting, MAST, &old),
            &with_setting("", SAIL, &new),
        ]);
    }
    let generator = |end: &str| format!("\ngenerator js {{\n  provider = \"js\"\n{end}}}\n");
    let views = generator("  previewFeatures = [\"views\"]\n");
    rest_conflicts(&generator(""), &views, &generator(""));
    rest_conflicts("", &generator(""), "");
}

#[test]
fn an_ignored_model_and_a_new_relation_conflict() {
    let old = two_models("", "");
    let ignored = two_models("  @@ignore\n", "");
    let top = |field: &str| old.replacen("  id Int @id\n", &format!("{field}  id Int @id\n"), 1);
    for theirs in [
        two_models("", "  p P?\n"),
        two_models("", "  p P[]\n"),
        top("  q Q?\n"),
        format!("{old}\nmodel N {{\n  id Int @id\n  p P @relation(fields: [id], references: [id])\n}}\n"),
        // Prisma refuses this one in an ignored model.
        top("  c Int @ignore\n"),
    ] {
        rest_conflicts(&old, &ignored, &theirs);
    }
}

/// Each side adds one half of a cycle of relations between `P` and `Q`.
const TO_Q: &str = "  qId Int\n  q Q @relation(\"pq\", fields: [qId], references: [id])\n";
const TO_P: &str = "  pId Int\n  p P @relation(\"qp\", fields: [pId], references: [id])\n";

#[test]
fn relations_from_both_sides_conflict_where_cycles_are_refused() {
    let postgres = "provider = \"postgresql\"";
    for provider in [
        "provider = \"sqlserver\"",
        "provider = \"mongodb\"",
        "provider = \"postgresql\"\n  relationMode = \"prisma\"",
        "provider = \"postgresql\"\n  referentialIntegrity = \"prisma\"",
    ] {
        let sides = |boat: &str, p: &str, q: &str| {
            with_setting("", boat, &two_models(p, q)).replacen(postgres, provider, 1)
        };
        assert_conflict([
            &sides("", "", ""),
            &sides(MAST, TO_Q, ""),
            &sides(SAIL, "", TO_P),
        ]);
    }
}

/// A schema may be split over files, so the datasource may be in another one.
#[test]
fn relations_from_both_sides_conflict_without_a_datasource() {
    let datasource =
        "datasource db {\n  provider = \"postgresql\"\n  url      = env(\"DATABASE_URL\")\n}\n\n";
    let sides = |boat: &str, p: &str, q: &str| {
        let text = with_setting("", boat, &two_models(p, q));
        assert!(text.contains(datasource));
        text.replacen(datasource, "", 1)
    };
    assert_conflict([
        &sides("", "", ""),
        &sides(MAST, TO_Q, ""),
        &sides(SAIL, "", TO_P),
    ]);
    // Other fields don't need it.
    assert_clean(
        [
            &sides("", "", ""),
            &sides(MAST, TO_Q, ""),
            &sides(SAIL, "", ""),
        ],
        &sides(&format!("{MAST}{SAIL}"), TO_Q, ""),
        &sides(&format!("{SAIL}{MAST}"), TO_Q, ""),
    );
}

#[test]
fn composite_types_from_both_sides_conflict() {
    let types =
        |a: &str, b: &str| format!("type A {{\n  x Int\n{a}}}\n\ntype B {{\n  x Int\n{b}}}\n");
    rest_conflicts(&types("", ""), &types("  b B\n", ""), &types("", "  a A\n"));
    rest_conflicts(
        &types("", ""),
        &types("  b B?\n", ""),
        &types("", "  a A[]\n"),
    );
    // A composite field from one side only can't close a cycle.
    let with = |boat: &str, a: &str, b: &str| {
        format!("{}{}", schema(&format!("{BOAT}{boat}")), types(a, b))
    };
    let (a, b) = ("  b B\n", "  y Int\n");
    assert_clean(
        [&with("", "", ""), &with(MAST, a, ""), &with(SAIL, "", b)],
        &with(&format!("{MAST}{SAIL}"), a, b),
        &with(&format!("{SAIL}{MAST}"), a, b),
    );
}

/// The field theirs adds in the tests of clustered indexes.
const CLUSTERED_SAIL: &str = "  sail Int @unique(clustered: true)\n";

#[test]
fn two_clustered_indexes_conflict() {
    fields_conflict("  mast Int @unique(clustered: true)\n", CLUSTERED_SAIL);
    fields_conflict("  mast Int @unique(clustered : true)\n", CLUSTERED_SAIL);
    // `@@` lines at another place, beside fields that would merge.
    let sides = |mid: &str, end: &str| {
        schema(&format!(
            "  id Int @id\n  a Int\n  b Int\n{mid}  c Int\n  d Int\n  e Int\n{end}"
        ))
    };
    for index in [
        "  @@index([a], clustered: true)\n",
        "  @@unique([a, b], clustered: true)\n",
    ] {
        assert_conflict([
            &sides("", ""),
            &sides(MAST, index),
            &sides(CLUSTERED_SAIL, ""),
        ]);
    }
    // A primary key is clustered by default.
    let sides =
        |top: &str, end: &str| schema(&format!("{top}  a Int\n  b Int\n  c Int\n  d Int\n{end}"));
    assert_conflict([
        &sides("", ""),
        &sides("  @@id([a, b])\n", MAST),
        &sides("", CLUSTERED_SAIL),
    ]);
    let sides = |new: &str| schema(&format!("  hull String\n{new}"));
    assert_conflict([
        &sides(""),
        &sides("  mast Int @id\n"),
        &sides(CLUSTERED_SAIL),
    ]);
}

#[test]
fn one_clustered_index_is_kept() {
    fields_clean("  mast Int @unique\n", CLUSTERED_SAIL);
    fields_clean(
        "  mast Int @unique(clustered: false)\n",
        "  sail Int @unique(clustered: false)\n",
    );
    let sides = |new: &str| schema(&format!("  hull String\n{new}"));
    let id = "  mast Int @id(clustered: false)\n";
    assert_clean(
        [&sides(""), &sides(id), &sides(CLUSTERED_SAIL)],
        &sides(&format!("{id}{CLUSTERED_SAIL}")),
        &sides(&format!("{CLUSTERED_SAIL}{id}")),
    );
}

/// `model Boat` with `mid` and `end` at two places, so that a `@@` line at the
/// end is not beside the fields in the middle, which would merge.
fn two_places(mid: &str, end: &str) -> String {
    schema(&format!(
        "  id Int @id\n  a Int\n  b Int\n{mid}  c Int\n  d Int\n  e Int\n{end}"
    ))
}

#[test]
fn two_shard_keys_conflict() {
    let sail = "  sail Int @shardKey\n";
    fields_conflict("  mast Int @shardKey\n", sail);
    assert_conflict([
        &two_places("", ""),
        &two_places(MAST, "  @@shardKey([a, b])\n"),
        &two_places(sail, ""),
    ]);
}

#[test]
fn one_shard_key_is_kept() {
    fields_clean("  mast Int @shardKey\n", SAIL);
    let key = "  @@shardKey([a, b])\n";
    assert_clean(
        [
            &two_places("", ""),
            &two_places(MAST, key),
            &two_places(SAIL, ""),
        ],
        &two_places(&format!("{MAST}{SAIL}"), key),
        &two_places(&format!("{SAIL}{MAST}"), key),
    );
}

/// Ours adds `top` above the fields of `model Boat` and theirs adds `end`
/// below them, beside fields that would merge.
fn two_indexes(top: &str, mid: &str, end: &str) -> String {
    two_places(mid, end).replacen(
        "  id Int @id\n  a Int\n",
        &format!("{top}  id Int @id\n  a Int\n"),
        1,
    )
}

#[test]
fn two_kinds_of_index_on_the_same_fields_conflict() {
    for (ours, theirs) in [
        ("  @@index([a, b])\n", "  @@unique([a, b])\n"),
        ("  @@unique([a, b])\n", "  @@fulltext([a, b])\n"),
        ("  @@index([a, b])\n", "  @@fulltext([a, b])\n"),
        // However the fields are written, and whatever the names.
        (
            "  @@index(fields: [a(sort: Desc),b], map: \"i\")\n",
            "  @@unique([ a, b ], map: \"u\")\n",
        ),
        ("  @@index([a, b])\n", "  @@unique([b, a])\n"),
    ] {
        assert_conflict([
            &two_indexes("", "", ""),
            &two_indexes(ours, MAST, ""),
            &two_indexes("", SAIL, theirs),
        ]);
    }
}

#[test]
fn indexes_on_different_fields_are_kept() {
    let (index, unique) = ("  @@index([a, b])\n", "  @@unique([a, c])\n");
    assert_clean(
        [
            &two_indexes("", "", ""),
            &two_indexes(index, MAST, ""),
            &two_indexes("", SAIL, unique),
        ],
        &two_indexes(index, &format!("{MAST}{SAIL}"), unique),
        &two_indexes(index, &format!("{SAIL}{MAST}"), unique),
    );
}

#[test]
fn an_ignored_model_and_relations_elsewhere_are_kept() {
    for (p, q) in [("  @@ignore\n", "  c Int\n"), (TO_Q, TO_P)] {
        let sides = |boat: &str, p: &str, q: &str| with_setting("", boat, &two_models(p, q));
        assert_clean(
            [&sides("", "", ""), &sides(MAST, p, ""), &sides(SAIL, "", q)],
            &sides(&format!("{MAST}{SAIL}"), p, q),
            &sides(&format!("{SAIL}{MAST}"), p, q),
        );
    }
}

#[test]
fn two_ids_conflict() {
    let sides = |new: &str| schema(&format!("  hull String\n{new}"));
    assert_conflict([&sides(""), &sides("  a Int @id\n"), &sides("  b Int @id\n")]);
    // `@@id` and `@id`, beside fields that would merge.
    let sides =
        |top: &str, end: &str| schema(&format!("{top}  a Int\n  b Int\n  c Int\n  d Int\n{end}"));
    assert_conflict([
        &sides("", ""),
        &sides("  @@id([a, b])\n", MAST),
        &sides("", "  sail Int @id\n"),
    ]);
}

#[test]
fn clashes_in_new_blocks_conflict() {
    let old = "\nmodel P {\n  id Int @id\n}\n\nmodel Q {\n  id Int @id\n}\n";
    let model = |name: &str, end: &str| format!("\nmodel {name} {{\n  id Int @id\n{end}}}\n");
    let map = "  @@map(\"t\")\n";
    for (above, below) in [
        (model("New", ""), model("New", "")),
        (model("A", map), model("B", map)),
        (model("A", ""), model("B", "  @@map(\"a\")\n")),
        (model("New", ""), "\nenum New {\n  X\n}\n".to_owned()),
    ] {
        rest_conflicts(old, &format!("{above}{old}"), &format!("{old}{below}"));
    }
}

#[test]
fn a_file_that_cannot_be_read_conflicts() {
    for rest in [
        "/* x */\n",
        "// no final newline",
        "model T {\n",
        "}\n",
        "table T {\n}\n",
        "model T { }\n",
        "type A = Int\n",
        "model T {\n  id Int @id\n}\nmodel T {\n  id Int @id\n}\n",
        "enum T {\n  A\n}\nenum T {\n  B\n}\n",
        "model T {\n  a Int\n  a Int\n}\n",
        "model T {\n  a: Int\n}\n",
        "model T {\n  a\n}\n",
        "model T {\n  a Int x\n}\n",
        "model T {\n  a Int @map(x)\n}\n",
        "model T {\n  a String @default(\"x)\n}\n",
        "model T {\n  a String @default(\"x\"))\n}\n",
        "model T {\n  @@index([\n    a\n  ])\n}\n",
        "model T {\n  @@index([a)]\n}\n",
        "generator g {\n  a = {\n}\n",
    ] {
        rest_conflicts(rest, rest, rest);
    }
    let crlf = |fields: &str| schema(fields).replace('\n', "\r\n");
    assert_conflict([
        &crlf(BOAT),
        &crlf(&format!("{BOAT}{MAST}")),
        &crlf(&format!("{BOAT}{SAIL}")),
    ]);
}

#[test]
fn odd_input_never_panics() {
    let odd = [
        "",
        "\"",
        "\\",
        "\"\\",
        "/*",
        "/",
        "//",
        "@@",
        "@",
        "(",
        "]",
        "{",
        "}",
        "é",
        "é É",
        "é É @é(\"é\")",
        "\r",
        "a\r\n",
        "\u{feff}",
        "model",
        "model T {",
        ":",
        "=",
        "a =",
        "@map(",
    ];
    for x in odd {
        for y in odd {
            report([x, y, "model T {\n}\n"], DiffAlgorithm::Myers);
            let base = schema(BOAT);
            let ours = schema(&format!("{BOAT}{x}\n{MAST}"));
            let theirs = schema(&format!("{BOAT}{SAIL}{y}\n"));
            report([&base, &ours, &theirs], DiffAlgorithm::Myers);
            report([&base, &theirs, &ours], DiffAlgorithm::Myers);
        }
    }
}
