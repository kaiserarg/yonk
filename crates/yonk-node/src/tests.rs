use super::*;
use std::path::Path;

fn input(base: &str, ours: &str, theirs: &str, path: &str) -> MergeInput {
    MergeInput {
        base: base.into(),
        ours: ours.into(),
        theirs: theirs.into(),
        path: path.into(),
        ..MergeInput::default()
    }
}

/// The `ts <name>` code block of the crate README (the documented example).
fn readme_block(name: &str) -> String {
    let readme = include_str!("../README.md").replace("\r\n", "\n");
    let fence = format!("```ts {name}\n");
    let start = readme.find(&fence).expect("README block") + fence.len();
    let len = readme[start..].find("```").expect("closing fence");
    readme[start..start + len].to_owned()
}

#[test]
fn node_binding_errors_are_values() {
    let ok = |style: Option<&str>, size: Option<u32>| MergeInput {
        conflict_style: style.map(str::to_owned),
        marker_size: size,
        ..input("a\n", "b\n", "c\n", "a.ts")
    };
    let merges: &[(MergeInput, &str)] = &[
        (ok(Some("nope"), None), codes::INVALID_CONFLICT_STYLE),
        (ok(Some(""), None), codes::INVALID_CONFLICT_STYLE),
        (ok(None, Some(u32::MAX)), codes::INVALID_MARKER_SIZE),
        (
            ok(None, Some(line::MAX_MARKER_SIZE as u32 + 1)),
            codes::INVALID_MARKER_SIZE,
        ),
    ];
    for (bad, code) in merges {
        let err = merge(bad).expect_err("invalid merge input must be an error");
        assert_eq!(err.code, *code, "{bad:?}");
        assert!(!err.message.is_empty());
    }
    let parses: &[(&str, &str, &str)] = &[
        ("x = 1\n", "", codes::EMPTY_PATH),
        ("x = 1\n", "notes.txt", codes::UNSUPPORTED_LANGUAGE),
        ("x = 1\n", "no-extension", codes::UNSUPPORTED_LANGUAGE),
        ("x = 1\n", "dir/", codes::UNSUPPORTED_LANGUAGE),
    ];
    for (text, path, code) in parses {
        let err = parse_entities(text, path).expect_err("invalid parse input must be an error");
        assert_eq!(err.code, *code, "{path:?}");
        assert!(err.to_string().starts_with(code));
    }
}

#[test]
fn hostile_text_never_panics() {
    // Garbage, broken syntax, NULs and lone markers: a result, never a panic.
    let texts = [
        "",
        "\0\0\0",
        "function (((",
        "def f(:\n  \treturn\n",
        "func main() {\n",
        "<<<<<<< ours\n=======\n>>>>>>> theirs\n",
        "\u{feff}é\r\n\r\n}}}{{{",
    ];
    for path in ["a.ts", "a.js", "a.py", "a.go", "a.txt", ""] {
        for b in texts {
            for o in texts {
                let r = merge(&input(b, o, texts[2], path)).expect("merge result");
                assert!(r.conflicts == 0 || r.text.contains("<<<<<<<"), "{path}");
            }
            let _ = parse_entities(b, path);
        }
    }
}

#[test]
fn readme_example_merges_entity_by_entity_like_core() {
    let (b, o, t) = (
        readme_block("base"),
        readme_block("ours"),
        readme_block("theirs"),
    );
    let got = merge(&input(&b, &o, &t, "src/math.ts")).unwrap();
    let core = merge_files_report(
        Path::new("src/math.ts"),
        &b,
        &o,
        &t,
        &MergeOptions {
            line: yonk_core::line::MergeOptions {
                diff_algorithm: yonk_core::line::DiffAlgorithm::Histogram,
                level: yonk_core::line::MergeLevel::Zealous,
                ..Default::default()
            },
            ..MergeOptions::default()
        },
    )
    .unwrap();
    assert_eq!(got.text, core.outcome.text());
    assert_eq!(got.conflicts, 0);
    assert_eq!(got.report.strategy, "entity");
    assert_eq!(got.report.fallback_reason, None);
    assert_eq!(
        got.report.entities,
        Some(EntityCounts {
            total: 3,
            ours: 1,
            theirs: 1,
            both: 0,
            conflicted: 0
        })
    );
    assert!(got.text.contains("function sub") && got.text.contains("function mul"));
}

#[test]
fn conflicts_are_counted_and_styled() {
    let (b, o, t) = (
        "def f():\n    return 1\n",
        "def f():\n    return 2\n",
        "def f():\n    return 3\n",
    );
    for (style, base_section) in [("merge", false), ("diff3", true), ("zdiff3", true)] {
        let r = merge(&MergeInput {
            conflict_style: Some(style.into()),
            marker_size: Some(9),
            ..input(b, o, t, "m.py")
        })
        .unwrap();
        assert_eq!(r.conflicts, 1, "{style}");
        assert!(r.text.contains("<<<<<<<<<"), "{style}: {}", r.text);
        assert_eq!(r.text.contains("|||||||||"), base_section, "{style}");
    }
}

#[test]
fn reports_fallback_reasons() {
    let r = merge(&input("a\nb\nc\n", "A\nb\nc\n", "a\nb\nC\n", "notes.txt")).unwrap();
    assert_eq!(r.text, "A\nb\nC\n");
    assert_eq!(r.report.strategy, "line:unsupported-language");
    assert_eq!(
        r.report.fallback_reason.as_deref(),
        Some("unsupported-language")
    );
    assert_eq!(r.report.line_conflicts, Some(0));

    let r = merge(&input("a\n", "b\n", "a\n", "x.ts")).unwrap();
    assert_eq!(
        (r.text.as_str(), r.report.strategy.as_str()),
        ("b\n", "trivial")
    );
}

#[test]
fn parses_entities_with_offsets_and_lines() {
    let src = readme_block("ours");
    let named: Vec<_> = parse_entities(&src, "src/math.ts")
        .unwrap()
        .into_iter()
        .filter(|e| e.kind != "interstitial")
        .collect();
    let summary: Vec<_> = named
        .iter()
        .map(|e| (e.kind.as_str(), e.name.as_str(), e.start_line, e.end_line))
        .collect();
    assert_eq!(
        summary,
        [("function", "add", 1, 3), ("function", "sub", 5, 7)]
    );
    let sub = &named[1];
    assert!(src[sub.start as usize..sub.end as usize].starts_with("export function sub"));

    let py = parse_entities("class A:\n    def m(self):\n        pass\n", "a.py").unwrap();
    assert!(py.iter().any(|e| e.kind == "class" && e.name == "A"));
}
