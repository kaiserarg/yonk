//! One side rewrites an `if` header of several lines, comment included, the
//! other edits its body (bead yonk-kyeli). Go only: in TS/JS and Python a
//! header of several lines still conflicts.

use std::path::Path;
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> Option<String> {
    let opts = MergeOptions::default();
    match merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge") {
        MergeOutcome::Clean(text) => Some(text),
        _ => None,
    }
}

/// Apply `(from, to)` edits, each to the first match.
fn edit(text: &str, edits: &[(&str, &str)]) -> String {
    edits.iter().fold(text.to_owned(), |t, (from, to)| {
        assert!(t.contains(from), "{from:?} not in {t}");
        t.replacen(from, to, 1)
    })
}

type Edits<'a> = &'a [(&'a str, &'a str)];
/// Why, path, base, one side's edits, the other side's edits.
type Case<'a> = (&'a str, &'a str, &'a str, Edits<'a>, Edits<'a>);

/// Merge every case both ways. A clean one must hold both sides' edits.
fn check(cases: &[Case], clean: bool) {
    for (why, path, base, a, b) in cases {
        let (x, y) = (edit(base, a), edit(base, b));
        assert!(
            !merge_lines(base, &x, &y, &Labels::default()).is_clean(),
            "{why}: the line merge is clean, so this case tests nothing"
        );
        let want = clean.then(|| edit(&x, b));
        assert_eq!(merge(path, base, &x, &y), want, "{why}");
        assert_eq!(merge(path, base, &y, &x), want, "{why} (swapped)");
    }
}

/// The fixture `if-condition-with-comment` of `docs/bench/AGENT_PRS.md`.
const BASE: &str = r#"package matching

func (c *physicalTaskQueueManagerImpl) TrySyncMatch(ctx context.Context, task *internalTask) (syncMatchOutcome, error) {
	if !task.isForwarded() {
		c.liveness.markAlive()
		if disable, _ := testhooks.Get(c.testHooks, testhooks.MatchingDisableSyncMatch, c.ns.ID()); disable {
			return syncMatchNoPoller, nil
		}
	}

	return c.matcher.Offer(ctx, task)
}
"#;
const OURS: &str = r#"package matching

func (c *physicalTaskQueueManagerImpl) TrySyncMatch(ctx context.Context, task *internalTask) (syncMatchOutcome, bool, error) {
	if !task.isForwarded() {
		c.liveness.markAlive()
		if disable, _ := testhooks.Get(c.testHooks, testhooks.MatchingDisableSyncMatch, c.ns.ID()); disable {
			return syncMatchNoPoller, false, nil
		}
	}

	return c.matcher.Offer(ctx, task)
}
"#;
const THEIRS: &str = r#"package matching

func (c *physicalTaskQueueManagerImpl) TrySyncMatch(ctx context.Context, task *internalTask) (syncMatchOutcome, error) {
	if !task.isForwarded() {
		c.liveness.markAlive()

		// If failpoint is enabled, the task is persisted and dispatched from the backlog.
		if registry := c.failpointRegistry; registry != nil &&
			SkipSyncMatch.Trip(registry, failpoint.Scope{NamespaceID.Is(c.ns.ID())}...) {
			return syncMatchNoPoller, nil
		}
	}

	return c.matcher.Offer(ctx, task)
}
"#;
const EXPECTED: &str = r#"package matching

func (c *physicalTaskQueueManagerImpl) TrySyncMatch(ctx context.Context, task *internalTask) (syncMatchOutcome, bool, error) {
	if !task.isForwarded() {
		c.liveness.markAlive()

		// If failpoint is enabled, the task is persisted and dispatched from the backlog.
		if registry := c.failpointRegistry; registry != nil &&
			SkipSyncMatch.Trip(registry, failpoint.Scope{NamespaceID.Is(c.ns.ID())}...) {
			return syncMatchNoPoller, false, nil
		}
	}

	return c.matcher.Offer(ctx, task)
}
"#;

// `keep()` parts the body edit from the block's end.
const ONE: &str = "package q

func f(p *T, c *C, id string) {
\tstart()
\tif p.x {
\t\ta()
\t\tkeep()
\t}
\tdone(id)
}
";
/// The header of `ONE` over three lines, under a comment.
const MANY: &str = "package q

func f(p *T, c *C, id string) {
\tstart()
\t// Why.
\tif p.x &&
\t\tp.y &&
\t\tc.on(id) {
\t\ta()
\t\tkeep()
\t}
\tdone(id)
}
";
const BIND: &str = "package q

func f(c *C, id string) {
\tstart()
\tif v, err := get(
\t\tid,
\t); bad(err) {
\t\ta()
\t\tkeep()
\t}
\tdone(id)
}
";
const IF: &str = "\tif p.x {";
const BODY: (&str, &str) = ("a()", "a(1)");
const LONG: (&str, &str) = (IF, "\tif p.x &&\n\t\tp.y {");

#[test]
fn merges_the_fixture() {
    let want = Some(EXPECTED.to_owned());
    assert_eq!(merge("a.go", BASE, OURS, THEIRS), want);
    assert_eq!(merge("a.go", BASE, THEIRS, OURS), want, "swapped");
}

#[test]
fn merges_a_header_of_several_lines() {
    let blank = [(IF, "\n\t// Why.\n\tif p.x &&\n\t\tp.y {")];
    let old = ONE.replace(IF, "\t// Old.\n\tif p.x {");
    let commented = MANY.replace("p.y &&", "p.y && // two");
    check(
        &[
            ("one line to several", "a.go", ONE, &[LONG], &[BODY]),
            ("a blank line and a comment", "a.go", ONE, &blank, &[BODY]),
            (
                "a comment without a blank line",
                "a.go",
                ONE,
                &[(IF, "\t// Why.\n\tif p.y && p.x {")],
                &[BODY],
            ),
            (
                "a block comment",
                "a.go",
                ONE,
                &[(IF, "\t/* Why. */\n\tif p.x &&\n\t\tp.y {")],
                &[BODY],
            ),
            (
                "several lines to one",
                "a.go",
                MANY,
                &[("p.x &&\n\t\tp.y &&\n\t\tc.on(id)", "p.x && p.y")],
                &[BODY],
            ),
            (
                "only the last line",
                "a.go",
                MANY,
                &[("c.on(id)", "c.off(id)")],
                &[BODY],
            ),
            (
                "only the last line, a comment inside",
                "a.go",
                &commented,
                &[("c.on(id)", "c.off(id)")],
                &[BODY],
            ),
            (
                "the comment replaced",
                "a.go",
                &old,
                &[("\t// Old.\n\tif p.x {", "\t// New.\n\tif p.x &&\n\t\tp.y {")],
                &[BODY],
            ),
            (
                "a call over several lines, its names not used",
                "a.go",
                BIND,
                &[("v, err := get(\n\t\tid,\n\t); bad(err)", "check(id)")],
                &[BODY],
            ),
        ],
        true,
    );
}

/// A blank line that comes with the new header may repeat one of the function,
/// but not one that comes with another statement.
#[test]
fn a_repeated_blank_line_merges_only_above_a_header() {
    let spaced = ONE.replace("\tstart()", "\tlog()\n\n\tstart()\n\tmid()");
    let long = "\n\t// Why.\n\tif p.x &&\n\t\tp.y {";
    check(
        &[("header", "a.go", &spaced, &[(IF, long)], &[BODY])],
        true,
    );
    check(
        &[
            (
                "statement",
                "a.go",
                &spaced,
                &[("\tstart()", "\n\tstart(1)")],
                &[("mid()", "mid(2)")],
            ),
            (
                "header, and a statement",
                "a.go",
                &spaced,
                &[("\tstart()", "\n\tstart(1)"), (IF, long)],
                &[BODY],
            ),
            (
                "header, next to an edit above it",
                "a.go",
                &spaced,
                &[(IF, long)],
                &[("mid()", "mid(2)"), BODY],
            ),
        ],
        false,
    );
}

/// The edited lines may use no name that either header declares.
#[test]
fn a_declared_name_the_body_uses_conflicts() {
    let lost = [("v, err := get(\n\t\tid,\n\t); bad(err)", "check(id)")];
    let used = BIND.replace("a()", "a(err)");
    let later = BIND.replace("done(id)", "done(id, err)");
    let new = [(IF, "\tif n := c.reg; n != nil &&\n\t\ttrip(n) {")];
    let reads_n = ONE.replace("a()", "a(n)");
    let fixture = [
        (
            "disable, _ := testhooks.Get(c.testHooks, testhooks.MatchingDisableSyncMatch, c.ns.ID()); disable {",
            "registry := c.failpointRegistry; registry != nil &&\n\t\t\tSkipSyncMatch.Trip(registry) {",
        ),
    ];
    check(
        &[
            ("newly", "a.go", BIND, &lost, &[("a()", "a(err)")]),
            ("newly, v", "a.go", BIND, &lost, &[("a()", "a(v)")]),
            ("already", "a.go", &used, &lost, &[("a(err)", "a(err, 1)")]),
            (
                "further down",
                "a.go",
                BIND,
                &lost,
                &[BODY, ("keep()", "keep(v)")],
            ),
            (
                "after the block",
                "a.go",
                &later,
                &lost,
                &[BODY, ("err)", "err, 1)")],
            ),
            (
                "by the new header",
                "a.go",
                &reads_n,
                &new,
                &[("a(n)", "a(n, 1)")],
            ),
            (
                "by the new header, newly",
                "a.go",
                ONE,
                &new,
                &[("a()", "a(n)")],
            ),
            (
                "in the fixture",
                "a.go",
                BASE,
                &fixture,
                &[("syncMatchNoPoller, nil", "syncMatchNoPoller, disable")],
            ),
        ],
        false,
    );
}

#[test]
fn a_body_edit_that_is_not_plain_conflicts() {
    let member = ONE.replace("a()", "a(p.y)");
    let exit = ONE.replace("keep()", "return");
    let literal = ONE.replace("a()", "a(\"k\")");
    let k = [(IF, "\tif p.x &&\n\t\tis(p.y, \"k\") {")];
    check(
        &[
            (
                "a tested value",
                "a.go",
                &member,
                &[LONG],
                &[("a(p.y)", "a(p.y, 1)")],
            ),
            (
                "a value tested on a later line of the old header",
                "a.go",
                &MANY.replace("a()", "a(p.y)"),
                &[("c.on(id)", "c.off(id)")],
                &[("a(p.y)", "a(p.y, 1)")],
            ),
            (
                "a line added",
                "a.go",
                ONE,
                &[LONG],
                &[("a()", "a(1)\n\t\tb()")],
            ),
            (
                "an exit dropped",
                "a.go",
                &exit,
                &[LONG],
                &[BODY, ("return", "note()")],
            ),
            (
                "an exit added",
                "a.go",
                ONE,
                &[LONG],
                &[("a()", "return")],
            ),
            (
                "a literal of a later header line",
                "a.go",
                &literal,
                &k,
                &[("\"k\"", "\"j\"")],
            ),
            (
                "a number, and a comparison on a later line",
                "a.go",
                ONE,
                &[(IF, "\tif p.x &&\n\t\tn > lim {")],
                &[BODY],
            ),
        ],
        false,
    );
}

#[test]
fn a_term_turned_round_conflicts() {
    let call = ONE.replace("p.x", "off(c.id())");
    let to = |t: &'static str| [("off(c.id())", t)];
    let err = ONE.replace("p.x", "err := get(id); err != nil");
    let found = ONE.replace("p.x", "ok := has(id); ok");
    let bound = ONE.replace("p.x", "d := off(id); d");
    check(
        &[
            (
                "on a later line",
                "a.go",
                ONE,
                &[(IF, "\tif p.y &&\n\t\t!p.x {")],
                &[BODY],
            ),
            (
                "on the last line only",
                "a.go",
                MANY,
                &[("c.on(id)", "!c.on(id)")],
                &[BODY],
            ),
            (
                "err != nil to err == nil",
                "a.go",
                &err,
                &[("get(id); err != nil", "load(id); err == nil &&\n\t\tp.y")],
                &[BODY],
            ),
            (
                "a call's result against nil",
                "a.go",
                &found,
                &[("ok := has(id); ok", "n := get(id); n != nil &&\n\t\tp.y")],
                &[BODY],
            ),
            (
                "a call's result against nil, next to two tests",
                "a.go",
                &bound,
                &[("d := off(id); d", "n := get(k); n != nil &&\n\t\ttrip(id)")],
                &[BODY],
            ),
            (
                "a found value the old header tests",
                "a.go",
                ONE,
                &[("p.x", "n := p.x; n != nil &&\n\t\tp.y")],
                &[BODY],
            ),
            ("wrapped", "a.go", &call, &to("not(off(c.id()))"), &[BODY]),
            (
                "wrapped, over several lines",
                "a.go",
                &call,
                &to("p.y &&\n\t\tnot(off(c.id()))"),
                &[BODY],
            ),
            (
                "wrapped, through another owner",
                "a.go",
                &call,
                &to("not(c.off(c.id()))"),
                &[BODY],
            ),
            ("a method of the result", "a.go", &call, &to("off(c.id()).not(c.id())"), &[BODY]),
            ("a zero value", "a.go", &call, &to("eq(c.id(), T{})"), &[BODY]),
            ("a literal", "a.go", &call, &to("eq(c.id(), false)"), &[BODY]),
            ("a negated argument", "a.go", &call, &to("on(!c.id())"), &[BODY]),
        ],
        false,
    );
    // Another test of the same argument.
    let found = "n := c.reg; n != nil &&\n\t\ttrip(id)";
    check(
        &[
            ("two tests", "a.go", &call, &to("trip(k, S{is(c.id())}...)"), &[BODY]),
            ("a value that is found, too", "a.go", &bound, &[("d := off(id); d", found)], &[BODY]),
        ],
        true,
    );
}

#[test]
fn a_header_that_is_not_provable_conflicts() {
    let other = ("\t}\n\tdone", "\t} else {\n\t\tz()\n\t}\n\tdone");
    let for_loop = ONE.replace("if p.x", "for p.x");
    let func = ONE.replace("p.x", "p.x && any(func() bool { return p.z })");
    let two = ONE.replace("if p.x", "if p.y { b() }; if p.x");
    let lines = MANY.replace("p.x &&", "p.q &&");
    let ts = "export function f(p: T): void {
  if (p.x) {
    a();
    keep();
  }
}
";
    let ts_long = ts.replace("(p.x)", "(p.x &&\n    p.z)");
    let py = "def f(p):
    if p.x:
        a()
        keep()
";
    let py_long = py.replace("p.x:", "(p.x and\n            p.z):");
    check(
        &[
            ("else added", "a.go", ONE, &[LONG, other], &[BODY]),
            ("else added below", "a.go", ONE, &[LONG], &[BODY, other]),
            (
                "both edit the header",
                "a.go",
                MANY,
                &[("c.on(id)", "c.off(id)")],
                &[("p.x &&", "p.z &&"), BODY],
            ),
            (
                "two places of the header",
                "a.go",
                &lines,
                &[("p.q &&", "p.w &&"), ("c.on(id)", "c.off(id)")],
                &[BODY],
            ),
            (
                "for",
                "a.go",
                &for_loop,
                &[("for p.x {", "for p.x &&\n\t\tp.y {")],
                &[BODY],
            ),
            (
                "a function literal, old",
                "a.go",
                &func,
                &[("p.x &&", "p.x && p.y &&")],
                &[BODY],
            ),
            (
                "a function literal, new",
                "a.go",
                ONE,
                &[(IF, "\tif p.x && any(func() bool {\n\t\treturn p.z\n\t}) {")],
                &[BODY],
            ),
            (
                "a block before the if",
                "a.go",
                &two,
                &[("if p.x {", "if p.x &&\n\t\tp.z {")],
                &[BODY],
            ),
            (
                "code above the header",
                "a.go",
                ONE,
                &[(IF, "\tb()\n\tif p.x &&\n\t\tp.y {")],
                &[BODY],
            ),
            (
                "a blank line and code above the header",
                "a.go",
                ONE,
                &[(IF, "\n\tb()\n\tif p.x &&\n\t\tp.y {")],
                &[BODY],
            ),
            (
                "a comment of several lines above the header",
                "a.go",
                ONE,
                &[(IF, "\t/* Why\n\t   not. */\n\tif p.x &&\n\t\tp.y {")],
                &[BODY],
            ),
            (
                "ts, new header",
                "a.ts",
                ts,
                &[("(p.x)", "(p.x &&\n    p.y)")],
                &[BODY],
            ),
            ("ts, old header", "a.ts", &ts_long, &[("p.z", "p.w")], &[BODY]),
            (
                "ts, a comment",
                "a.ts",
                ts,
                &[("  if (p.x)", "  // Why.\n  if (p.y && p.x)")],
                &[BODY],
            ),
            (
                "python, new header",
                "a.py",
                py,
                &[("p.x:", "(p.x and\n            p.y):")],
                &[BODY],
            ),
            ("python, old header", "a.py", &py_long, &[("p.z", "p.w")], &[BODY]),
        ],
        false,
    );
}

/// Odd input gives the same status both ways, and never a panic.
#[test]
fn odd_input_does_not_panic() {
    let crlf = |s: &str| s.replace('\n', "\r\n");
    let [b, o, t] = [BASE, OURS, THEIRS].map(crlf);
    assert_eq!(merge("a.go", &b, &o, &t), Some(crlf(EXPECTED)), "CRLF");
    let many = edit(MANY, &[("c.on(id)", "c.off(id)")]);
    let body = edit(MANY, &[BODY]);
    let lost = edit(BIND, &[("bad(err)", "worse(v)")]);
    let bind_body = edit(BIND, &[BODY]);
    for texts in [
        [BASE, OURS, THEIRS],
        [MANY, &many, &body],
        [BIND, &lost, &bind_body],
    ] {
        let most = texts.iter().map(|t| t.lines().count()).max().unwrap_or(0);
        for cut in 1..=most {
            let head = |s: &str| s.split_inclusive('\n').take(cut).collect::<String>();
            // Every version cut, and each one alone.
            for only in [None, Some(0), Some(1), Some(2)] {
                for tail in ["", "(", "}}\n", "if a &&\n"] {
                    let mut v = texts.map(str::to_owned);
                    for (i, text) in v.iter_mut().enumerate() {
                        if only.is_none_or(|o| o == i) {
                            *text = head(text) + tail;
                        }
                    }
                    let [b, x, y] = &v;
                    let (one, two) = (merge("a.go", b, x, y), merge("a.go", b, y, x));
                    assert_eq!(one.is_some(), two.is_some(), "cut at {cut}, {only:?}: {b}");
                }
            }
        }
    }
}
