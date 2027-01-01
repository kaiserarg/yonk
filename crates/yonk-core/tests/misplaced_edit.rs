//! An edit stays in the definition it was made to when the other side adds a
//! copy of that definition above it, which git's line diff can take for the
//! old one.

use std::path::Path;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

/// The merge of base, ours and theirs, if it is clean.
fn merge(path: &str, [base, ours, theirs]: [&str; 3]) -> Option<String> {
    let opts = MergeOptions::default();
    match merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge") {
        MergeOutcome::Clean(text) => Some(text),
        _ => None,
    }
}

/// A file of functions, `keep: open log; gone: run`, or of classes with one
/// method `f` each when `class` is set.
fn file(path: &str, class: bool, functions: &str) -> String {
    let ext = path.rsplit('.').next().unwrap_or_default();
    let one = |function: &str| {
        let (name, calls) = function.split_once(": ").expect("a name");
        let inner = if class { "    " } else { "  " };
        let end = if ext == "py" { "" } else { ";" };
        let calls = calls.split(' ').map(|c| format!("{inner}{c}(){end}\n"));
        let calls: String = calls.collect();
        match (ext, class) {
            ("ts", false) => format!("function {name}() {{\n{calls}}}\n"),
            ("go", false) => format!("func {name}() {{\n{calls}}}\n"),
            ("rs", false) => format!("fn {name}() {{\n{calls}}}\n"),
            ("py", false) => format!("def {name}():\n{calls}"),
            ("ts", true) => format!("class {name} {{\n  f() {{\n{calls}  }}\n}}\n"),
            ("py", true) => format!("class {name}:\n  def f(self):\n{calls}"),
            (_, true) => format!("class {name} {{\n  void f() {{\n{calls}  }}\n}}\n"),
            _ => panic!("no functions in {path}"),
        }
    };
    let functions: Vec<_> = functions.split("; ").map(one).collect();
    let head = if ext == "go" { "package p\n\n" } else { "" };
    format!("{head}{}", functions.join("\n"))
}

/// Merges the functions both ways: clean and `want`.
fn clean(path: &str, class: bool, [base, ours, theirs]: [&str; 3], want: &str) {
    for sides in [[base, ours, theirs], [base, theirs, ours]] {
        let [b, o, t] = sides.map(|v| file(path, class, v));
        let text = merge(path, [&b, &o, &t]);
        let want = file(path, class, want);
        assert_eq!(text.as_deref(), Some(&*want), "{path}: {sides:?}");
    }
}

#[test]
fn an_edit_stays_out_of_a_copy_added_above() {
    let sides = [
        "keep: open log close open; gone: run log",
        "keep: open log close edited; gone: run log",
        "copy: open log close open; keep: open log close open",
    ];
    let want = "copy: open log close open; keep: open log close edited";
    for path in ["a.ts", "a.py", "a.go", "a.rs"] {
        clean(path, false, sides, want);
    }
    // The methods have one name: only their classes tell them apart.
    for path in ["a.ts", "A.java"] {
        clean(path, true, sides, want);
    }
    let [b, o, t] = sides.map(|v| file("a.py", true, v));
    for sides in [[&*b, &*o, &*t], [&*b, &*t, &*o]] {
        assert_eq!(merge("a.py", sides), None);
    }
    #[cfg(feature = "csharp")]
    clean("A.cs", true, sides, want);
}

#[test]
fn several_edits_stay_out_of_a_copy() {
    let sides = [
        "keep: run open close run run close; gone: close log log close",
        "keep: run one close run two close; gone: close log log close",
        "copy: run open close run run close; keep: run open close run run close",
    ];
    let want = "copy: run open close run run close; keep: run one close run two close";
    for path in ["a.ts", "a.py", "a.go", "a.rs"] {
        clean(path, false, sides, want);
    }
}

/// Overloads share a name, so they are told apart by their headers.
#[test]
fn an_edit_stays_out_of_an_overload_added_above() {
    let class = |methods: &[(&str, &str)]| {
        let method = |(header, calls): &(&str, &str)| {
            let calls = calls.split(' ').map(|c| format!("    {c}();\n"));
            format!("  void {header} {{\n{}  }}\n", calls.collect::<String>())
        };
        let methods: Vec<_> = methods.iter().map(method).collect();
        format!("class T {{\n{}}}\n", methods.join("\n"))
    };
    let old = "open log close open";
    let edited = "open log close edited";
    let base = class(&[("f()", old), ("gone()", "run log")]);
    let ours = class(&[("f()", edited), ("gone()", "run log")]);
    let theirs = class(&[("f(int x)", old), ("f()", old)]);
    let want = class(&[("f(int x)", old), ("f()", edited)]);
    for sides in [[&*base, &*ours, &*theirs], [&*base, &*theirs, &*ours]] {
        let text = merge("A.java", sides);
        assert!(text.as_ref().map_or(true, |t| *t == want), "{text:?}");
    }
}

/// An edit does follow code that the other side moved or renamed.
#[test]
fn an_edit_follows_a_rename() {
    for path in ["a.ts", "a.py", "a.go", "a.rs"] {
        clean(
            path,
            false,
            [
                "keep: open log close open; next: run log",
                "keep: open log close edited; next: run log",
                "held: open log close open; next: run log",
            ],
            "held: open log close edited; next: run log",
        );
    }
}
