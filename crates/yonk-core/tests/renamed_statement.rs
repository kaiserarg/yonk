//! One side changes the string or the callee that a call statement is keyed
//! by, and the other side deletes the call: a conflict, as in git.

use std::path::Path;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merge")
}

/// `call` in a file, between two statements that nobody touches.
fn file(call: &str) -> String {
    format!("first(1);\n{call}last(2);\n")
}

/// Merge both ways, `call` alone in the file and between other statements.
fn both(path: &str, [base, x, y]: [&str; 3], check: impl Fn(&MergeOutcome, &str)) {
    for wrap in [str::to_owned, file] {
        let [base, x, y] = [base, x, y].map(wrap);
        for (ours, theirs) in [(&x, &y), (&y, &x)] {
            let merged = merge(path, &base, ours, theirs);
            check(&merged, &format!("{path}\n{base}\n{x}\n{y}\n{merged:?}"));
        }
    }
}

/// A test suite with no cases, as the ticket has it.
const SUITE: &str = "describe('x', function(){\n});\n";
const ROUTE: &str = "app.get('/x', (req, res) => {\n  load(req);\n  log(req);\n  res.send(req.x);\n});\n";

#[test]
fn an_edited_call_that_the_other_side_deleted_conflicts() {
    for (path, base, edited) in [
        ("a.js", SUITE, "describe('y', function(){\n});\n"),
        ("a.js", SUITE, "describe(\"it's y\", () => {\n});\n"),
        ("a.js", SUITE, "describe.skip('x', function(){\n});\n"),
        ("a.ts", "on('x', {\n  a: 1,\n});\n", "on('y', {\n  a: 1,\n});\n"),
        // One line, all of it the first.
        ("a.js", "app.get('/x', h);\n", "app.get('/y', h);\n"),
        ("a.js", "app.get('/x', h);\n", "app.post('/x', h);\n"),
        ("a.py", "add('x', h)\n", "add('y', h)\n"),
        ("a.py", "add('''x''', h)\n", "add('''y''', h)\n"),
        // The string on its own line.
        ("a.py", "add(\n    'x',\n    h,\n)\n", "add(\n    'y',\n    h,\n)\n"),
        // A line of the body edited too.
        ("a.js", ROUTE, &ROUTE.replace("/x", "/y").replace("load(req)", "read(req)")),
    ] {
        both(path, [base, edited, ""], |merged, why| {
            assert!(merged.conflicts() > 0, "{why}");
        });
    }
}

#[test]
fn a_call_that_both_sides_renamed_apart_conflicts() {
    let [y, z] = ["'y'", "'z'"].map(|title| SUITE.replace("'x'", title));
    both("a.js", [SUITE, &y, &z], |merged, why| {
        assert!(merged.conflicts() > 0, "{why}");
    });
    // The same new name on both sides is one edit.
    both("a.js", [SUITE, &y, &y], |merged, why| {
        assert_eq!(merged.conflicts(), 0, "{why}");
    });
}

#[test]
fn another_call_in_its_place_is_no_edit() {
    for (base, new) in [
        ("app.get('/x', one);\n", "app.get('/y', two);\n"),
        ("app.get('/x', h);\n", "bus.on('y', h);\n"),
        (ROUTE, "app.get('/y', (req, res) => {\n  res.end();\n});\n"),
    ] {
        both("a.js", [base, new, ""], |merged, why| {
            assert_eq!(merged.conflicts(), 0, "{why}");
            assert!(merged.text().contains(new), "{why}");
        });
    }
}

/// Lines that other statements of base have too are no sign of an edit.
#[test]
fn a_new_call_with_common_lines_is_no_edit() {
    let call = |title: &str, own: &str| {
        format!("on('{title}', () => {{\n  begin();\n  run();\n{own}  end();\n}});\n")
    };
    let (x, kept) = (call("x", ""), call("kept", ""));
    let new = call("new", "  more();\n  other();\n");
    both(
        "a.js",
        [&format!("{x}{kept}"), &format!("{new}{kept}"), &kept],
        |merged, why| {
            assert_eq!(merged.conflicts(), 0, "{why}");
            assert!(merged.text().contains(&new), "{why}");
        },
    );
}

/// A call added elsewhere isn't the deleted one, though it looks like it.
#[test]
fn a_like_call_in_another_place_is_no_edit() {
    let other = "function f() {\n  return 1;\n}\n";
    let new = SUITE.replace("'x'", "'y'");
    let base = format!("{SUITE}{other}");
    let added = format!("{other}\n{new}");
    for (ours, theirs) in [(added.as_str(), other), (other, added.as_str())] {
        let merged = merge("a.js", &base, ours, theirs);
        assert_eq!(merged.conflicts(), 0, "{merged:?}");
        assert!(merged.text().contains(&new), "{merged:?}");
    }
}
