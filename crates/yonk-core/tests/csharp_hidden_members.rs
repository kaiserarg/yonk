//! A C# type with an `#if` between its members stays whole, and git's line
//! merge decides inside it. Its clean result must still be one that the
//! members allow: an edit stays in the member that it was made in.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::parse::{with_parse_threads, ParseThreads};
use yonk_core::{MergeOptions, MergeOutcome};

fn method(name: &str, lines: &[&str]) -> String {
    let lines: String = lines.iter().map(|l| format!("        {l}\n")).collect();
    format!("    void {name}()\n    {{\n{lines}    }}\n")
}

fn class(members: &[&str]) -> String {
    format!("class T\n{{\n{}}}\n", members.join("\n"))
}

/// Merges in both side orders, with both diffs and both line endings: each
/// must be clean with `want`, or conflict if that is `None`.
fn check(name: &str, [base, ours, theirs]: [&str; 3], want: Option<&str>) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for [ours, theirs] in [[ours, theirs], [theirs, ours]] {
            for end in ["\n", "\r\n"] {
                let to = |s: &str| s.replace('\n', end);
                let mut opts = MergeOptions::default();
                opts.line.diff_algorithm = diff;
                let path = Path::new("A.cs");
                // The members merge after the file, or beside it.
                for threads in [ParseThreads::Serial, ParseThreads::Always] {
                    let got = with_parse_threads(threads, || {
                        merge_files(path, &to(base), &to(ours), &to(theirs), &opts)
                    });
                    let got = match got.expect("merge never errors") {
                        MergeOutcome::Clean(text) => Some(text),
                        MergeOutcome::Conflict { .. } => None,
                    };
                    assert_eq!(got, want.map(to), "{name}, {diff:?}, {end:?}, {threads:?}");
                }
            }
        }
    }
}

const OLD: [&str; 4] = ["Open();", "Open();", "Log(1);", "Run();"];

/// The ways to put `member` between directives.
fn conditions(member: &str) -> [(&'static str, String); 3] {
    let other = method("Other", &["Else();"]);
    [
        ("if", format!("#if X\n{member}#endif\n")),
        ("else", format!("#if X\n{other}#else\n{member}#endif\n")),
        ("elif", format!("#if X\n{other}#elif Y\n{member}#endif\n")),
    ]
}

/// Ours renames B to C and edits its `Log(1);`. Theirs edits B's first line
/// and adds N, like the old B: git makes ours' edit in N.
#[test]
fn an_edit_does_not_land_in_a_new_member_in_an_if() {
    let z = method("Z", &["Zed();"]);
    let (b, n) = (method("B", &OLD), method("N", &OLD));
    let renamed = method("C", &["Open();", "Open();", "c();", "Run();"]);
    let edited = method("B", &["b();", "Open();", "Log(1);", "Run();"]);
    let base = class(&[&z, &b]);
    for (name, n) in conditions(&n) {
        let sides = [&base, &class(&[&z, &renamed]), &class(&[&z, &edited, &n])];
        check(name, sides.map(|s| s.as_str()), None);
    }
    // The `#if` is around another member, in all three versions.
    for (name, z) in conditions(&z) {
        let sides = [
            class(&[&z, &b]),
            class(&[&z, &renamed]),
            class(&[&z, &edited, &n]),
        ];
        check(name, sides.each_ref().map(|s| s.as_str()), None);
        // And in a namespace.
        let sides = sides.map(|s| format!("namespace N\n{{\n{s}}}\n"));
        check(name, sides.each_ref().map(|s| s.as_str()), None);
    }
}

#[test]
fn edits_to_members_beside_an_if_still_merge() {
    let (z, last) = (method("Z", &["Zed();"]), method("Last", &["End();"]));
    let b = method("B", &OLD);
    let edited = method("B", &["Open();", "Open();", "c();", "Run();"]);
    let longer = method("Last", &["End();", "End(2);"]);
    for (name, z) in conditions(&z) {
        check(
            name,
            [
                &class(&[&z, &b, &last]),
                &class(&[&z, &edited, &last]),
                &class(&[&z, &b, &longer]),
            ],
            Some(&class(&[&z, &edited, &longer])),
        );
    }
    for (name, n) in conditions(&method("N", &["New();"])) {
        check(
            name,
            [
                &class(&[&z, &b, &last]),
                &class(&[&z, &edited, &last]),
                &class(&[&z, &b, &last, &n]),
            ],
            Some(&class(&[&z, &edited, &last, &n])),
        );
    }
}
