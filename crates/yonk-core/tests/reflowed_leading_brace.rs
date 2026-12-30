//! A unit that starts with the `}` of the interface or object type above it,
//! whose members are units of their own (bead yonk-cw5k9.80).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// Merge in both side orders, with the default diff and with the merge
/// driver's (histogram).
fn each_way([base, ours, theirs]: [&str; 3], mut check: impl FnMut(&str, MergeOutcome)) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (order, [b, o, t]) in [
            ("as is", [base, ours, theirs]),
            ("swapped", [base, theirs, ours]),
        ] {
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            let got = merge_files(Path::new("Tile.tsx"), b, o, t, &opts).expect("merge");
            check(&format!("{order}, {diff:?}"), got);
        }
    }
}

fn assert_clean(texts: [&str; 3], want: &str) {
    each_way(texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{how}"),
        MergeOutcome::Conflict { merged, .. } => panic!("{how} conflicts:\n{merged}"),
    });
}

fn assert_conflict(name: &str, texts: [&str; 3]) {
    each_way(texts, |how, got| {
        if let MergeOutcome::Clean(text) = got {
            panic!("{name} ({how}) merges clean:\n{text}");
        }
    });
}

const INTERFACE: [&str; 2] = ["interface Props {\n    label: string;\n", "}\n"];

/// The base, a side that edited a class string, and a side that ran a
/// formatter, each with `head` above the function.
fn versions(head: [&str; 3]) -> [String; 3] {
    let base = r#"
function Tile({ label }: Props) {
    return (
        <span
            className="whitespace-pre"
            title={label}
        >
            {label}
        </span>
    );
}
"#;
    let edited = base.replace("whitespace-pre", "whitespace-pre-wrap");
    let formatted = r#"
function Tile({ label }: Props) {
  return (
    <span
      className="whitespace-pre"
      title={label}>
      {label}
    </span>
  );
}
"#;
    [
        format!("{}{base}", head[0]),
        format!("{}{edited}", head[1]),
        format!("{}{formatted}", head[2]),
    ]
}

fn texts(v: &[String; 3]) -> [&str; 3] {
    [&v[0], &v[1], &v[2]]
}

#[test]
fn the_edit_goes_into_the_new_layout_after_an_interface() {
    let head = INTERFACE.concat();
    let v = versions([&head, &head, &head]);
    let want = v[2].replace("whitespace-pre", "whitespace-pre-wrap");
    assert_clean(texts(&v), &want);
}

#[test]
fn the_same_after_an_object_type_and_with_a_member_reindented() {
    let head = "type Props = {\n    label: string;\n}\n";
    let other = "type Props = {\n  label: string;\n}\n";
    let v = versions([head, head, other]);
    let want = v[2].replace("whitespace-pre", "whitespace-pre-wrap");
    assert_clean(texts(&v), &want);
}

#[test]
fn a_brace_that_is_not_lone_in_every_version_stays_a_conflict() {
    let head = INTERFACE.concat();
    let one_line = "interface Props { label: string }\n";
    for i in 0..3 {
        let mut heads = [head.as_str(); 3];
        heads[i] = one_line;
        assert_conflict("brace in two versions", texts(&versions(heads)));
    }
}

#[test]
fn another_syntax_error_stays_a_conflict() {
    let head = INTERFACE.concat();
    let v = versions([&head, &head, &head]).map(|t| t.replace("    );\n", "    ));\n"));
    let v = v.map(|t| t.replace("  );\n", "  ));\n"));
    assert_conflict("syntax error", texts(&v));
}

#[test]
fn an_edit_that_touches_the_brace_stays_a_conflict() {
    let head = INTERFACE.concat();
    for brace in ["};\n", "} // Props\n", "  }\n", "} /* Props */\n"] {
        let touched = format!("{}{brace}", INTERFACE[0]);
        assert_conflict(brace, texts(&versions([&head, &touched, &head])));
        assert_conflict(brace, texts(&versions([&head, &head, &touched])));
    }
}

#[test]
fn a_brace_that_ends_a_class_stays_a_conflict() {
    let head = "class Props {\n    label = \"\";\n}\n";
    assert_conflict("class", texts(&versions([head, head, head])));
}
