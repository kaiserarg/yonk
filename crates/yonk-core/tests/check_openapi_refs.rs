//! Bead yonk-1lp83.225: one side renames or removes `K` in an OpenAPI file,
//! the other adds a `$ref` to it. The merge is clean and the `$ref` leads
//! nowhere. Every case runs with the removal on either side.

use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};

const YAML: &str = "openapi.yaml";
const JSON: &str = "openapi.json";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// The bead's case. `{R}` and `{A}` are the removing and the adding side.
const RENAMED: &str = "{R} renamed `#/components/schemas/K` to `K2`, but {A} added a `$ref` to it \
     at `paths./k.get.responses.200.content.application/json.schema`";
const REMOVED: &str = "{R} removed `#/components/schemas/K`, but {A} added a `$ref` to it \
     at `paths./k.get.responses.200.content.application/json.schema`";

const K: &str = "    K:\n      type: object\n";
const K2: &str = "    K2:\n      type: object\n";

/// A new path whose response has the schema `value` (what follows `schema:`).
fn schema(value: &str) -> String {
    format!(
        "  /k:\n    get:\n      responses:\n        \"200\":\n          description: ok\n          \
         content:\n            application/json:\n              schema:{value}\n"
    )
}

/// [`schema`] with a `$ref` to `target`.
fn use_of(target: &str) -> String {
    schema(&format!("\n                $ref: \"{target}\""))
}

/// The bead's file with these schemas before `Z` and these paths after `/z`.
fn file(schemas: &str, paths: &str) -> String {
    format!(
        "openapi: 3.0.0\ninfo:\n  title: t\n  version: \"1\"\ncomponents:\n  schemas:\n{schemas}    \
         Z:\n      type: string\npaths:\n  /z:\n    get:\n      responses:\n        \"200\":\n          \
         description: ok\n{paths}"
    )
}

/// Base, removing and adding side.
type Case = [String; 3];

/// `K` with this text is replaced by `new`, and `added` is the new path.
fn case(k: &str, new: &str, added: &str) -> Case {
    [file(k, ""), file(new, ""), file(k, added)]
}

fn bead() -> Case {
    case(K, K2, &use_of("#/components/schemas/K"))
}

fn check_at(path: &str, [base, removing, adding]: &Case, merged: &str, r: MergeSide) -> Vec<Finding> {
    let (ours, theirs) = match r {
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

fn merged([base, removing, adding]: &Case, remover: MergeSide) -> String {
    let (ours, theirs) = match remover {
        MergeSide::Ours => (removing, adding),
        MergeSide::Theirs => (adding, removing),
    };
    let merge = merge_lines(base, ours, theirs, &Labels::default());
    assert!(merge.is_clean(), "not a clean merge:\n{}", merge.text);
    merge.text
}

fn found(path: &str, case: &Case, side: MergeSide) -> Vec<Finding> {
    check_at(path, case, &merged(case, side), side)
}

/// Exactly these findings (symbol and message) in both side orders.
fn reports_all(name: &str, path: &str, case: &Case, want: &[(&str, &str)]) {
    for side in SIDES {
        let (r, a) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let finding = |(symbol, message): &(&str, &str)| Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: symbol.to_string(),
            side: Some(side),
            message: message.replace("{R}", r).replace("{A}", a),
        };
        let want: Vec<Finding> = want.iter().map(finding).collect();
        assert_eq!(found(path, case, side), want, "{name}, removed by {r}");
    }
}

fn reports(name: &str, path: &str, case: &Case, symbol: &str, message: &str) {
    reports_all(name, path, case, &[(symbol, message)]);
}

fn silent_at(name: &str, path: &str, case: &Case) {
    for side in SIDES {
        assert_eq!(found(path, case, side), [], "{name}, {side:?}");
    }
}

fn silent(name: &str, case: &Case) {
    silent_at(name, YAML, case);
}

/// Every version of `case` with `from` replaced.
fn edited(case: &Case, from: &str, to: &str) -> Case {
    case.each_ref().map(|text| {
        assert!(text.contains(from), "{from}");
        text.replace(from, to)
    })
}

/// The bead's file as JSON.
fn json(schemas: &str, paths: &str) -> String {
    format!(
        r#"{{
  "openapi": "3.0.0",
  "components": {{
    "schemas": {{
{schemas}      "Z": {{
        "type": "string"
      }}
    }}
  }},
  "paths": {{
{paths}    "/z": {{
      "get": {{}}
    }}
  }}
}}
"#
    )
}

fn json_case() -> Case {
    let k = "      \"K\": {\n        \"type\": \"object\"\n      },\n";
    let added = "    \"/k\": {\n      \"get\": {\n        \"schema\": {\n          \"$ref\": \"#/components/schemas/K\"\n        }\n      }\n    },\n";
    [json(k, ""), json(&k.replace("K", "K2"), ""), json(k, added)]
}

#[test]
fn a_ref_to_a_renamed_or_removed_schema_is_reported() {
    reports("bead", YAML, &bead(), "K", RENAMED);
    reports("yml", "api/spec.YML", &bead(), "K", RENAMED);
    let gone = case(K, "", &use_of("#/components/schemas/K"));
    reports("removed", YAML, &gone, "K", REMOVED);
    // A new schema with another value is not a new name.
    let other = K2.replace("object", "integer");
    let other = case(K, &other, &use_of("#/components/schemas/K"));
    reports("replaced", YAML, &other, "K", REMOVED);
    // Two candidates: no telling which.
    let two = format!("{K2}{}", K2.replace("K2", "K3"));
    let two = case(K, &two, &use_of("#/components/schemas/K"));
    reports("two new names", YAML, &two, "K", REMOVED);
    let crlf = edited(&bead(), "\n", "\r\n");
    reports("CRLF", YAML, &crlf, "K", RENAMED);
}

#[test]
fn json_and_swagger_2_are_read_too() {
    let message = "{R} renamed `#/components/schemas/K` to `K2`, but {A} added a `$ref` to it \
         at `paths./k.get.schema`";
    reports("json", JSON, &json_case(), "K", message);

    let swagger = edited(&bead(), "openapi: 3.0.0", "swagger: \"2.0\"");
    let swagger = edited(&swagger, "components:\n  schemas:", "x-a:\n  b: c\ndefinitions:");
    let swagger = swagger.map(|t| t.replace("components/schemas", "definitions"));
    let message = RENAMED.replace("components/schemas", "definitions");
    reports("swagger", YAML, &swagger, "K", &message);
}

#[test]
fn every_place_and_style_of_a_ref_is_read() {
    let k = "#/components/schemas/K";
    let at = |place: &str| {
        let (head, _) = RENAMED.split_once("`paths").unwrap();
        format!("{head}`paths./k.{place}`")
    };
    for (name, added, place) in [
        (
            "list item",
            format!("  /k:\n    parameters:\n      - $ref: '{k}'\n"),
            "parameters[0]",
        ),
        (
            "bare dash",
            format!("  /k:\n    parameters:\n    -\n      $ref: '{k}'\n"),
            "parameters[0]",
        ),
        (
            "default response",
            format!("  /k:\n    responses:\n      default:\n        $ref: '{k}'\n"),
            "responses.default",
        ),
        (
            "flow",
            format!("  /k:\n    schema: {{ $ref: \"{k}\" }} # new\n"),
            "schema",
        ),
        (
            "beside a block scalar and a comment",
            format!("  /k:\n    description: |\n      a: b\n    # c\n    schema:\n      '$ref': '{k}'\n"),
            "schema",
        ),
    ] {
        reports(name, YAML, &case(K, K2, &added), "K", &at(place));
    }
}

#[test]
fn escapes_in_a_pointer_are_decoded() {
    let k = "    a/b~c:\n      type: object\n";
    let new = "    d:\n      type: object\n";
    let message = RENAMED.replace("/K`", "/a~1b~0c`").replace("K2", "d");
    let slash = case(k, new, &use_of("#/components/schemas/a~1b~0c"));
    reports("~1 and ~0", YAML, &slash, "a/b~c", &message);
}

#[test]
fn a_ref_below_the_lost_entry_names_the_entry() {
    let k = "    K:\n      properties:\n        a:\n          type: string\n";
    let below = use_of("#/components/schemas/K/properties/a");
    let message = REMOVED.replace("to it", "to `#/components/schemas/K/properties/a`");
    reports("property", YAML, &case(k, "", &below), "K", &message);

    // Two refs to one lost schema are one finding, for the first of them.
    let both = below + &use_of("#/components/schemas/K").replace("/k:", "/l:");
    let two = REMOVED.replace("/k.", "/l.");
    reports("two refs", YAML, &case(k, "", &both), "K", &two);
}

#[test]
fn two_lost_schemas_are_two_findings() {
    let l = "    L:\n      type: number\n";
    let added = use_of("#/components/schemas/K") + &use_of("#/components/schemas/L").replace("/k:", "/l:");
    let message = REMOVED.replace("/K`", "/L`").replace("/k.", "/l.");
    let both = case(&format!("{K}{l}"), "", &added);
    reports_all("K and L", YAML, &both, &[("K", REMOVED), ("L", &message)]);
}

#[test]
fn the_last_schema_removed_leaves_an_empty_map() {
    let z = "    Z:\n      type: string\n";
    let last = bead().map(|t| t.replace(z, "").replace(K2, ""));
    assert!(last[1].contains("  schemas:\npaths:"));
    reports("last", YAML, &last, "K", REMOVED);
}

#[test]
fn a_ref_to_another_file_or_url_is_silent() {
    for target in [
        "common.yaml#/components/schemas/K",
        "./K.yaml",
        "https://example.com/a.yaml#/components/schemas/K",
        "K",
    ] {
        silent(target, &case(K, K2, &use_of(target)));
    }
}

#[test]
fn a_ref_inside_an_example_is_silent() {
    let r = "$ref: '#/components/schemas/K'";
    for key in ["example", "examples", "default", "enum", "const", "x-data"] {
        let added = schema(&format!("\n                {key}:\n                  {r}"));
        silent(key, &case(K, K2, &added));
        let deeper = format!("\n                {key}:\n                  a:\n                    - {r}");
        silent(key, &case(K, K2, &schema(&deeper)));
    }
    let text = schema("\n                description: |\n                  $ref: '#/components/schemas/K'");
    silent("block scalar", &case(K, K2, &text));
}

#[test]
fn a_file_that_does_not_parse_is_silent() {
    for bad in [
        "  title: t: u\n",
        "  title: \"t\n",
        "  title: t\n  title: t\n",
        "  title: [t\n",
        "\ttitle: t\n",
        "  title: t\n junk\n",
        "  title: {% t %}\n",
        "<<<<<<< a\n  title: t\n=======\n  title: u\n>>>>>>> b\n",
    ] {
        silent(bad, &edited(&bead(), "  title: t\n", bad));
    }
    for bad in ["\"openapi\": \"3.0.0\"", "// c\n\"openapi\": \"3.0.0\",", "\"openapi\": \"3.0.0\",,"] {
        let broken = edited(&json_case(), "\"openapi\": \"3.0.0\",", bad);
        silent_at(bad, JSON, &broken);
    }
    // Conflict markers in the merged file alone.
    for side in SIDES {
        let text = merged(&bead(), side) + "<<<<<<< ours\n=======\n>>>>>>> theirs\n";
        assert_eq!(check_at(YAML, &bead(), &text, side), []);
    }
}

#[test]
fn anchors_on_the_way_to_the_target_are_silent() {
    silent("map", &edited(&bead(), "  schemas:\n", "  schemas: &all\n"));
    silent("root", &edited(&bead(), "components:\n", "components: &c\n"));
    let merge_key = "  schemas:\n    <<: *shared\n";
    silent("merge key", &edited(&bead(), "  schemas:\n", merge_key));
    let alias = case(K, "    K2: &k\n      type: object\n", &use_of("#/components/schemas/K"));
    silent("the new name", &alias);
}

#[test]
fn doubt_is_silent() {
    let through = "  schemas:\n    $ref: './schemas.yaml'\n";
    silent("$ref on the way", &edited(&bead(), "  schemas:\n", through));
    let id = "  schemas:\n    $id: 'https://example.com/a'\n";
    silent("$id on the way", &edited(&bead(), "  schemas:\n", id));
    let id = "\n                $id: 'https://example.com/a'\n                $ref: '#/components/schemas/K'";
    silent("$id beside the $ref", &case(K, K2, &schema(id)));
    silent("%", &case(K, K2, &use_of("#/components/schemas/%4B")));
    silent("trailing slash", &case(K, K2, &use_of("#/components/schemas/K/")));

    let list = "    K:\n      oneOf:\n        - type: object\n        - type: string\n";
    let shorter = "    K:\n      oneOf:\n        - type: object\n";
    let index = use_of("#/components/schemas/K/oneOf/1");
    silent("list index", &case(list, shorter, &index));

    let twice = "\"openapi\": \"3.0.0\",\n  \"openapi\": \"3.0.0\",";
    let twice = edited(&json_case(), "\"openapi\": \"3.0.0\",", twice);
    silent_at("a JSON key twice", JSON, &twice);
}

#[test]
fn other_files_are_silent() {
    silent_at("text", "openapi.txt", &bead());
    silent("no version", &edited(&bead(), "openapi: 3.0.0\n", ""));
    let nested = edited(&bead(), "openapi: 3.0.0\n", "a:\n  openapi: 3.0.0\n");
    silent("not top-level", &nested);
    silent("version 1", &edited(&bead(), "openapi: 3.0.0", "swagger: \"1.2\""));
}

#[test]
fn both_edits_on_one_side_are_silent() {
    let added = use_of("#/components/schemas/K");
    let other = file(K, "").replace("title: t", "title: u");
    silent("one side", &[file(K, ""), file(K2, &added), other.clone()]);
    silent("other side unchanged", &[file(K, ""), file(K2, &added), file(K, "")]);
    silent("only the removal", &[file(K, ""), file(K2, ""), other]);
}

#[test]
fn a_break_from_before_the_merge_is_silent() {
    let l = "    L:\n      type: number\n";
    let added = use_of("#/components/schemas/K");
    // Base has no `K`; the other side removes something else.
    silent("base lacks K", &[file(l, ""), file("", ""), file(l, &added)]);

    // The removing side still refers to `K`, so it was broken already.
    let old = |target: &str| use_of(target).replace("/k:", "/a:");
    let k = "    K:\n      properties:\n        a:\n          type: string\n";
    for target in ["#/components/schemas/K", "#/components/schemas/K/properties/a"] {
        let with = |schemas: &str, paths: &str| {
            file(schemas, paths).replace("paths:\n", &format!("paths:\n{}", old(target)))
        };
        silent(target, &[with(k, ""), with("", ""), with(k, &added)]);
    }
    let note = edited(&bead(), "title: t", "title: t # see #/components/schemas/K");
    silent("a comment", &note);
}

#[test]
fn a_longer_name_does_not_hide_the_lost_one() {
    // The removing side moved its own refs to `K2`.
    let old = |target: &str| {
        let path = use_of(&format!("#/components/schemas/{target}")).replace("/k:", "/a:");
        format!("paths:\n{path}")
    };
    let [base, removing, adding] = bead();
    let updated = [
        base.replace("paths:\n", &old("K")),
        removing.replace("paths:\n", &old("K2")),
        adding.replace("paths:\n", &old("K")),
    ];
    reports("updated", YAML, &updated, "K", RENAMED);
}

#[test]
fn a_target_or_ref_that_the_merge_settled_is_silent() {
    for side in SIDES {
        // A resolution that kept `K`, and one that dropped the new path.
        for text in [file(K, &use_of("#/components/schemas/K")), file(K2, "")] {
            assert_eq!(check_at(YAML, &bead(), &text, side), []);
        }
    }
    // The other side's new ref is to a schema that stays.
    silent("Z", &case(K, K2, &use_of("#/components/schemas/Z")));
    // A `$ref` that was only moved.
    let added = use_of("#/components/schemas/K");
    let moved = added.replace("/k:", "/m:");
    silent("moved", &[file(K, &added), file(K2, "") + &added, file(K, &moved)].map(|t| t + "tags: []\n"));
}

#[test]
fn control_characters_never_reach_the_message() {
    let evil = |t: String| t.replace("\"/k\"", "\"/k\\u001b[31m\"");
    let case = json_case().map(evil);
    for side in SIDES {
        let found = found(JSON, &case, side);
        assert_eq!(found.len(), 1);
        assert!(found[0].message.contains("/k\\u{1b}[31m"), "{found:?}");
    }
}

#[test]
fn odd_input_never_panics() {
    let deep = 5000;
    let nested = |open: &str, close: &str| open.repeat(deep) + &close.repeat(deep);
    let json_deep = format!("\"openapi\": \"3.0.0\", \"d\": {},", nested("[", "]"));
    let json_deep = edited(&json_case(), "\"openapi\": \"3.0.0\",", &json_deep);
    silent_at("deep JSON", JSON, &json_deep);

    let dashes = format!("info:\n  - {}a\n", "- ".repeat(deep));
    let mut maps = String::from("info:\n");
    for i in 1..300 {
        maps += &format!("{}a:\n", " ".repeat(i));
    }
    for text in [dashes, maps] {
        silent("deep YAML", &edited(&bead(), "info:\n  title: t\n  version: \"1\"\n", &text));
    }
    for target in ["#", "#/", "#//", "#/~", "#/components/schemas/K~", "#/é~", ""] {
        silent(target, &case(K, K2, &use_of(target)));
    }

    let accents = case(&K.replace('K', "É"), &K2.replace("K2", "Ü"), &use_of("#/components/schemas/É"));
    let message = RENAMED.replace("/K`", "/É`").replace("K2", "Ü");
    reports("not ASCII", YAML, &accents, "É", &message);

    for empty in 0..4 {
        let [a, b, c] = bead();
        let mut v = [a, b, c, file(K2, &use_of("#/components/schemas/K"))];
        v[empty].clear();
        let [a, b, c, merged] = v;
        for side in SIDES {
            assert_eq!(check_at(YAML, &[a.clone(), b.clone(), c.clone()], &merged, side), []);
        }
    }
}
