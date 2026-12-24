//! Both sides add one key to a `.env` or `.properties` file, at places git's
//! line merge keeps apart: its clean merge holds the key twice, and most
//! loaders silently ignore one of the values. Yonk conflicts. Everything else
//! stays exactly as git merges it.

use std::path::Path;

use yonk_core::line::{self, merge_lines_with_options, DiffAlgorithm, Labels};
use yonk_core::merge::{merge_files_report, MergeReport};
use yonk_core::{MergeOptions, MergeOutcome};

const ENV: &str = ".env";
const PROPS: &str = "a.properties";
const DIFFS: [DiffAlgorithm; 2] = [DiffAlgorithm::Myers, DiffAlgorithm::Histogram];

/// The base of the bead's case.
const BODY: &str = "B=1\nC=2\nD=3\nE=4\n";

fn options(diff_algorithm: DiffAlgorithm) -> MergeOptions {
    MergeOptions {
        line: line::MergeOptions {
            diff_algorithm,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn report(path: &str, [b, o, t]: [&str; 3], diff: DiffAlgorithm) -> MergeReport {
    merge_files_report(Path::new(path), b, o, t, &options(diff)).expect("merges")
}

fn git([b, o, t]: [&str; 3], diff: DiffAlgorithm) -> line::LineMerge {
    merge_lines_with_options(b, o, t, &Labels::default(), &options(diff).line)
}

/// Run `check` for both side orders and both line diffs.
fn each([b, o, t]: [&str; 3], mut check: impl FnMut([&str; 3], DiffAlgorithm)) {
    for diff in DIFFS {
        check([b, o, t], diff);
        check([b, t, o], diff);
    }
}

fn refs(s: &[String; 3]) -> [&str; 3] {
    [&s[0], &s[1], &s[2]]
}

/// `body`, with `top` added above it by one side and `end` below it by the
/// other.
fn ends(top: &str, body: &str, end: &str) -> [String; 3] {
    [
        body.to_owned(),
        format!("{top}{body}"),
        format!("{body}{end}"),
    ]
}

/// Git merges `sides` cleanly with both additions; Yonk refuses that with one
/// conflict that names `key`.
fn assert_refused(path: &str, sides: &[String; 3], key: &str) {
    let added = |side: &str| side.len() - sides[0].len();
    each(refs(sides), |sides, diff| {
        let lm = git(sides, diff);
        assert!(lm.is_clean(), "{path}: git is clean: {sides:?}");
        let both = sides[0].len() + added(sides[1]) + added(sides[2]);
        assert_eq!(lm.text.len(), both, "{path}: git keeps both: {sides:?}");
        let r = report(path, sides, diff);
        let MergeOutcome::Conflict { merged, conflicts } = &r.outcome else {
            panic!("{path}, {diff:?}: {r:?}");
        };
        assert_eq!(*conflicts, 1, "{path}");
        assert!(merged.contains(sides[1]), "{path}: keeps ours");
        assert!(merged.contains(sides[2]), "{path}: keeps theirs");
        let marker = format!("<<<<<<< ours (yonk: git's line merge defines key `{key}` twice)");
        assert_eq!(merged.lines().next(), Some(marker.as_str()), "{path}");
        assert!(r.refused_clean, "{path}");
        assert_eq!(r.line_conflicts, Some(0), "{path}");
        assert_eq!((r.breaks, &r.config_break), (0, &None), "{path}");
    });
}

/// Git merges `sides` cleanly, and Yonk keeps that byte for byte.
fn assert_as_git(path: &str, sides: &[String; 3]) {
    each(refs(sides), |sides, diff| {
        let lm = git(sides, diff);
        assert!(lm.is_clean(), "{path}: git is clean: {sides:?}");
        let r = report(path, sides, diff);
        assert_eq!(r.outcome, MergeOutcome::Clean(lm.text), "{path}, {diff:?}");
        assert!(!r.refused_clean, "{path}");
    });
}

#[test]
fn different_values_conflict() {
    for path in [ENV, ".env.local", "config/.env.production", PROPS] {
        assert_refused(path, &ends("N=1\n", BODY, "N=9\n"), "N");
        assert_refused(path, &ends("n=1\n", BODY, "n=9\n"), "n");
    }
}

#[test]
fn other_spellings_conflict() {
    let crlf = |s: String| s.replace('\n', "\r\n");
    for (path, top, body, end, key) in [
        (ENV, "export N=1\n", BODY, "N=9\n", "N"),
        (ENV, "N = 1 # it's\n", BODY, "  N='9'\n", "N"),
        (ENV, "N=1\n", "A=\"x\nN=5\ny\"\nB=1\nC=1\n", "N=9\n", "N"),
        (PROPS, "n: 1\n", BODY, "n 9\n", "n"),
        (PROPS, "\\u006e=1\n", BODY, "n=9\n", "n"),
        (PROPS, "ke\\\n  y=1\n", BODY, "key=9\n", "key"),
        // The marker stays one line.
        (PROPS, "a\\nb=1\n", BODY, "a\\nb=9\n", "a b"),
        (PROPS, "n=1\n", "b=1\\\n  n=5\nc=1\nd=1\n", "n=9\n", "n"),
    ] {
        let sides = ends(top, body, end);
        assert_refused(path, &sides, key);
        assert_refused(path, &sides.map(crlf), key);
    }
}

/// Of several keys the marker names the first one, cut to 80 characters.
#[test]
fn the_marker_names_one_short_key() {
    let sides = ends("Z=1\nN=1\n", BODY, "N=9\nZ=9\n");
    assert_refused(ENV, &sides, "N");
    let long = "k".repeat(100);
    let sides = ends(&format!("{long}=1\n"), BODY, &format!("{long}=9\n"));
    assert_refused(PROPS, &sides, &long[..80]);
}

#[test]
fn the_same_value_is_never_kept_twice() {
    for path in [ENV, PROPS] {
        assert_refused(path, &ends("N=1\n", BODY, "N=1\n"), "N");
        // Added at the same place, git keeps it once.
        let same = [
            BODY.to_owned(),
            format!("{BODY}N=1\n"),
            format!("A=0\n{BODY}N=1\n"),
        ];
        assert_as_git(path, &same);
        let merged = git(refs(&same), DiffAlgorithm::Myers).text;
        assert_eq!(merged.matches("N=1").count(), 1, "{merged}");
    }
}

#[test]
fn everything_else_stays_as_git_merges_it() {
    let mut cases = vec![
        // Uncertain or repeated by design, for one flavor.
        (ENV, ends("N=1\n", BODY, "M=\"x\nN=9\n\"\n")),
        (ENV, ends("N=1\n", &format!("A='x\n{BODY}"), "N=9\n")),
        (ENV, ends("N=1\n", &format!("just text\n{BODY}"), "N=9\n")),
        (PROPS, ends("! n=1\n", BODY, "n=9\n")),
        (PROPS, ends("n=1\n", BODY, "m=x\\\n  n=9\n")),
        (PROPS, ends("n=1\n", "b=1\nc=1\n#---\nb=2\nc=2\n", "n=9\n")),
        (PROPS, ends("n=1\n", &format!("\\u12=1\n{BODY}"), "n=9\n")),
        (
            PROPS,
            [
                "[a]\nb=1\nc=1\n[b]\nb=1\nc=1\n".to_owned(),
                "[a]\nn=1\nb=1\nc=1\n[b]\nb=1\nc=1\n".to_owned(),
                "[a]\nb=1\nc=1\n[b]\nb=1\nc=1\nn=9\n".to_owned(),
            ],
        ),
    ];
    for path in [ENV, PROPS] {
        cases.extend([
            // Different keys.
            (path, ends("N=1\n", BODY, "M=9\n")),
            (path, ends("N=1\n", BODY, "n=9\n")),
            // A comment is not a key.
            (path, ends("# N=1\n", BODY, "N=9\n")),
            // Base repeats the key.
            (path, ends("A=1\n", &format!("N=1\nN=2\n{BODY}"), "Z=1\n")),
            // One side repeats it.
            (path, ends("N=1\nN=2\n", BODY, "Z=1\n")),
            (path, ends("Z=1\n", &format!("N=1\n{BODY}"), "N=2\n")),
        ]);
    }
    // Other files, where a key may repeat or nothing is known.
    for path in ["a.ini", "a.cfg", ".envrc", "a.properties.bak"] {
        cases.push((path, ends("N=1\n", BODY, "N=9\n")));
    }
    for (path, sides) in &cases {
        assert_as_git(path, sides);
    }
}

/// Where git conflicts, its conflicts are kept byte for byte.
#[test]
fn a_conflict_stays_the_same_conflict() {
    let cases = [
        ["A=1\n", "A=2\n", "A=3\n"],
        ["A=1\n", "A=1\nN=1\n", "A=1\nN=2\n"],
        ["", "N=1\n", "N=2\n"],
        ["A=1\nB=1\n", "B=1\n", "A=2\nB=1\n"],
        // Also where a key is added twice elsewhere.
        [
            "A=1\nB=1\nC=1\nD=1\nE=1\n",
            "N=1\nA=1\nB=1\nC=2\nD=1\nE=1\n",
            "A=1\nB=1\nC=3\nD=1\nE=1\nN=9\n",
        ],
    ];
    for path in [ENV, PROPS] {
        for case in cases {
            each(case, |sides, diff| {
                let lm = git(sides, diff);
                assert!(!lm.is_clean(), "{sides:?}");
                let want = MergeOutcome::Conflict {
                    merged: lm.text,
                    conflicts: lm.conflicts,
                };
                assert_eq!(report(path, sides, diff).outcome, want, "{path}: {sides:?}");
            });
        }
    }
}

#[test]
fn odd_input_never_panics() {
    let odd = [
        "", "=", "\\", "a\\", "\\u12", "\\ué", "A='", "A=\"\\", "export", "export ", "é=1", "\r",
        "a\r\n", "\u{feff}", "#---", "[",
    ];
    for b in odd {
        for o in odd {
            for t in odd {
                for path in [ENV, PROPS] {
                    report(path, [b, o, t], DiffAlgorithm::Myers);
                }
            }
        }
    }
    // The merge only reads keys once git's result is clean: make it so.
    for x in odd {
        for y in odd {
            let sides = ends(&format!("{x}\nN=1\n"), BODY, &format!("N=9\n{y}"));
            each(refs(&sides), |sides, diff| {
                for path in [ENV, PROPS] {
                    report(path, sides, diff);
                }
            });
        }
    }
}
