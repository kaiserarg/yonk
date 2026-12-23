//! A delete against an edit that only adds or drops the file's final newline
//! (bead yonk-yb2d): the delete wins. Any other edit to the deleted unit,
//! even whitespace, still conflicts.

use crate::matching::Sources;
use crate::merge::{merge_files_report, separator, MergeOptions, MergeOutcome};
use std::path::Path;

fn run(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files_report(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merge_files_report never errors")
    .outcome
}

/// One file per language: `keep` stays everywhere, `last` is the unit the
/// deleting side drops, `edited` is the other side's version of `last`.
struct Lang {
    path: &'static str,
    keep: &'static str,
    last: &'static str,
}

const LANGS: &[Lang] = &[
    Lang {
        path: "a.js",
        keep: "function f() {\n  return 1;\n}\n\n",
        last: "function g() {\n  return 2;\n}",
    },
    Lang {
        path: "a.ts",
        keep: "export function f(): number {\n  return 1;\n}\n\n",
        last: "console.log('listening');",
    },
    Lang {
        path: "a.py",
        keep: "def f():\n    return 1\n\n\n",
        last: "def g():\n    return 2",
    },
    Lang {
        path: "a.go",
        keep: "package a\n\nfunc f() int {\n\treturn 1\n}\n\n",
        last: "func g() int {\n\treturn 2\n}",
    },
];

/// `(name, base's last unit, the editing side's last unit, delete wins)`.
fn cases(last: &str) -> Vec<(&'static str, String, String, bool)> {
    let crlf = last.replace('\n', "\r\n");
    vec![
        (
            "adds the final newline",
            last.into(),
            format!("{last}\n"),
            true,
        ),
        (
            "drops the final newline",
            format!("{last}\n"),
            last.into(),
            true,
        ),
        (
            "adds a CRLF final newline",
            crlf.clone(),
            format!("{crlf}\r\n"),
            true,
        ),
        (
            "drops a CRLF final newline",
            format!("{crlf}\r\n"),
            crlf,
            true,
        ),
        // Anything more than the final newline is a real edit.
        (
            "adds a trailing space and the newline",
            last.into(),
            format!("{last} \n"),
            false,
        ),
        (
            "drops the newline and adds a space",
            format!("{last}\n"),
            format!("{last} "),
            false,
        ),
        (
            "adds a trailing space",
            format!("{last}\n"),
            format!("{last} \n"),
            false,
        ),
        (
            "edits the code and adds the newline",
            last.into(),
            format!(
                "{}\n",
                last.replacen('2', "3", 1)
                    .replacen("listening", "started", 1)
            ),
            false,
        ),
        (
            "edits the code and drops the newline",
            format!("{last}\n"),
            last.replacen('2', "3", 1)
                .replacen("listening", "started", 1),
            false,
        ),
    ]
}

#[test]
fn delete_wins_only_over_a_final_newline_change() {
    for lang in LANGS {
        for (name, base_last, edited, wins) in cases(lang.last) {
            let base = format!("{}{base_last}", lang.keep);
            let edited = format!("{}{edited}", lang.keep);
            let deleted = format!("{}\n", lang.keep.trim_end());
            for (ours, theirs, side) in [
                (&edited, &deleted, "theirs deletes"),
                (&deleted, &edited, "ours deletes"),
            ] {
                let out = run(lang.path, &base, ours, theirs);
                let what = format!("{} {name}, {side}: {out:?}", lang.path);
                if wins {
                    assert_eq!(out, MergeOutcome::Clean(deleted.clone()), "{what}");
                } else {
                    assert!(out.conflicts() > 0, "false clean merge: {what}");
                }
            }
        }
    }
}

/// The editing side's other changes, elsewhere in the file, still merge in
/// (the express shape: theirs replaces the last statements with a block).
#[test]
fn delete_wins_and_the_other_sides_edits_merge() {
    let base = "var a = 1;\n\napp.use(x);\n\napp.listen(3000);\nconsole.log('up');";
    let ours = "var a = 1;\n\napp.use(y);\n\napp.listen(3000);\nconsole.log('up');\n";
    let theirs = "var a = 1;\n\napp.use(x);\n\nif (!module.parent) {\n  app.listen(3000);\n}\n";
    let want = "var a = 1;\n\napp.use(y);\n\nif (!module.parent) {\n  app.listen(3000);\n}\n";
    assert_eq!(
        run("a.js", base, ours, theirs),
        MergeOutcome::Clean(want.into())
    );
    assert_eq!(
        run("a.js", base, theirs, ours),
        MergeOutcome::Clean(want.into())
    );
}

/// An edit to the deleted unit's code with the final newline unchanged
/// still conflicts.
#[test]
fn delete_versus_a_real_edit_at_the_end_still_conflicts() {
    let base = "var a = 1;\n\nconsole.log('up');";
    let edited = "var a = 1;\n\nconsole.log('started');";
    let deleted = "var a = 1;\n";
    assert!(run("a.js", base, edited, deleted).conflicts() > 0);
    assert!(run("a.js", base, deleted, edited).conflicts() > 0);
}

fn crlf(text: &str) -> String {
    text.replace('\n', "\r\n")
}

/// `want` is the result for `ours` × `theirs`, `swapped` for the other order.
struct Append {
    name: &'static str,
    path: &'static str,
    base: &'static str,
    ours: &'static str,
    theirs: &'static str,
    want: &'static str,
    swapped: &'static str,
}

const GO_BOTH_APPEND: Append = Append {
    name: "both append",
    path: "a.go",
    base: "package a\n\nfunc f() int {\n\treturn 1\n}\n\nfunc g() int {\n\tx := 2\n\treturn x\n}",
    ours: "package a\n\nfunc f() int {\n\treturn 1\n}\n\nfunc g() int {\n\tx := 2\n\treturn x\n}\n\nfunc h() int {\n\treturn 3\n}",
    theirs: "package a\n\nfunc f() int {\n\treturn 1\n}\n\nfunc g() int {\n\tx := 2\n\treturn x\n}\n\nfunc k() int {\n\treturn 4\n}",
    want: "package a\n\nfunc f() int {\n\treturn 1\n}\n\nfunc g() int {\n\tx := 2\n\treturn x\n}\n\nfunc h() int {\n\treturn 3\n}\n\nfunc k() int {\n\treturn 4\n}",
    swapped: "package a\n\nfunc f() int {\n\treturn 1\n}\n\nfunc g() int {\n\tx := 2\n\treturn x\n}\n\nfunc k() int {\n\treturn 4\n}\n\nfunc h() int {\n\treturn 3\n}",
};

const APPENDS: &[Append] = &[
    Append {
        name: "edit the last function, append another",
        path: "a.go",
        base: "package a\n\nfunc f() int {\n\treturn 1\n}\n\nfunc g() int {\n\tx := 2\n\treturn x\n}",
        ours: "package a\n\nfunc f() int {\n\treturn 1\n}\n\nfunc g() int {\n\tx := 2\n\treturn x + 5\n}",
        theirs: "package a\n\nfunc f() int {\n\treturn 1\n}\n\nfunc g() int {\n\tx := 2\n\treturn x\n}\n\nfunc h() int {\n\treturn 3\n}",
        want: "package a\n\nfunc f() int {\n\treturn 1\n}\n\nfunc g() int {\n\tx := 2\n\treturn x + 5\n}\n\nfunc h() int {\n\treturn 3\n}",
        swapped: "package a\n\nfunc f() int {\n\treturn 1\n}\n\nfunc g() int {\n\tx := 2\n\treturn x + 5\n}\n\nfunc h() int {\n\treturn 3\n}",
    },
    GO_BOTH_APPEND,
    Append {
        name: "edit the last function, append another",
        path: "a.ts",
        base: "export function f(): number {\n  return 1;\n}\n\nexport function g(): number {\n  const x = 2;\n  return x;\n}",
        ours: "export function f(): number {\n  return 1;\n}\n\nexport function g(): number {\n  const x = 2;\n  return x + 5;\n}",
        theirs: "export function f(): number {\n  return 1;\n}\n\nexport function g(): number {\n  const x = 2;\n  return x;\n}\n\nexport function h(): number {\n  return 3;\n}",
        want: "export function f(): number {\n  return 1;\n}\n\nexport function g(): number {\n  const x = 2;\n  return x + 5;\n}\n\nexport function h(): number {\n  return 3;\n}",
        swapped: "export function f(): number {\n  return 1;\n}\n\nexport function g(): number {\n  const x = 2;\n  return x + 5;\n}\n\nexport function h(): number {\n  return 3;\n}",
    },
    Append {
        name: "both append",
        path: "a.ts",
        base: "export function f(): number {\n  return 1;\n}\n\nexport function g(): number {\n  return 2;\n}",
        ours: "export function f(): number {\n  return 1;\n}\n\nexport function g(): number {\n  return 2;\n}\n\nexport function h(): number {\n  return 3;\n}",
        theirs: "export function f(): number {\n  return 1;\n}\n\nexport function g(): number {\n  return 2;\n}\n\nexport function k(): number {\n  return 4;\n}",
        want: "export function f(): number {\n  return 1;\n}\n\nexport function g(): number {\n  return 2;\n}\n\nexport function h(): number {\n  return 3;\n}\n\nexport function k(): number {\n  return 4;\n}",
        swapped: "export function f(): number {\n  return 1;\n}\n\nexport function g(): number {\n  return 2;\n}\n\nexport function k(): number {\n  return 4;\n}\n\nexport function h(): number {\n  return 3;\n}",
    },
    Append {
        name: "edit the last function, append another",
        path: "a.py",
        base: "def f():\n    return 1\n\n\ndef g():\n    x = 2\n    y = x\n    return y",
        ours: "def f():\n    return 1\n\n\ndef g():\n    x = 5\n    y = x\n    return y",
        theirs: "def f():\n    return 1\n\n\ndef g():\n    x = 2\n    y = x\n    return y\n\n\ndef h():\n    return 3",
        want: "def f():\n    return 1\n\n\ndef g():\n    x = 5\n    y = x\n    return y\n\n\ndef h():\n    return 3",
        swapped: "def f():\n    return 1\n\n\ndef g():\n    x = 5\n    y = x\n    return y\n\n\ndef h():\n    return 3",
    },
    Append {
        name: "both append",
        path: "a.py",
        base: "def f():\n    return 1\n\n\ndef g():\n    return 2",
        ours: "def f():\n    return 1\n\n\ndef g():\n    return 2\n\n\ndef h():\n    return 3",
        theirs: "def f():\n    return 1\n\n\ndef g():\n    return 2\n\n\ndef k():\n    return 4",
        want: "def f():\n    return 1\n\n\ndef g():\n    return 2\n\n\ndef h():\n    return 3\n\n\ndef k():\n    return 4",
        swapped: "def f():\n    return 1\n\n\ndef g():\n    return 2\n\n\ndef k():\n    return 4\n\n\ndef h():\n    return 3",
    },
];

impl Append {
    /// Merge in both orders with `eol` applied to every input, and check
    /// against `want` applied to both expected results.
    fn check(&self, eol: fn(&str) -> String, want: fn(&str) -> String) {
        let (b, o, t) = (eol(self.base), eol(self.ours), eol(self.theirs));
        for (ours, theirs, expected) in [(&o, &t, self.want), (&t, &o, self.swapped)] {
            assert_eq!(
                run(self.path, &b, ours, theirs),
                MergeOutcome::Clean(want(expected)),
                "{} {}: {ours:?} {theirs:?}",
                self.path,
                self.name
            );
        }
    }
}

/// A unit that was last, with no final newline, gets the file's own line end
/// when another unit follows it in the result (bead yonk-gv1i).
#[test]
fn appending_after_no_final_newline_in_an_lf_file() {
    for case in APPENDS {
        case.check(str::to_owned, str::to_owned);
    }
}

#[test]
fn appending_after_no_final_newline_keeps_crlf() {
    for case in APPENDS {
        case.check(crlf, crlf);
    }
}

/// A file that mixes line ends still gets a bare LF there.
#[test]
fn appending_after_no_final_newline_in_a_mixed_file_adds_lf() {
    fn mixed(text: &str) -> String {
        crlf(text).replacen("\r\n", "\n", 1)
    }
    fn want(text: &str) -> String {
        let last = text.rfind("}\n\nfunc").expect("two functions");
        let (head, tail) = text.split_at(last);
        format!("{}{}", mixed(head), crlf(tail).replacen("\r\n", "\n", 1))
    }
    GO_BOTH_APPEND.check(mixed, want);
}

#[test]
fn separator_is_crlf_only_when_every_line_end_is() {
    for (name, base, ours, theirs, want) in [
        ("all LF", "a\nb", "a\nc", "a\nd", "\n"),
        ("all CRLF", "a\r\nb", "a\r\nc", "a\r\nd", "\r\n"),
        ("one LF side", "a\r\nb", "a\r\nc", "a\nd", "\n"),
        ("one mixed side", "a\r\nb", "a\r\nb\nc", "a\r\nd", "\n"),
        ("no line ends", "a", "", "b", "\n"),
        ("CRLF where there are any", "", "a", "a\r\nb", "\r\n"),
        ("a lone CR is no line end", "a\rb", "a\r", "b", "\n"),
    ] {
        assert_eq!(separator(Sources { base, ours, theirs }), want, "{name}");
    }
}
