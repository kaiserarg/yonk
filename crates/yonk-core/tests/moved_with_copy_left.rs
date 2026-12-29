//! One side splits a function up but leaves a copy of a moved line behind,
//! and the other side edits that line (bead yonk-cw5k9.51). Git puts the edit
//! in one of the two: the other keeps the old behaviour.
use std::path::Path;
use yonk_core::{
    merge::{merge_files_report, MergeOptions, MergeReport},
    MergeOutcome,
};

const PATHS: [&str; 3] = ["m.py", "m.ts", "m.go"];

/// A definition: its name, its parameter and its body. A line that ends in
/// `()` is a call, any other one is `step("line")`.
type Def<'a> = (&'a str, &'a str, Vec<&'a str>);

fn render(path: &str, defs: &[Def]) -> String {
    let mut s = String::from(if path == "m.go" { "package p\n\n" } else { "" });
    for (name, param, body) in defs {
        let (head, indent, semi, end) = match path {
            "m.py" => (format!("def {name}({param}):"), "    ", "", ""),
            "m.ts" => (format!("function {name}({param}) {{"), "  ", ";", "}\n"),
            _ => {
                let typed = if param.is_empty() { "" } else { " int" };
                (format!("func {name}({param}{typed}) {{"), "\t", "", "}\n")
            }
        };
        s.push_str(&head);
        s.push('\n');
        for l in body {
            if l.ends_with("()") {
                s.push_str(&format!("{indent}{l}{semi}\n"));
            } else {
                s.push_str(&format!("{indent}step(\"{l}\"){semi}\n"));
            }
        }
        s.push_str(end);
        s.push('\n');
    }
    s
}

/// `defs` between `d0` and `z`, which no side touches.
fn file(path: &str, defs: &[Def]) -> String {
    let mut all = vec![("d0", "", vec!["a0", "a1"])];
    all.extend_from_slice(defs);
    all.push(("z", "", vec!["z0", "z1"]));
    render(path, &all)
}

const S: [&str; 6] = ["s0", "s1", "s2", "s3", "s4", "s5"];

#[derive(Clone, Copy, Debug)]
enum Edit {
    Replace(&'static str),
    Delete(&'static str),
    After(&'static str),
}

impl Edit {
    fn apply(self, lines: &[&'static str]) -> Vec<&'static str> {
        let mut out = Vec::new();
        for l in lines {
            match self {
                Edit::Replace(at) if at == *l => out.push("new"),
                Edit::Delete(at) if at == *l => {}
                Edit::After(at) if at == *l => out.extend([*l, "new"]),
                _ => out.push(*l),
            }
        }
        out
    }
}

/// How the mover splits `f`, which holds all of `S`.
#[derive(Clone, Copy, Debug)]
struct Split {
    /// The new name and parameter of `f`.
    name: &'static str,
    param: &'static str,
    /// The lines `f` keeps, before its call of `helper` or after it.
    kept: &'static [&'static str],
    call_first: bool,
    /// The lines of the new `helper`, which goes above `f` or below it.
    moved: &'static [&'static str],
    above: bool,
    /// The body of a function `g` above `f`, in base and in the mover's
    /// version. The other side leaves it alone.
    g: Option<[&'static [&'static str]; 2]>,
}

/// `f(x)` keeps `s0 s1 s2` and `helper` gets `s1` to `s5`.
const START_KEPT: Split = Split {
    name: "f",
    param: "x",
    kept: &["s0", "s1", "s2"],
    call_first: false,
    moved: &["s1", "s2", "s3", "s4", "s5"],
    above: true,
    g: None,
};

/// `f(x)` keeps `s3 s4 s5` and `helper` gets `s0` to `s4`.
const END_KEPT: Split = Split {
    kept: &["s3", "s4", "s5"],
    call_first: true,
    moved: &["s0", "s1", "s2", "s3", "s4"],
    above: false,
    ..START_KEPT
};

/// Base, the mover's version, the other side's version with `edit` in `f`,
/// and the split with `edit` in every copy.
fn versions(path: &str, split: Split, edit: Edit) -> [String; 4] {
    let with_g = |side: usize, mut defs: Vec<Def>| {
        if let Some(bodies) = split.g {
            defs.insert(0, ("g", "", bodies[side].to_vec()));
        }
        file(path, &defs)
    };
    let mover = |kept: Vec<&'static str>, moved: Vec<&'static str>| {
        let body = if split.call_first {
            [vec!["helper()"], kept].concat()
        } else {
            [kept, vec!["helper()"]].concat()
        };
        let mut defs = vec![(split.name, split.param, body), ("helper", "", moved)];
        if split.above {
            defs.reverse();
        }
        with_g(1, defs)
    };
    [
        with_g(0, vec![("f", "", S.to_vec())]),
        mover(split.kept.to_vec(), split.moved.to_vec()),
        with_g(0, vec![("f", "", edit.apply(&S))]),
        mover(edit.apply(split.kept), edit.apply(split.moved)),
    ]
}

/// The merge in both side orders.
fn merges([base, mover, other, _]: &[String; 4], path: &str) -> [MergeReport; 2] {
    [(mover, other), (other, mover)].map(|(o, t)| {
        merge_files_report(Path::new(path), base, o, t, &MergeOptions::default()).unwrap()
    })
}

fn assert_conflict(path: &str, split: Split, edit: Edit) {
    for r in merges(&versions(path, split, edit), path) {
        let shown = format!("{path} {split:?} {edit:?}: {r:?}");
        assert!(r.outcome.conflicts() > 0, "{shown}");
        assert!(r.refused_clean, "{shown}");
    }
}

fn assert_clean(path: &str, split: Split, edit: Edit) {
    let files = versions(path, split, edit);
    for r in merges(&files, path) {
        let want = MergeOutcome::Clean(files[3].clone());
        assert_eq!(r.outcome, want, "{path} {split:?} {edit:?}");
    }
}

#[test]
fn insertion_beside_a_line_left_as_a_copy_conflicts() {
    for path in PATHS {
        assert_conflict(path, START_KEPT, Edit::After("s2"));
    }
}

#[test]
fn edit_to_a_line_left_as_a_copy_conflicts() {
    // Not Python: of the 24,320 replaced or deleted copied lines probed, the
    // check in `merge/moved.rs` changed none. See the test below.
    for path in ["m.ts", "m.go"] {
        assert_conflict(path, END_KEPT, Edit::Replace("s3"));
        assert_conflict(path, END_KEPT, Edit::Delete("s3"));
    }
}

#[test]
fn a_copy_conflicts_when_the_mover_deletes_the_line_elsewhere() {
    // The file holds `s2` as often as base does: the copy in `f` is new, the
    // one in `g` is gone.
    let split = Split {
        g: Some([&["g0", "s2", "g1"], &["g0", "g1"]]),
        ..START_KEPT
    };
    for path in PATHS {
        assert_conflict(path, split, Edit::After("s2"));
    }
}

#[test]
fn edit_to_moved_code_merges_beside_an_untouched_look_alike() {
    let g: &[&str] = &["g0", "s2", "s3", "g1"];
    let split = Split {
        g: Some([g, g]),
        ..START_KEPT
    };
    for path in PATHS {
        assert_clean(path, split, Edit::Replace("s3"));
    }
}

#[test]
fn edit_to_moved_code_merges() {
    let no_copy = Split {
        kept: &["s0"],
        ..START_KEPT
    };
    for path in PATHS {
        assert_clean(path, no_copy, Edit::Replace("s3"));
        // Copies of other lines don't matter.
        assert_clean(path, START_KEPT, Edit::Replace("s3"));
    }
}

#[test]
fn edit_to_a_line_that_did_not_move_merges() {
    for path in PATHS {
        assert_clean(path, START_KEPT, Edit::Replace("s0"));
        assert_clean(path, END_KEPT, Edit::Replace("s5"));
    }
}

/// The code went into a helper that the old function calls, so git conflicts
/// and `merge/moved.rs` makes the edit of `start` in the helper itself. Both
/// functions hold `limit := base * 2` now.
const LIMIT_BASE: &str = "\
package a

func Run(jobs []*Job, base int) {
\tlimit := base * 2
\topen(base)
\tcheck(base)
\tfor _, j := range jobs {
\t\tprepare(j, limit)
\t\tstart(j)
\t\tlog(j)
\t}
\tdone(limit)
\tflush()
\treport()
\tnotify()
\tstop()
\tleave()
}
";

const LIMIT_MOVED: &str = "\
package a

func Run(jobs []*Job, base int) {
\tlimit := base * 2
\topen(base)
\tcheck(base)
\tstartAll(jobs, base)
\tdone(limit)
\tflush()
\treport()
\tnotify()
\tstop()
\tleave()
}

func startAll(jobs []*Job, base int) {
\tlimit := base * 2
\tfor _, j := range jobs {
\t\tprepare(j, limit)
\t\tstart(j)
\t\tlog(j)
\t}
}
";

#[test]
fn an_edit_beside_a_copy_conflicts_when_another_follows_the_code() {
    // `text` with `to` for the first `from`: `Run` comes before the helper.
    let swap = |text: &str, from: &str, to: &str| {
        assert!(text.contains(from), "{from:?} in\n{text}");
        text.replacen(from, to, 1)
    };
    let start = |text: &str| swap(text, "start(j)", "start(j, 1)");
    let after = |text: &str, line: &str| swap(text, line, &format!("{line}\n\ttrace()"));
    let merged = |base: &str, mover: &str, other: String| {
        let files = [base.into(), mover.into(), other, String::new()];
        merges(&files, "m.go").map(|r| r.outcome)
    };
    let (base, moved) = (LIMIT_BASE, LIMIT_MOVED);
    let limit = "limit := base * 2";

    let want = MergeOutcome::Clean(start(moved));
    assert_eq!(merged(base, moved, start(base)), [want.clone(), want]);
    let want = MergeOutcome::Clean(after(&start(moved), "flush()"));
    let got = merged(base, moved, after(&start(base), "flush()"));
    assert_eq!(got, [want.clone(), want]);

    // The last line of `Run` has a copy as well, but a new function below
    // `Run` is not an edit beside it.
    let moved_last = format!("{moved}\nfunc quit() {{\n\tleave()\n}}\n");
    let extra = "\nfunc extra() {\n\ttrace()\n}\n";
    let got = merged(base, &moved_last, format!("{}{extra}", start(base)));
    // Each side adds functions there: ours come first.
    let end = "\tleave()\n}\n";
    let want = start(&moved_last);
    let want = [
        format!("{want}{extra}"),
        swap(&want, end, &format!("{end}{extra}")),
    ];
    assert_eq!(got, want.map(MergeOutcome::Clean));
    let got = merged(base, &moved_last, after(&start(base), "leave()"));
    assert!(got.iter().all(|r| r.conflicts() > 0), "{got:?}");

    // The mover may also cut the line from another function, so that the file
    // holds it as often as before.
    let scale = |body: &str| format!("\nfunc scale(base int) {{\n{body}\tuse(base)\n}}\n");
    let base_cut = format!("{base}{}", scale("\tlimit := base * 2\n\tlog(limit)\n"));
    let moved_cut = format!("{moved}{}", scale(""));
    let mut wrong = Vec::new();
    for (name, base, moved) in [("copy", base, moved), ("cut", &base_cut, &moved_cut)] {
        for (edit, other) in [
            ("after", after(&start(base), limit)),
            ("before", swap(&start(base), "\tlimit", "\ttrace()\n\tlimit")),
            ("replaced", swap(&start(base), limit, "limit := twice(base)")),
        ] {
            for got in merged(base, moved, other.clone()) {
                if got.conflicts() == 0 {
                    wrong.push(format!("{name}, {edit}: {got:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The edit reaches only the copy, and the merge of `f` alone is clean (bead
/// yonk-cw5k9.56).
#[test]
fn edit_to_a_copy_conflicts_when_the_old_function_merges_alone() {
    let mut wrong = Vec::new();
    let mut check = |path: &str, split: Split, edit: Edit| {
        for r in merges(&versions(path, split, edit), path) {
            if r.outcome.conflicts() == 0 {
                wrong.push(format!("{path} {split:?} {edit:?}: {:?}", r.strategy));
            }
        }
    };
    for path in PATHS {
        for above in [false, true] {
            let split = Split {
                param: "",
                above,
                ..START_KEPT
            };
            check(path, split, Edit::Replace("s1"));
            check(path, split, Edit::Delete("s1"));
        }
        // `f` is renamed too.
        let renamed = Split {
            name: "run",
            moved: &S,
            ..START_KEPT
        };
        check(path, renamed, Edit::After("s1"));
    }
    check("m.py", END_KEPT, Edit::Replace("s3"));
    check("m.py", END_KEPT, Edit::Delete("s3"));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_copy_conflicts_when_the_code_moved_into_an_existing_function() {
    let moved = ["g0", "s1", "s2", "s3", "s4", "s5"];
    for path in PATHS {
        for edit in [Edit::Replace("s1"), Edit::Delete("s1")] {
            let with = |g: &[&'static str], f: Vec<&'static str>| {
                file(path, &[("g", "", g.to_vec()), ("f", "", f)])
            };
            let files = [
                with(&moved[..1], S.to_vec()),
                with(&moved, vec!["s0", "s1", "g()"]),
                with(&moved[..1], edit.apply(&S)),
                String::new(),
            ];
            for r in merges(&files, path) {
                assert!(r.outcome.conflicts() > 0, "{path} {edit:?}: {r:?}");
            }
        }
    }
}

#[test]
fn a_copy_away_from_the_moved_code_conflicts() {
    let other = LIMIT_BASE.replace("limit := base * 2", "limit := twice(base)");
    let go = [LIMIT_BASE, LIMIT_MOVED, &other, ""].map(String::from);
    let mut all = vec![("m.go", go)];
    let split = Split {
        kept: &["s0", "s1", "s2"],
        moved: &["s0", "s3", "s4", "s5"],
        ..START_KEPT
    };
    all.extend(PATHS.map(|path| (path, versions(path, split, Edit::Replace("s0")))));
    for (path, files) in all {
        for r in merges(&files, path) {
            assert!(r.outcome.conflicts() > 0, "{path}: {r:?}");
        }
    }
}

#[test]
fn a_new_function_that_only_shares_the_edited_line_merges() {
    // `f` loses `s4` and `s5` for good; `helper` has none of them.
    let split = Split {
        kept: &["s0", "s1", "s2", "s3"],
        moved: &["s1", "h0"],
        ..START_KEPT
    };
    let renamed = Split {
        name: "run",
        kept: &["s0", "s1", "s2", "s3", "s4", "s5"],
        ..split
    };
    for path in PATHS {
        for split in [split, renamed] {
            let mut files = versions(path, split, Edit::Replace("s1"));
            // The edit stays in `f`: the line in `helper` is not a copy.
            let mut defs = vec![
                ("helper", "", split.moved.to_vec()),
                (split.name, split.param, split.kept.to_vec()),
            ];
            defs[1].2.push("helper()");
            defs[1].2[1] = "new";
            files[3] = file(path, &defs);
            for r in merges(&files, path) {
                let want = MergeOutcome::Clean(files[3].clone());
                assert_eq!(r.outcome, want, "{path} {split:?}");
            }
        }
    }
}
