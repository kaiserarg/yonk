//! TSX and JSX files with a bare `&` in a quoted JSX attribute
//! (`href="/x?a=1&b=2"`), which tree-sitter rejects and TypeScript and Babel
//! accept, merge function by function (bead yonk-cw5k9.57).

use std::path::Path;
use yonk_core::merge::{merge_files_report, FallbackReason, MergeReport, MergeStrategy};
use yonk_core::{MergeOptions, MergeOutcome};

/// Merge in both side orders, as `.tsx`, `.jsx` and `.js`.
fn each_way([base, ours, theirs]: [&str; 3], mut check: impl FnMut(&str, MergeReport)) {
    for path in ["a.tsx", "a.jsx", "a.js"] {
        for (order, ours, theirs) in [("as is", ours, theirs), ("swapped", theirs, ours)] {
            let opts = MergeOptions::default();
            let report = merge_files_report(Path::new(path), base, ours, theirs, &opts)
                .expect("merge never errors");
            check(&format!("{path}, {order}"), report);
        }
    }
}

/// A clean merge by function that gives `want`, never a line merge.
fn assert_clean(name: &str, texts: [&str; 3], want: &str) {
    each_way(texts, |how, got| {
        assert!(
            matches!(
                got.strategy,
                MergeStrategy::Entity | MergeStrategy::GitIdentical
            ),
            "{name} ({how}): {:?}",
            got.strategy
        );
        match got.outcome {
            MergeOutcome::Clean(text) => assert_eq!(text, want, "{name} ({how})"),
            MergeOutcome::Conflict { merged, .. } => {
                panic!("{name} ({how}) conflicts:\n{merged}")
            }
        }
    });
}

/// Two components; the first has a link to `href`, the second shows `n`.
fn file(href: &str, n: u32) -> String {
    format!(
        "export function Link() {{\n  return <a href=\"{href}\">open</a>;\n}}\n\nexport function Count() {{\n  return <i title=\"R&D\">{{{n}}}</i>;\n}}\n"
    )
}

/// One side changes an import's path, the other only formats the file.
#[test]
fn an_import_path_and_a_reformat_merge() {
    let base = r#"import {
  useOrders
} from "./hooks/useOrders";
import { Button } from "./button";

export function OrderRow({ id }) {
  const { open } = useOrders();
  return <Button
    onClick={() => open(id)} href="/orders?tab=all&sort=date&page=1">Open</Button>;
}
"#;
    let ours = base.replace("./hooks/useOrders", "~/orders/hooks/useOrders");
    let theirs = r#"import { useOrders } from "./hooks/useOrders";
import { Button } from "./button";

export function OrderRow({ id }) {
  const { open } = useOrders();
  return (
    <Button onClick={() => open(id)} href="/orders?tab=all&sort=date&page=1">
      Open
    </Button>
  );
}
"#;
    let want = theirs.replace("./hooks/useOrders", "~/orders/hooks/useOrders");
    assert_clean("reformat", [base, &ours, theirs], &want);
    each_way([base, &ours, theirs], |how, got| {
        assert_eq!(got.strategy, MergeStrategy::Entity, "{how}");
    });
}

#[test]
fn an_edit_of_the_attribute_is_never_lost() {
    for (from, to) in [
        ("?a=1&b=2", "?a=1&b=3"),
        ("?a=1&b=2", "?a=1&b=2&c=3"),
        // `&` and `&amp;` are different text, and so is the letter that
        // stands for `&` in the second parse.
        ("?a&b", "?a&amp;b"),
        ("?a&b", "?axb"),
        ("?a&b", "?ab"),
        ("&b", "xb"),
    ] {
        for (from, to) in [(from, to), (to, from)] {
            assert_clean(
                &format!("{from} -> {to}"),
                [&file(from, 1), &file(to, 1), &file(from, 2)],
                &file(to, 2),
            );
        }
    }
}

#[test]
fn two_edits_of_one_attribute_conflict() {
    for (base, ours, theirs) in [
        ("?a=1&b=2", "?a=9&b=2", "?a=1&b=9"),
        ("?a&b", "?axb", "?a&amp;b"),
        ("?a&b", "?a&c", "?a&d"),
        ("?axb", "?a&b", "?a&amp;b"),
    ] {
        let texts = [&*file(base, 1), &*file(ours, 1), &*file(theirs, 1)];
        each_way(texts, |how, got| match got.outcome {
            MergeOutcome::Clean(text) => panic!("{ours} / {theirs} ({how}) is clean:\n{text}"),
            MergeOutcome::Conflict { merged, .. } => {
                for side in [ours, theirs] {
                    let link = format!("href=\"{side}\"");
                    assert!(merged.contains(&link), "{ours} / {theirs} ({how})\n{merged}");
                }
            }
        });
    }
}

/// A file with a real error is merged by line, exactly as other text is.
#[test]
fn a_broken_file_falls_back_to_lines() {
    for broken in [
        "function f() {\n  return 1;\n",
        "const x = <b title=\"a&b\">c;\n",
        "const x = a & ;\n",
        "const x = <b title={\"a&b\" &}>c</b>;\n",
        "const x = <b title=\"a&b\" id={a & }>c</b>;\n",
    ] {
        let whole = |href: &str, n: u32| format!("{}\n{broken}", file(href, n));
        // Broken in every version, or in one.
        for base in [whole("?a&b", 1), file("?a&b", 1)] {
            let ours = whole("?a&c", 1);
            let theirs = base.replace("{1}", "{2}");
            let opts = MergeOptions::default();
            each_way([&base, &ours, &theirs], |how, got| {
                let line = MergeStrategy::Line(FallbackReason::ParseError);
                assert_eq!(got.strategy, line, "{broken} ({how})");
                let (a, b) = match how.ends_with("as is") {
                    true => (&ours, &theirs),
                    false => (&theirs, &ours),
                };
                let lines = merge_files_report(Path::new("a.txt"), &base, a, b, &opts);
                assert_eq!(got.outcome, lines.unwrap().outcome, "{broken} ({how})");
            });
        }
    }
}
