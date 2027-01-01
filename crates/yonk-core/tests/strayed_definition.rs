//! A method that one side adds to a class is never in another class after a
//! clean merge, whatever the other side adds, deletes or puts in its place.

use std::path::Path;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

/// A file of classes such as `C0 f:log,run g:open`, one on each line.
fn file(path: &str, classes: &str) -> String {
    let python = path.ends_with(".py");
    let class = |line: &str| {
        let mut words = line.split_whitespace();
        let name = words.next().expect("class");
        let methods: Vec<_> = words
            .map(|word| {
                let (name, calls) = word.split_once(':').expect("calls");
                let line = |call| match python {
                    true => format!("        {call}()\n"),
                    false => format!("    {call}();\n"),
                };
                let calls: String = calls.split(',').map(line).collect();
                match path {
                    "a.py" => format!("    def {name}(self):\n{calls}"),
                    "A.java" => format!("  void {name}() {{\n{calls}  }}\n"),
                    _ => format!("  {name}() {{\n{calls}  }}\n"),
                }
            })
            .collect();
        let methods = methods.join("\n");
        match python {
            true => format!("class {name}:\n{methods}"),
            false => format!("class {name} {{\n{methods}}}\n"),
        }
    };
    let classes: Vec<_> = classes.trim().lines().map(class).collect();
    classes.join(if python { "\n\n" } else { "\n" })
}

/// The clean merge of three such files, `None` for a conflict.
fn merge(path: &str, versions: [&str; 3]) -> Option<String> {
    let [base, ours, theirs] = versions.map(|v| file(path, v));
    let opts = MergeOptions::default();
    match merge_files(Path::new(path), &base, &ours, &theirs, &opts).expect("merge") {
        MergeOutcome::Clean(text) => Some(text),
        MergeOutcome::Conflict { .. } => None,
    }
}

/// What the merge gives for these paths, in both orders of the sides.
fn check(name: &str, paths: &[&str], [base, x, y]: [&str; 3], want: Option<&str>) {
    for path in paths {
        for versions in [[base, x, y], [base, y, x]] {
            let want = want.map(|w| file(path, w));
            assert_eq!(merge(path, versions), want, "{name}, {path}: {versions:?}");
        }
    }
}

#[test]
fn a_method_added_beside_a_new_class_does_not_land_in_it() {
    check(
        "the next class is deleted",
        &["a.ts", "a.js", "A.java"],
        [
            "C0 f:log,open,run,log,run\nC2 f:run,log",
            "C0 f:log,open,run,log,run,log\nK11 f:run,log,edited\nC2 f:run,log",
            "C0 f:log,open,run,log,run h01:log,open,run,log,run",
        ],
        None,
    );
}

#[test]
fn a_method_added_to_a_replaced_class_does_not_land_in_the_new_one() {
    check(
        "another class is in its place",
        &["a.ts", "a.js", "A.java", "a.py"],
        [
            "C0 f:log,open,log,open\nC1 t:run",
            "C0 f:log,open,log,open h12:log,open,log,open\nC1 t:run",
            "K20 g:log,log,open,log,open h21:log,log,open,log,open\nC1 t:run",
        ],
        None,
    );
}

#[test]
fn a_method_added_to_a_renamed_class_follows_it() {
    check(
        "renamed",
        &["a.ts", "a.js", "A.java", "a.py"],
        [
            "C0 f:log,open g:run\nC1 t:run",
            "C0 f:log,open g:run h:stop\nC1 t:run",
            "K0 f:log,open g:run\nC1 t:run",
        ],
        Some("K0 f:log,open g:run h:stop\nC1 t:run"),
    );
    check(
        "renamed, and a member changed",
        &["a.ts", "a.js", "A.java", "a.py"],
        [
            "C0 f:log,open g:run,a,b,c\nC1 t:run",
            "C0 f:log,open g:run,a,b,c h:stop\nC1 t:run",
            "K0 f:edited,log,open g:run,a,b,c\nC1 t:run",
        ],
        Some("K0 f:edited,log,open g:run,a,b,c h:stop\nC1 t:run"),
    );
    // Django's `AppCache` became `BaseAppCache`, with a new `AppCache` below.
    check(
        "renamed, and a new class has the old name",
        &["a.ts", "a.js", "A.java", "a.py"],
        [
            "C0 init:log f:log,open g:run,a,b,c",
            "C0 init:log f:log,open h:stop g:run,a,b,c",
            "K0 init:log f:log,open g:run,a,b,c\nC0 init:share,log",
        ],
        Some("K0 init:log f:log,open h:stop g:run,a,b,c\nC0 init:share,log"),
    );
}
