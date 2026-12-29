//! Bead yonk-1lp83.383: one side renames or removes a security scheme in an
//! OpenAPI file, the other adds a `security` requirement for it. The merge is
//! clean and the requirement names nothing. Every case runs with the removal
//! on either side.

use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};

const YAML: &str = "openapi.yaml";
const JSON: &str = "openapi.json";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const KEY: &str = "    key:\n      type: http\n      scheme: bearer\n";
const TOKEN: &str = "    token:\n      type: http\n      scheme: bearer\n";
const USE: &str = "security:\n  - key: []\n";

/// An operation without `security`.
const GET: &str = "\n  /a:\n    get:\n      summary: a";

/// Base, removing and adding side.
type Case = [String; 3];

/// The bead's file with these paths and schemes, and `end` after it.
fn file(paths: &str, schemes: &str, end: &str) -> String {
    format!(
        "openapi: 3.0.0\npaths:{paths}\ncomponents:\n  securitySchemes:\n{schemes}  schemas:\n    \
         A:\n      type: object\n    B:\n      type: object\n{end}"
    )
}

/// `key` is replaced by `new`, and the other side adds `end`.
fn case(new: &str, end: &str) -> Case {
    [file(" {}", KEY, ""), file(" {}", new, ""), file(" {}", KEY, end)]
}

fn bead() -> Case {
    case(TOKEN, USE)
}

/// `key` is renamed to `token`, and `more` is added to the operation [`GET`].
fn in_operation(more: &str) -> Case {
    let new = format!("{GET}\n{more}");
    [file(GET, KEY, ""), file(GET, TOKEN, ""), file(&new, KEY, "")]
}

/// The message for a use at `place`. `{R}` and `{A}` are the removing and the
/// adding side.
fn renamed(place: &str) -> String {
    format!(
        "{{R}} renamed the security scheme `key` to `token`, but {{A}} added a `security` \
         requirement for it at `{place}`"
    )
}

fn removed(place: &str) -> String {
    format!(
        "{{R}} removed the security scheme `key`, but {{A}} added a `security` requirement for \
         it at `{place}`"
    )
}

fn sides([_, removing, adding]: &Case, remover: MergeSide) -> (&str, &str) {
    match remover {
        MergeSide::Ours => (removing, adding),
        MergeSide::Theirs => (adding, removing),
    }
}

fn check_at(path: &str, case: &Case, merged: &str, remover: MergeSide) -> Vec<Finding> {
    let (ours, theirs) = sides(case, remover);
    check_merge(&[FileVersions {
        path,
        base: &case[0],
        ours,
        theirs,
        merged,
    }])
}

fn found(path: &str, case: &Case, remover: MergeSide) -> Vec<Finding> {
    let (ours, theirs) = sides(case, remover);
    let merge = merge_lines(&case[0], ours, theirs, &Labels::default());
    assert!(merge.is_clean(), "not a clean merge:\n{}", merge.text);
    check_at(path, case, &merge.text, remover)
}

/// Exactly one finding, for `key`, in both side orders.
fn reports_at(name: &str, path: &str, case: &Case, message: &str) {
    for side in SIDES {
        let (r, a) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: "key".to_string(),
            side: Some(side),
            message: message.replace("{R}", r).replace("{A}", a),
        };
        assert_eq!(found(path, case, side), [want], "{name}, removed by {r}");
    }
}

fn reports(name: &str, case: &Case, message: &str) {
    reports_at(name, YAML, case, message);
}

fn silent(name: &str, case: &Case) {
    for side in SIDES {
        assert_eq!(found(YAML, case, side), [], "{name}, {side:?}");
    }
}

/// Every version of `case` with `from` replaced.
fn edited(case: &Case, from: &str, to: &str) -> Case {
    case.each_ref().map(|text| {
        assert!(text.contains(from), "{from}");
        text.replace(from, to)
    })
}

#[test]
fn a_requirement_for_a_renamed_or_removed_scheme_is_reported() {
    let at = "security[0]";
    reports("bead", &bead(), &renamed(at));
    let other = "    other:\n      type: openIdConnect\n  schemas:";
    let one_left = edited(&case("", USE), "  schemas:", other);
    reports("removed", &one_left, &removed(at));
    reports("the last scheme", &case("", USE), &removed(at));
    let whole = bead().map(|t| t.replace(&format!("  securitySchemes:\n{TOKEN}"), ""));
    reports("the whole map", &whole, &removed(at));
    reports("CRLF", &edited(&bead(), "\n", "\r\n"), &renamed(at));
}

#[test]
fn every_place_of_a_requirement_is_read() {
    let operation = in_operation("      security:\n        - key: []");
    reports("operation", &operation, &renamed("paths./a.get.security[0]"));

    let callback = in_operation(
        "      callbacks:\n        done:\n          '{$url}':\n            post:\n              \
         security:\n                - key: []",
    );
    let place = "paths./a.get.callbacks.done.{$url}.post.security[0]";
    reports("callback", &callback, &renamed(place));

    for (name, end, place) in [
        (
            "webhook",
            "webhooks:\n  w:\n    post:\n      security:\n        - key: []\n",
            "webhooks.w.post.security[0]",
        ),
        (
            "path item",
            "  pathItems:\n    p:\n      get:\n        security:\n          - key: []\n",
            "components.pathItems.p.get.security[0]",
        ),
        (
            "shared callback",
            "  callbacks:\n    c:\n      /x:\n        get:\n          security:\n            - key: []\n",
            "components.callbacks.c./x.get.security[0]",
        ),
    ] {
        reports(name, &case(TOKEN, end), &renamed(place));
    }
}

#[test]
fn every_style_of_a_requirement_is_read() {
    for (security, item) in [
        ("\n  - key:\n      - read", 0),
        ("\n  - key: [read]", 0),
        ("\n  - key: [read, write] # c", 0),
        ("\n- 'key': []", 0),
        ("\n  - other: []\n    key: []", 0),
        ("\n  - {}\n  - key: []", 1),
        ("\n  - {key: []}", 0),
        ("\n  - { \"key\": [read] } # c", 0),
        (" [{key: []}]", 0),
        (" [{}, {key: []}] # c", 1),
    ] {
        let case = case(TOKEN, &format!("security:{security}\n"));
        reports(security, &case, &renamed(&format!("security[{item}]")));
    }
}

#[test]
fn a_requirement_beside_others_is_one_finding() {
    let other = "security:\n  - other: []\n";
    let longer = format!("{other}  - key: []\n");
    let list = [
        file(" {}", KEY, other),
        file(" {}", TOKEN, other),
        file(" {}", KEY, &longer),
    ];
    reports("existing list", &list, &renamed("security[1]"));

    let [base, removing, adding] = in_operation("      security:\n        - key: []");
    let two = [base, removing, adding + USE];
    reports("two uses", &two, &renamed("security[0]"));

    // The removing side moved its own use to the new name.
    let used = |name: &str| format!("{GET}\n      security:\n        - {name}: []");
    let updated = [
        file(&used("key"), KEY, ""),
        file(&used("token"), TOKEN, ""),
        file(&used("key"), KEY, USE),
    ];
    reports("updated", &updated, &renamed("security[0]"));
}

fn json(name: &str, end: &str) -> String {
    format!(
        r#"{{
  "openapi": "3.0.0",
  "components": {{
    "securitySchemes": {{
      "{name}": {{
        "type": "http"
      }}
    }}
  }},
  "info": {{}},
  "paths": {{}},
{end}  "tags": []
}}
"#
    )
}

#[test]
fn json_and_swagger_2_are_read_too() {
    for end in [
        "  \"security\": [\n    {\n      \"key\": []\n    }\n  ],\n",
        "  \"security\": [{\"key\": [\"read\"]}],\n",
    ] {
        let case = [json("key", ""), json("token", ""), json("key", end)];
        reports_at("json", JSON, &case, &renamed("security[0]"));
    }

    let swagger = edited(&bead(), "openapi: 3.0.0", "swagger: \"2.0\"");
    let swagger = edited(&swagger, "components:\n  securitySchemes:", "securityDefinitions:");
    let swagger = edited(&swagger, "  schemas:\n", "definitions:\n");
    reports("swagger", &swagger, &renamed("security[0]"));
}

#[test]
fn an_empty_requirement_is_silent() {
    for end in [
        "security: []\n",
        "security:\n  - {}\n",
        "security: {}\n",
        "security: [{}]\n",
        "security:\n",
    ] {
        silent(end, &case(TOKEN, end));
        // With a line that names `key`, so that the file is parsed.
        silent(end, &case(TOKEN, &format!("{end}x-a:\n  key: []\n")));
    }
}

#[test]
fn a_scheme_the_adding_side_lacks_is_silent() {
    // Both sides lost it, so the use was broken on the side that added it.
    let both = [file(" {}", KEY, ""), file(" {}", "", ""), file(" {}", "", USE)];
    silent("both lost it", &both);
    // Base never had it; the removing side drops another scheme.
    let other = KEY.replace("key", "other");
    let never = [file(" {}", &other, ""), file(" {}", "", ""), file(" {}", &other, USE)];
    silent("never there", &never);
}

#[test]
fn another_thing_called_security_is_silent() {
    let list = |indent: &str| format!("{indent}security:\n{indent}  - key: []\n");
    silent("schema", &case(TOKEN, &list("    ")));
    for key in ["properties", "example"] {
        let end = format!("      {key}:\n{}", list("        "));
        silent(key, &case(TOKEN, &end));
    }
    silent("extension", &case(TOKEN, &format!("x-a:\n{}", list("  "))));
    let extension = format!("      x-b:\n{}", list("        ").trim_end());
    silent("in an operation", &in_operation(&extension));
}

#[test]
fn a_use_that_was_broken_before_the_merge_is_silent() {
    for old in [
        "\n  /a:\n    get:\n      security:\n        - key: []",
        "\n  /a:\n    get:\n      security: [{key: []}]",
        "\n  /a:\n    get:\n      security: [{key: [], other: []}]",
        "\n  /a:\n    get:\n      security:\n        - {key: [], other: []}",
        "\n  /a:\n    get: {security: [{key: []}]}",
        "\n  /a: {get: {security: [{key: []}]}}",
        "\n  /a:\n    get:\n      summary: 'see #/components/securitySchemes/key'",
    ] {
        let case = [file(old, KEY, ""), file(old, TOKEN, ""), file(old, KEY, USE)];
        silent(old, &case);
    }
}

#[test]
fn both_edits_on_one_side_are_silent() {
    let base = file(" {}", KEY, "");
    let other = base.replace("3.0.0", "3.0.1");
    let both = file(" {}", TOKEN, USE);
    silent("one side", &[base.clone(), both.clone(), other.clone()]);
    silent("other side unchanged", &[base.clone(), both, base.clone()]);
    silent("only the removal", &[base, file(" {}", TOKEN, ""), other]);
}

#[test]
fn doubt_is_silent() {
    for (name, from, to) in [
        (
            "$ref",
            "  securitySchemes:\n",
            "  securitySchemes:\n    $ref: './schemes.yaml'\n",
        ),
        ("anchor", "  securitySchemes:\n", "  securitySchemes: &s\n"),
        (
            "merge key",
            "  securitySchemes:\n",
            "  securitySchemes:\n    <<: *shared\n",
        ),
        ("an anchor elsewhere", "    A:\n", "    A: &a\n"),
        ("no version", "openapi: 3.0.0\n", "x-openapi: 3.0.0\n"),
        (
            "both versions",
            "openapi: 3.0.0\n",
            "openapi: 3.0.0\nswagger: \"2.0\"\n",
        ),
    ] {
        silent(name, &edited(&bead(), from, to));
    }

    // The side without the old map moved from version 2 to version 3.
    let two = |end: &str| {
        format!("swagger: \"2.0\"\npaths: {{}}\nsecurityDefinitions:\n{KEY}definitions: {{}}\n{end}")
    };
    let moved = [two(""), file(" {}", KEY, ""), two(USE)];
    for side in SIDES {
        assert_eq!(check_at(YAML, &moved, &file(" {}", KEY, USE), side), []);
    }
}

#[test]
fn a_moved_use_or_one_the_merge_settled_is_silent() {
    let at = |path: &str| format!("\n  /{path}:\n    get:\n      security:\n        - key: []");
    let moved = [
        file(&at("a"), KEY, ""),
        file(" {}", TOKEN, ""),
        file(&at("b"), KEY, USE).replace(USE, "x-a:\n  - key: []\n"),
    ];
    for side in SIDES {
        assert_eq!(check_at(YAML, &moved, &file(&at("b"), TOKEN, ""), side), []);
        // A resolution that kept `key`, and one that dropped the use.
        for text in [file(" {}", KEY, USE), file(" {}", TOKEN, "")] {
            assert_eq!(check_at(YAML, &bead(), &text, side), []);
        }
    }
    let other = "security:\n  - other: []\n";
    silent("another scheme", &case(TOKEN, other));
}

#[test]
fn odd_input_never_panics() {
    for security in [
        "[",
        "[{",
        "[{key: [}]",
        "[{key: []",
        "[{\"é\": []}]",
        "[{é: [é]}, é]",
        "[{key: }]",
        "[key]",
        "{key: []}",
        "{",
        "'",
        "x",
    ] {
        // `x-a` names `key`, so that the file is parsed.
        for item in ["", "\n  - "] {
            let end = format!("security: {item}{security}\nx-a:\n  key:\n");
            if (item, security) != ("\n  - ", "{key: []}") {
                silent(&end, &case(TOKEN, &end));
            }
        }
    }
    for empty in 0..4 {
        let [a, b, c] = bead();
        let mut v = [a, b, c, file(" {}", TOKEN, USE)];
        v[empty].clear();
        let [a, b, c, merged] = v;
        let case = [a, b, c];
        for side in SIDES {
            assert_eq!(check_at(YAML, &case, &merged, side), []);
        }
    }
}
