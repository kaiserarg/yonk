//! One side rewrites the condition of an `if`, the other edits its body
//! (bead yonk-ccmsd.7).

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

// `keep()` parts the body edit from the block's end, so that a change to the
// `else` doesn't touch it and only the `else` check can refuse.
const GO: &str = "package q

func f(p *T, id string) {
\tif p.x {
\t\ta()
\t\tkeep()
\t}
\tdone(id)
}
";
const GO_ELSE: &str = "package q

func f(p *T, id string) {
\tif p.x {
\t\ta()
\t\tkeep()
\t} else {
\t\tz()
\t}
\tdone(id)
}
";
const GO_BIND: &str = "package q

func f(id string) error {
\tif v, err := get(id); err != nil {
\t\ta()
\t\tkeep()
\t}
\treturn done(id)
}
";
const TS: &str = "export function f(p: T): void {
  if (p.x) {
    a();
    keep();
  }
  done();
}
";
const TS_ELSE: &str = "export function f(p: T): void {
  if (p.x) {
    a();
    keep();
  } else {
    z();
  }
  done();
}
";
const PY: &str = "def f(p):
    if p.x:
        a()
        keep()
    done()
";
const PY_ELSE: &str = "def f(p):
    if p.x:
        a()
        keep()
    else:
        z()
    done()
";
const PY_BIND: &str = "def f(p):
    if (v := p.get(k)) and (w := p.get(j)):
        a()
        keep()
    done()
";
const SIG: &str = "package q

func (c *manager) TrySync(id string) (string, error) {
\tif c.disabled(id) {
\t\treturn noPoller, nil
\t}
\treturn c.match(id)
}
";
const COND: (&str, &str) = ("p.x", "p.y");
const BODY: (&str, &str) = ("a()", "a(1)");
const RESULTS: (&str, &str) = ("(string, error)", "(string, bool, error)");
const RETURN: (&str, &str) = ("noPoller, nil", "noPoller, false, nil");
const TRIP: (&str, &str) = ("c.disabled(id)", "c.failpoints.Trip(skipSync, id)");

#[test]
fn merges_a_condition_and_its_body() {
    let nested = TS.replace("  if (p.x)", "  b();\n  if (p.x)");
    check(
        &[
            ("go", "a.go", GO, &[COND], &[BODY]),
            ("go, else kept", "a.go", GO_ELSE, &[COND], &[BODY]),
            ("ts", "a.ts", TS, &[COND], &[BODY]),
            ("ts, statement above", "a.ts", &nested, &[COND], &[BODY]),
            ("ts, else kept", "a.ts", TS_ELSE, &[COND], &[BODY]),
            (
                "js",
                "a.js",
                "function f(p) {\n  if (p.x) {\n    a();\n  }\n}\n",
                &[COND],
                &[BODY],
            ),
            ("python", "a.py", PY, &[COND], &[BODY]),
            ("python, else kept", "a.py", PY_ELSE, &[COND], &[BODY]),
            (
                "result list and return",
                "a.go",
                SIG,
                &[RESULTS, RETURN],
                &[TRIP],
            ),
        ],
        true,
    );
}

#[test]
fn a_binding_the_body_uses_conflicts() {
    let call = [("v, err := get(id); err != nil", "check(id)")];
    let kept = [("v, err := get(id); err", "err := check(id); err")];
    let plain = [("(v := p.get(k)) and (w := p.get(j))", "p.ok")];
    // The body used the name before, too.
    let go_uses = GO_BIND
        .replace("err != nil", "bad(err)")
        .replace("a()", "a(err)");
    let py_uses = PY_BIND.replace("a()", "a(w)");
    let go_lost = [("v, err := get(id); bad(err)", "check(id)")];
    let err = [("a(err)", "a(err, 1)")];
    let w = [("a(w)", "a(w, 1)")];
    let go_not = go_uses.replace("a(err)", "a()");
    // The same lost bindings are fine when the edited line uses neither.
    check(
        &[
            ("go", "a.go", &go_not, &go_lost, &[BODY]),
            ("walrus", "a.py", PY_BIND, &plain, &[BODY]),
        ],
        true,
    );
    check(
        &[
            ("go err, as before", "a.go", &go_uses, &go_lost, &err),
            ("walrus, as before", "a.py", &py_uses, &plain, &w),
        ],
        false,
    );
    check(
        &[
            ("go err", "a.go", GO_BIND, &call, &[("a()", "a(err)")]),
            ("go v", "a.go", GO_BIND, &call, &[("a()", "a(v)")]),
            ("go rebound", "a.go", GO_BIND, &kept, &[("a()", "a(err)")]),
            ("walrus", "a.py", PY_BIND, &plain, &[("a()", "a(v)")]),
            ("second walrus", "a.py", PY_BIND, &plain, &[("a()", "a(w)")]),
            ("f-string", "a.py", PY_BIND, &plain, &[("a()", "a(f'{w}')")]),
        ],
        false,
    );
}

/// The body's other edits, away from the header, count too.
#[test]
fn a_later_edit_that_needs_the_condition_conflicts() {
    let py = "def f(p):
    w = None
    log(w)
    if (v := p.get(k)) and (w := p.get(j)):
        a()
        keep()
        last()
    done()
";
    let ts = "export function f(p: T): void {
  let v, w;
  log(v, w);
  if ((v = p.get(k)) && (w = p.get(j))) {
    a();
    keep();
    last();
  }
  done();
}
";
    let ts_guard = "export function f(p: T, r: R | null): void {
  log(r);
  if (p.ok && r != null) {
    a();
    keep();
    last();
  }
  done();
}
";
    let go_guard = "package q

func f(p *T, r *R) {
\tlog(r)
\tif p.ok && r != nil {
\t\ta()
\t\tkeep()
\t\tlast()
\t}
\tdone()
}
";
    let go_early = "package q

func f(p *T, r *R) {
\tlog(r)
\tif p.bad || r == nil {
\t\ta()
\t\treturn
\t}
\tdone()
}
";
    let py_plain = [("(v := p.get(k)) and (w := p.get(j))", "p.ok")];
    let ts_plain = [("(v = p.get(k)) && (w = p.get(j))", "p.ok")];
    let last_w = [BODY, ("last()", "last(w)")];
    let last_r = [BODY, ("last()", "last(r.z)")];
    check(
        &[
            ("second walrus", "a.py", py, &py_plain, &last_w),
            ("second assignment", "a.ts", ts, &ts_plain, &last_w),
            ("guard", "a.ts", ts_guard, &[(" && r != null", "")], &last_r),
            ("guard", "a.go", go_guard, &[(" && r != nil", "")], &last_r),
            (
                "weaker guard on the same names",
                "a.go",
                go_guard,
                &[("p.ok && r != nil", "p.ok && r != p.r")],
                &last_r,
            ),
            (
                "guard that returns early",
                "a.go",
                go_early,
                &[(" || r == nil", "")],
                &[BODY, ("done()", "done(r.z)")],
            ),
        ],
        false,
    );
    // The same shapes merge when the later edit needs nothing.
    let last = [BODY, ("last()", "last(1)")];
    check(
        &[
            ("python", "a.py", py, &py_plain, &last),
            ("ts", "a.ts", ts_guard, &[(" && r != null", "")], &last),
            ("go", "a.go", go_guard, &[(" && r != nil", "")], &last),
        ],
        true,
    );
}

/// The old condition may guard what the new one doesn't, so the other side
/// may not read a tested value, or a part of it, even where it did before.
#[test]
fn a_value_the_condition_tests_conflicts() {
    let go = "package q

func f(p *T, r *R) {
\tif p.ok && r != nil {
\t\tlog(r)
\t\tkeep()
\t}
\tdone()
}
";
    let ts = "export function f(p: T, r: R | null): void {
  if (p.ok && r != null) {
    log(r);
    keep();
  }
  done();
}
";
    let py = "def f(p, r):
    if p.ok and r is not None:
        log(r)
        keep()
    done()
";
    let chain = ts.replace("    keep();\n", "    keep();\n    log(\n      r\n    );\n");
    let template = ts.replace("log(r)", "log(`${r}`)");
    let list = GO.replace("a()", "a(p.list)");
    let list_go = list.replace("p.x", "len(p.list) > p.x");
    let go_weak = [("r != nil", "r != p.r")];
    let ts_weak = [("r != null", "r != p.r")];
    let py_weak = [("r is not None", "r is not p.r")];
    check(
        &[
            ("member", "a.go", go, &go_weak, &[("log(r)", "log(r.z)")]),
            ("member", "a.ts", ts, &ts_weak, &[("log(r)", "log(r.z)")]),
            ("member", "a.py", py, &py_weak, &[("log(r)", "log(r.z)")]),
            ("index", "a.go", go, &go_weak, &[("log(r)", "log(r[0])")]),
            ("optional", "a.ts", ts, &ts_weak, &[("log(r)", "log(r?.z)")]),
            ("non-null", "a.ts", ts, &ts_weak, &[("log(r)", "log(r!.z)")]),
            ("spread", "a.ts", ts, &ts_weak, &[("log(r)", "log(...r)")]),
            (
                "template string",
                "a.ts",
                &template,
                &ts_weak,
                &[("${r}", "${r.z}")],
            ),
            (
                "member on its own line",
                "a.ts",
                &chain,
                &ts_weak,
                &[("log(r)", "log(1)"), ("      r\n", "      r\n        .z\n")],
            ),
            (
                "tested member",
                "a.go",
                &list_go,
                &[("> p.x", "> p.y")],
                &[("a(p.list)", "a(p.list, 1)")],
            ),
            (
                "new path of a tested owner",
                "a.go",
                &list,
                &[COND],
                &[("a(p.list)", "a(p.list.z)")],
            ),
        ],
        false,
    );
    let off = "package q

func f(c *T, id string) {
\tif c.off(id) {
\t\tc.log.Info(1)
\t\tkeep()
\t}
}
";
    let off_ts = "function f(c, ab) {
  if (c.off(ab.x)) {
    c.log.info(1);
    keep();
  }
}
";
    check(
        &[
            (
                "another member, as before",
                "a.go",
                off,
                &[("c.off", "c.idle")],
                &[("Info(1)", "Info(2)")],
            ),
            (
                "another member, as before",
                "a.js",
                off_ts,
                &[("c.off", "c.idle")],
                &[("info(1)", "info(2)")],
            ),
        ],
        true,
    );
    check(
        &[(
            "a name the line didn't read",
            "a.js",
            off_ts,
            &[("c.off", "c.idle")],
            &[("info(1)", "info(a)")],
        )],
        false,
    );
}

/// Both sides would change what reaches the code below the `if`.
#[test]
fn a_changed_exit_conflicts() {
    let go = GO.replace("keep()", "return");
    let ts = TS.replace("a()", "return");
    let py = PY.replace("a()", "return");
    let raise = PY.replace("a()", "raise E(1)");
    let go_first = GO.replace("\t\ta()\n\t\tkeep()", "\t\treturn");
    let note = [("return", "note()")];
    check(
        &[
            ("dropped", "a.go", &go_first, &[COND], &note),
            (
                "dropped, further down",
                "a.go",
                &go,
                &[COND],
                &[BODY, note[0]],
            ),
            ("dropped", "a.ts", &ts, &[COND], &note),
            ("dropped", "a.py", &py, &[COND], &note),
            ("added", "a.go", GO, &[COND], &[("a()", "return")]),
            ("added", "a.ts", TS, &[COND], &[("a()", "throw e")]),
            (
                "another",
                "a.py",
                &raise,
                &[COND],
                &[("raise E(1)", "return")],
            ),
        ],
        false,
    );
    check(
        &[
            ("kept", "a.py", &raise, &[COND], &[("E(1)", "E(2)")]),
            ("kept", "a.ts", &ts, &[COND], &[("return", "return 1")]),
        ],
        true,
    );
}

/// The same exit words, but under other conditions, in another function or
/// with another target.
#[test]
fn an_exit_that_runs_in_other_cases_conflicts() {
    let go = GO.replace("\t\ta()\n\t\tkeep()", "\t\treturn");
    let go_if = GO.replace("\t\ta()\n\t\tkeep()", "\t\tif v() {\n\t\t\treturn\n\t\t}");
    let go_later = GO.replace("\t\ta()\n\t\tkeep()", "\t\ta()\n\t\tkeep()\n\t\treturn");
    let go_else = go_if.replace(
        "\t\t\treturn\n\t\t}",
        "\t\t\tb()\n\t\t} else {\n\t\t\treturn\n\t\t}",
    );
    let go_case = GO.replace(
        "\t\ta()\n\t\tkeep()",
        "\t\ta()\n\t\tswitch k {\n\t\tcase 1:\n\t\t\treturn\n\t\t}",
    );
    let go_loop = "package q

func f(p *T) {
outer:
\tfor {
\t\tfor {
\t\t\tif p.x {
\t\t\t\tbreak
\t\t\t}
\t\t}
\t}
}
";
    let fatal = go.replace("return", "log.Fatal(1)");
    let fatal_t = go.replace("return", "t.Fatal(1)");
    let ts = TS.replace("    a();\n    keep();", "    return;");
    let ts_if = ts.replace("    return;", "    if (v()) {\n      return;\n    }");
    let ts_line = ts.replace("return;", "if (v()) return;");
    let ts_later = TS.replace("keep();\n", "keep();\n    return;\n");
    let py = PY.replace("        a()\n        keep()", "        return");
    let py_if = py.replace("return", "if v():\n            return");
    let py_exit = py.replace("return", "exit(1)");
    let wrap_go = [("\t\treturn", "\t\tif v() {\n\t\t\treturn\n\t\t}")];
    let unwrap_go = [("if v() {\n\t\t\treturn\n\t\t}", "return")];
    let wrap_ts = [("return;", "if (v()) {\n      return;\n    }")];
    let unwrap_ts = [("if (v()) {\n      return;\n    }", "return;")];
    let wrap_py = [("return", "if v():\n            return")];
    let unwrap_py = [("if v():\n            return", "return")];
    check(
        &[
            ("conditional", "a.go", &go, &[COND], &wrap_go),
            ("conditional", "a.ts", &ts, &[COND], &wrap_ts),
            ("conditional", "a.py", &py, &[COND], &wrap_py),
            ("unconditional", "a.go", &go_if, &[COND], &unwrap_go),
            ("unconditional", "a.ts", &ts_if, &[COND], &unwrap_ts),
            ("unconditional", "a.py", &py_if, &[COND], &unwrap_py),
            (
                "conditional, further down",
                "a.go",
                &go_later,
                &[COND],
                &[BODY, wrap_go[0]],
            ),
            (
                "conditional, on one line",
                "a.ts",
                &ts,
                &[COND],
                &[("return;", "if (v()) return;")],
            ),
            (
                "unconditional, from one line",
                "a.ts",
                &ts_line,
                &[COND],
                &[("if (v()) return;", "return;")],
            ),
            (
                "a bare if above an exit nobody edits",
                "a.ts",
                &ts_later,
                &[COND],
                &[BODY, ("    return;", "    if (v())\n    return;")],
            ),
            (
                "conditional expression",
                "a.py",
                &py_exit,
                &[COND],
                &[("exit(1)", "exit(1) if v() else None")],
            ),
            (
                "another condition",
                "a.go",
                &go_if,
                &[COND],
                &[("v()", "w()")],
            ),
            (
                "another condition",
                "a.py",
                &py_if,
                &[COND],
                &[("v()", "w()")],
            ),
            (
                "another condition of its else",
                "a.go",
                &go_else,
                &[COND],
                &[("v()", "w()")],
            ),
            (
                "another case",
                "a.go",
                &go_case,
                &[COND],
                &[BODY, ("case 1", "case 2")],
            ),
            (
                "in a callback",
                "a.go",
                &go,
                &[COND],
                &[("\t\treturn", "\t\tlater(func() {\n\t\t\treturn\n\t\t})")],
            ),
            (
                "in a callback",
                "a.ts",
                &ts,
                &[COND],
                &[("return;", "later(() => { return; });")],
            ),
            (
                "in a callback, on its own line",
                "a.ts",
                &ts,
                &[COND],
                &[("return;", "later(() => {\n      return;\n    });")],
            ),
            (
                "in a nested function",
                "a.py",
                &py,
                &[COND],
                &[("return", "def g():\n            return")],
            ),
            (
                "another label",
                "a.go",
                go_loop,
                &[COND],
                &[("break", "break outer")],
            ),
            ("Fatal", "a.go", &fatal, &[COND], &[("Fatal", "Print")]),
            ("Fatal", "a.go", &fatal_t, &[COND], &[("Fatal", "Error")]),
        ],
        false,
    );
    check(
        &[
            ("Fatal kept", "a.go", &fatal, &[COND], &[("(1)", "(2)")]),
            (
                "an edit above a kept exit",
                "a.go",
                &go_later,
                &[COND],
                &[BODY],
            ),
            (
                "an edit above a kept exit",
                "a.ts",
                &ts_later,
                &[COND],
                &[BODY],
            ),
        ],
        true,
    );
}

/// A test of `err` guards the `v` it came with.
#[test]
fn a_value_bound_with_a_tested_one_conflicts() {
    let early = "package q

func f(id string) error {
\tv, err := get(id)
\tif err != nil {
\t\ta()
\t\treturn errX
\t}
\tdone()
\treturn nil
}
";
    let ok = "package q

func f(p *T, id string) {
\tv, err := get(id)
\tif p.ok && err == nil {
\t\ta()
\t\tkeep()
\t}
\tlast(v, err)
}
";
    let flag = ok.replace("v, err := get(id)", "v := get(id)\n\terr := v != nil");
    let ts = "export function f(p: T): void {
  const { v, err } = get(p);
  if (p.ok && !err) {
    a();
    keep();
  }
  last(v, err);
}
";
    let ts_lines = ts.replace("{ v, err }", "{\n    v = 1,\n    err,\n  }");
    let ts_list = ts.replace("{ v, err }", "[v, err]: Pair<A, B>");
    let ts_callback = ts.replace(
        "  const { v, err } = get(p);\n  if",
        "  get(p, (err, v) => log(v, err));\n  if",
    );
    let py = "def f(p):
    v, err = get(p)
    if p.ok and err is None:
        a()
        keep()
    last(v, err)
";
    let py_loop = "def f(p, xs):
    for v, err in xs:
        if p.ok and err is None:
            a()
            keep()
";
    let use_v = [("a()", "a(v.z)")];
    let go_weak = [(" && err == nil", "")];
    let ts_weak = [("!err", "!missing(err)")];
    let ts_drop = [(" && !err", "")];
    let py_weak = [("err is None", "err != p.e")];
    check(
        &[
            (
                "weaker early return",
                "a.go",
                early,
                &[("err != nil", "err != nil && !missing(err)")],
                &[BODY, ("done()", "done(v.z)")],
            ),
            ("dropped", "a.go", ok, &go_weak, &use_v),
            ("a flag", "a.go", &flag, &go_weak, &use_v),
            ("object", "a.ts", ts, &ts_weak, &use_v),
            ("object", "a.ts", ts, &ts_drop, &use_v),
            (
                "object on several lines",
                "a.ts",
                &ts_lines,
                &ts_weak,
                &use_v,
            ),
            ("list", "a.ts", &ts_list, &ts_weak, &use_v),
            ("callback", "a.ts", &ts_callback, &ts_weak, &use_v),
            ("tuple", "a.py", py, &py_weak, &use_v),
            ("loop", "a.py", py_loop, &py_weak, &use_v),
        ],
        false,
    );
    check(
        &[
            ("not used", "a.go", ok, &go_weak, &[BODY]),
            ("not used", "a.ts", ts, &ts_drop, &[BODY]),
            ("not used", "a.py", py, &[(" and err is None", "")], &[BODY]),
        ],
        true,
    );
    // The new test of `err` may be the old one turned round.
    check(
        &[
            ("another test", "a.ts", ts, &ts_weak, &[BODY]),
            ("another test", "a.py", py, &py_weak, &[BODY]),
        ],
        false,
    );
    // Nothing tells this from a guarded value.
    check(
        &[(
            "a value of its own",
            "a.go",
            &ok.replace("\tif", "\tw := id\n\tif"),
            &go_weak,
            &[("a()", "a(w)")],
        )],
        false,
    );
}

/// Go: each side drops one of the two uses of a variable, which is then
/// declared and not used.
#[test]
fn a_name_left_unused_conflicts() {
    let bound = "package q

func f(m map[string]int, k string) {
\tif x, ok := m[k]; ok && pos(x) {
\t\tlog(x)
\t\tkeep()
\t}
}
";
    let local = "package q

func f(p *T) {
\ty := get()
\tif p.ok && y.ok {
\t\tlog(y)
\t\tkeep()
\t}
}
";
    // The new `y` of the header hides the outer one, which nothing reads.
    let shadow = "package q

func f(p *T) {
\ty := get()
\tif p.ok && y.ok {
\t\ta()
\t\tkeep()
\t}
\tlast(y)
}
";
    let apart = "package q

func f(p *T) {
\tz := get()
\tif p.x {
\t\ta(z)
\t\tkeep()
\t}
\tlast(z)
}
";
    let last = ("last(z)", "last()");
    let note = [("log(x)", "note()")];
    let later = bound.replace("\t\tlog(x)\n\t\tkeep()", "\t\ta()\n\t\tkeep()\n\t\tlog(x)");
    check(
        &[
            (
                "bound",
                "a.go",
                bound,
                &[("ok && pos(x)", "has(ok)")],
                &note,
            ),
            (
                "only a field has the name",
                "a.go",
                bound,
                &[("ok && pos(x)", "ok && k.x")],
                &note,
            ),
            (
                "used further down",
                "a.go",
                &later,
                &[("ok && pos(x)", "has(ok)")],
                &[BODY, note[0]],
            ),
            (
                "a local",
                "a.go",
                local,
                &[("p.ok && y.ok", "p.ok")],
                &[("log(y)", "note()")],
            ),
            (
                "a shadowed local",
                "a.go",
                shadow,
                &[("p.ok && y.ok", "y := p.z(); y.ok")],
                &[BODY, ("last(y)", "last()")],
            ),
            (
                "uses far apart",
                "a.go",
                apart,
                &[COND, last],
                &[("a(z)", "a(1)")],
            ),
        ],
        false,
    );
    // One use is left, but the edit drops a name.
    check(
        &[
            ("one use left", "a.go", apart, &[COND], &[("a(z)", "a(1)")]),
            (
                "still read by the condition",
                "a.go",
                bound,
                &[("ok && pos(x)", "ok && neg(x)")],
                &note,
            ),
        ],
        false,
    );
}

/// Only literals may change in the body: no new, dropped or reordered name,
/// operator, index or line.
#[test]
fn only_a_change_of_literals_merges() {
    let len = GO.replace("\tif p.x", "\tn := len(xs)\n\tif n > 0");
    let flag = GO
        .replace("\tif p.x", "\tok := valid(r)\n\tif ok")
        .replace("a()", "log(r)");
    let index = GO.replace("a()", "a(xs[0])");
    let assign = GO.replace("a()", "x = 1");
    let log = GO.replace("a()", "log(r, s)");
    let one = GO.replace("a()", "a(1)");
    let text = |s: &str| s.replace("a()", "a(\"x\")");
    let (go_text, ts_text, py_text) = (text(GO), text(TS), text(PY));
    let fstring = PY.replace("a()", "a(f'{q} 1')");
    let more = GO.replace("p.x", "p.n > 1");
    let less = GO.replace("p.x", "p.n < 1");
    let minus = GO.replace("p.x", "p.n - p.m > 0");
    let weak = [("n > 0", "n > p.z")];
    let string = [("\"x\"", "\"y\"")];
    check(
        &[
            (
                "an index the length guards",
                "a.go",
                &len,
                &weak,
                &[("a()", "a(xs[0])")],
            ),
            (
                "a member a flag guards",
                "a.go",
                &flag,
                &[("if ok", "if ok || p.x")],
                &[("log(r)", "log(r.z)")],
            ),
            (
                "another index",
                "a.go",
                &index,
                &[COND],
                &[("xs[0]", "xs[1]")],
            ),
            (
                "an assigned value",
                "a.go",
                &assign,
                &[COND],
                &[("x = 1", "x = 2")],
            ),
            (
                "an operator",
                "a.go",
                &log,
                &[COND],
                &[("(r, s)", "(r + 1, s)")],
            ),
            (
                "names in another order",
                "a.go",
                &log,
                &[COND],
                &[("(r, s)", "(s, r)")],
            ),
            (
                "an f-string",
                "a.py",
                &fstring,
                &[COND],
                &[("{q} 1", "{q} 2")],
            ),
            (
                "an inserted line",
                "a.go",
                GO,
                &[COND],
                &[("a()", "a(1)\n\t\tb()")],
            ),
            (
                "an inserted line further down",
                "a.go",
                GO,
                &[COND],
                &[BODY, ("keep()\n", "keep()\n\t\tb()\n")],
            ),
            ("another limit", "a.go", &more, &[("> 1", "> 2")], &[BODY]),
            (
                "compared the other way with another number",
                "a.go",
                &less,
                &[("p.n < 1", "p.n > 0")],
                &[BODY],
            ),
            (
                "operands swapped with another number",
                "a.go",
                &minus,
                &[("p.n - p.m > 0", "p.m - p.n > 1")],
                &[BODY],
            ),
        ],
        false,
    );
    check(
        &[
            ("a string", "a.go", &go_text, &[COND], &string),
            ("a string", "a.ts", &ts_text, &[COND], &string),
            ("a string", "a.py", &py_text, &[COND], &string),
            ("a number", "a.go", &one, &[COND], &[("a(1)", "a(2)")]),
            (
                "names kept",
                "a.go",
                &log,
                &[COND],
                &[("(r, s)", "(r, 1, s)")],
            ),
            (
                "a line further down",
                "a.go",
                GO,
                &[COND],
                &[BODY, ("done(id)", "done(id, 1)")],
            ),
        ],
        true,
    );
}

/// `m.has(k)` may guard `m.get("a")`.
#[test]
fn another_member_of_a_tested_owner_conflicts() {
    let go = GO
        .replace("p.x", "m.has(k)")
        .replace("a()", "use(m.get(\"a\"))");
    let ts = TS
        .replace("p.x", "m.has(k)")
        .replace("a()", "use(m.get(\"a\"))");
    let cond = [("m.has(k)", "m.has(j)")];
    let body = [("\"a\"", "\"b\"")];
    check(
        &[
            ("go", "a.go", &go, &cond, &body),
            ("ts", "a.ts", &ts, &cond, &body),
        ],
        false,
    );
}

/// A literal of the body may be the one the condition tests.
#[test]
fn literals_the_condition_shares_conflict() {
    let kind = GO
        .replace("p.x", "is(k, \"a\")")
        .replace("a()", "emit(\"a\")");
    let [kind_ts, kind_py] =
        [TS, PY].map(|s| s.replace("p.x", "k == \"a\"").replace("a()", "emit(\"a\")"));
    let same = GO
        .replace("p.x", "p.x && is(k, \"a\")")
        .replace("a()", "emit(\"a\")");
    let single = TS
        .replace("p.x", "p.x && k == 'a'")
        .replace("a()", "emit(\"b\")");
    let limit = GO.replace("p.x", "n > lim").replace("a()", "s.at(1)");
    let plain = GO.replace("a()", "s.at(1)");
    let at = [("s.at(1)", "s.at(2)")];
    let emit = [("emit(\"a\")", "emit(\"c\")")];
    check(
        &[
            (
                "both change",
                "a.go",
                &kind,
                &[("is(k, \"a\")", "is(k, \"b\")")],
                &emit,
            ),
            (
                "both change",
                "a.ts",
                &kind_ts,
                &[("k == \"a\"", "k == \"b\"")],
                &emit,
            ),
            (
                "both change",
                "a.py",
                &kind_py,
                &[("k == \"a\"", "k == \"b\"")],
                &emit,
            ),
            (
                "both change, no literal in common",
                "a.ts",
                &kind_ts.replace("emit(\"a\")", "emit(\"x\")"),
                &[("k == \"a\"", "k == \"b\"")],
                &[("emit(\"x\")", "emit(\"c\")")],
            ),
            ("dropped from the body", "a.go", &same, &[COND], &emit),
            (
                "added to the body, in other quotes",
                "a.ts",
                &single,
                &[COND],
                &[("emit(\"b\")", "emit(\"a\")")],
            ),
            ("a bound", "a.go", &limit, &[("n > lim", "n > low")], &at),
        ],
        false,
    );
    check(
        &[
            ("no bound", "a.go", &plain, &[COND], &at),
            (
                "a literal the condition doesn't hold",
                "a.go",
                &same.replace("emit(\"a\")", "emit(\"b\")"),
                &[COND],
                &[("emit(\"b\")", "emit(\"c\")")],
            ),
        ],
        true,
    );
}

/// Both sides may have fixed one bug: the test, and the result.
#[test]
fn a_flipped_result_conflicts() {
    let go = "package q

func f(p *T) bool {
\tif p.x {
\t\treturn false
\t}
\treturn p.z
}
";
    let ts = TS.replace("a();\n    keep()", "return false");
    let py = PY.replace("a()\n        keep()", "return False");
    let zero = GO.replace("a()", "a(0)");
    let flip = [("return false", "return true")];
    check(
        &[
            ("go", "a.go", go, &[COND], &flip),
            ("ts", "a.ts", &ts, &[COND], &flip),
            (
                "python",
                "a.py",
                &py,
                &[COND],
                &[("return False", "return True")],
            ),
            ("0 and 1", "a.go", &zero, &[COND], &[("a(0)", "a(1)")]),
        ],
        false,
    );
}

/// A term of the condition is negated, next to a new one.
#[test]
fn a_flipped_term_conflicts() {
    let null = TS.replace("p.x", "p.x != null");
    let less = GO.replace("p.x", "n < p.x");
    let none = PY.replace("p.x", "p.x is not None");
    let bang = TS.replace("p.x", "p!.x");
    let no_value = TS.replace("a()", "a(null)");
    let to = |t: &'static str| [("p.x", t)];
    check(
        &[
            ("go", "a.go", GO, &to("!p.x && p.y"), &[BODY]),
            ("go or", "a.go", GO, &to("p.y || !p.x"), &[BODY]),
            ("ts", "a.ts", TS, &to("!p.x && p.y"), &[BODY]),
            ("python", "a.py", PY, &to("not p.x and p.y"), &[BODY]),
            ("null", "a.ts", TS, &to("p.x == null && p.y"), &[BODY]),
            ("false", "a.ts", TS, &to("p.x === false && p.y"), &[BODY]),
            ("empty", "a.ts", TS, &to("p.x === '' && p.y"), &[BODY]),
            (
                "empty, with no string or number in the body",
                "a.ts",
                &no_value,
                &to("p.x === '' && p.y"),
                &[("a(null)", "a()")],
            ),
            (
                "not null",
                "a.ts",
                &null,
                &[("p.x != null", "!p.x && p.y")],
                &[BODY],
            ),
            (
                "is not None",
                "a.py",
                &none,
                &[("p.x is not None", "p.x is None and p.y")],
                &[BODY],
            ),
            (
                "direction",
                "a.go",
                &less,
                &[("n < p.x", "n > p.x && p.y")],
                &[BODY],
            ),
            ("group", "a.go", GO, &to("!(p.x && p.y)"), &[BODY]),
            ("group", "a.py", PY, &to("not (p.x and p.y)"), &[BODY]),
            (
                "non-null assertion",
                "a.ts",
                &bang,
                &[("p!.x", "!p!.x && p.y")],
                &[BODY],
            ),
        ],
        false,
    );
    check(
        &[
            ("go", "a.go", GO, &to("p.x && p.y"), &[BODY]),
            ("ts", "a.ts", TS, &to("p.x && p.y"), &[BODY]),
            ("python", "a.py", PY, &to("p.x and p.y"), &[BODY]),
            (
                "truthy and not null",
                "a.ts",
                &null,
                &[("p.x != null", "p.x && p.y")],
                &[BODY],
            ),
            (
                "non-null assertion",
                "a.ts",
                &bang,
                &[("p!.x", "p.x && p.y")],
                &[BODY],
            ),
        ],
        true,
    );
}

/// The same, in ways no list of false values holds: a term that reads a
/// tested value must be there as it was.
#[test]
fn a_term_turned_round_in_any_form_conflicts() {
    let to = |t: &'static str| [("p.x", t)];
    let py: &[&str] = &[
        "p.x == [] and p.y",
        "p.x == () and p.y",
        "p.x == {} and p.y",
        "p.x in (None, False) and p.y",
        "len(p.x) == 0 and p.y",
        "p.y and (p.z or (p.x) == [])",
        "False if p.x else p.y",
        "p.x is None and p.y",
        "none(p.x) and p.y",
        "bool(p.x) is False and p.y",
        "f'{p.x}' == 'None' and p.y",
    ];
    let ts: &[&str] = &[
        "typeof p.x === 'undefined' && p.y",
        "p.x === null && p.y",
        "p.x ? false : p.y",
        "p.x ?.5 : p.y",
        "(p.x) === (false) && p.y",
        "((p.x) === false) && p.y",
        "p.x.length === 0 && p.y",
        "p?.x === void 0 && p.y",
        "p.y && none(q && p.x && p.z)",
        "p.y && (p.x, false)",
        "p.y ?? p.x",
        "`${p.x}` === 'false' && p.y",
        "p[\"x\"] === null && p.y",
    ];
    let go: &[&str] = &[
        "p.x == (nil) && p.y",
        "p.y && (p.x) == (false)",
        "bad := !p.x; bad && p.y",
        "p.y && is(p.x, false)",
    ];
    // An edit with no string or number, and one with a string.
    let message = [("a(\"missing\")", "a(\"present\")")];
    for (path, base, forms) in [("a.py", PY, py), ("a.ts", TS, ts), ("a.go", GO, go)] {
        let none = if path == "a.py" { "None" } else { "null" };
        let none = if path == "a.go" { "nil" } else { none };
        let call = format!("a({none})");
        let text = base.replace("a()", "a(\"missing\")");
        let null = base.replace("a()", &call);
        for form in forms {
            check(
                &[
                    (form, path, &text, &to(form), &message),
                    (form, path, &null, &to(form), &[(&call, "a()")]),
                ],
                false,
            );
        }
    }
    let calls = GO.replace("p.x", "is(p.x, true)");
    let init = GO.replace("p.x", "bad := lacks(id); !bad");
    let found = GO.replace("p.x", "err := get(id); err != nil");
    let slf = PY.replace("p.x", "self and p.x");
    let on = TS.replace("p.x", "p.x && true");
    check(
        &[
            (
                "a literal argument",
                "a.go",
                &calls,
                &[("is(p.x, true)", "eq(p.x, false) && p.y")],
                &[BODY],
            ),
            (
                "a negated result",
                "a.go",
                &init,
                &[("bad := lacks(id); !bad", "lost(id) && p.y")],
                &[BODY],
            ),
            (
                "another call, the same test of its result",
                "a.go",
                &found,
                &[("get(id)", "load(id)")],
                &[BODY],
            ),
            (
                "a failure, then a success",
                "a.go",
                &found,
                &[("err := get(id); err != nil", "has(id) && p.y")],
                &[BODY],
            ),
            (
                "a receiver",
                "a.py",
                &slf,
                &[("self and", "self is None and")],
                &[BODY],
            ),
            ("a constant", "a.ts", &on, &[("true", "false")], &[BODY]),
        ],
        false,
    );
    let twice = TS.replace("p.x", "p.x != null && p.x.z");
    let grouped = TS.replace("p.x", "(p.x || p.z)");
    check(
        &[
            (
                "every term kept",
                "a.ts",
                &twice,
                &[("p.x.z", "p.x.z && p.y")],
                &[BODY],
            ),
            (
                "terms in a group",
                "a.ts",
                &grouped,
                &[("(p.x || p.z)", "(p.x || p.z) && p.y")],
                &[BODY],
            ),
            (
                "is not None",
                "a.py",
                PY,
                &to("p.x is not None and p.y"),
                &[BODY],
            ),
        ],
        true,
    );
}

/// A regex in the condition is a literal, too.
#[test]
fn a_regex_in_the_condition_conflicts() {
    let regex = TS
        .replace("p.x", "/\\.js$/.test(p.x)")
        .replace("a()", "emit(\"js\")");
    let ends = TS
        .replace("p.x", "p.x.endsWith(\".js\")")
        .replace("a()", "emit(\"js\")");
    let quoted = regex.replace("/\\.js$/", "/'js'/");
    let body = [("emit(\"js\")", "emit(\"ts\")")];
    let null = regex.replace("emit(\"js\")", "emit(null)");
    let ends_null = ends.replace("emit(\"js\")", "emit(null)");
    let drop = [("emit(null)", "emit()")];
    check(
        &[
            ("regex", "a.ts", &regex, &[(".js$", ".ts$")], &body),
            ("regex", "a.js", &regex, &[(".js$", ".ts$")], &body),
            ("regex, null", "a.ts", &null, &[(".js$", ".ts$")], &drop),
            ("quotes in it", "a.ts", &quoted, &[("'js'", "'ts'")], &body),
            (
                "added",
                "a.ts",
                &TS.replace("a()", "emit(\"js\")"),
                &[("p.x", "p.x && /ts/.test(p.y)")],
                &body,
            ),
            ("string", "a.ts", &ends, &[(".js", ".ts")], &body),
            ("string, null", "a.ts", &ends_null, &[(".js", ".ts")], &drop),
        ],
        false,
    );
}

#[test]
fn an_added_or_removed_else_conflicts() {
    let go = ("\t}\n\tdone", "\t} else {\n\t\tz()\n\t}\n\tdone");
    let go_drop = ("\t} else {\n\t\tz()\n\t}\n", "\t}\n");
    let ts = ("  }\n  done", "  } else {\n    z();\n  }\n  done");
    let ts_line = ("  }\n  done", "  }\n  else {\n    z();\n  }\n  done");
    let ts_drop = ("  } else {\n    z();\n  }\n", "  }\n");
    let py = ("    done", "    else:\n        z()\n    done");
    let elif = ("    done", "    elif p.q:\n        z()\n    done");
    let py_drop = ("    else:\n        z()\n", "");
    let mut cases: Vec<Case> = Vec::new();
    let sides: Vec<_> = [
        ("a.go", GO, go),
        ("a.go", GO_ELSE, go_drop),
        ("a.ts", TS, ts),
        ("a.ts", TS, ts_line),
        ("a.ts", TS_ELSE, ts_drop),
        ("a.py", PY, py),
        ("a.py", PY, elif),
        ("a.py", PY_ELSE, py_drop),
    ]
    .into_iter()
    .map(|(path, base, change)| (path, base, [COND, change], [BODY, change]))
    .collect();
    for (path, base, cond, body) in &sides {
        cases.push(("else on the condition's side", path, base, cond, &[BODY]));
        cases.push(("else on the body's side", path, base, &[COND], body));
    }
    // The condition's side may have swapped the branches.
    let keep = [COND, ("keep()", "z()")];
    let other = [COND, ("z()", "z(2)")];
    for (path, base) in [("a.go", GO_ELSE), ("a.ts", TS_ELSE), ("a.py", PY_ELSE)] {
        cases.push(("the block edited, too", path, base, &keep, &[BODY]));
        cases.push(("the else edited, too", path, base, &other, &[BODY]));
    }
    check(&cases, false);
}

#[test]
fn what_is_not_provable_conflicts() {
    let long = TS.replace("(p.x)", "(p.x &&\n    p.z)");
    let less = GO.replace("p.x", "p.n < 1");
    let both = TS.replace("p.x", "p.x && p.z");
    let null = TS.replace("p.x", "p.x === null");
    let loop_go = GO.replace("if p.x", "for p.x");
    let loop_ts = TS.replace("if (p.x)", "while (p.x)");
    let else_if =
        "function f(p) {\n  if (p.q) {\n    z();\n  }\n  else if (p.x) {\n    a();\n  }\n}\n";
    let two_ifs = GO.replace("if p.x", "if p.y { b() }; if p.x");
    let kind = GO_ELSE.replace("} else {", "} else if k == \"a\" {");
    let kind_py = PY_ELSE.replace("else:", "elif k == 'a':");
    let bare = TS.replace("if (p.x) {", "if (p.x) for (;;) {");
    check(
        &[
            (
                "new header on two lines",
                "a.ts",
                TS,
                &[("(p.x)", "(p.x &&\n    p.y)")],
                &[BODY],
            ),
            (
                "old header on two lines",
                "a.ts",
                &long,
                &[("p.z", "p.w")],
                &[BODY],
            ),
            ("negated", "a.go", GO, &[("p.x", "!p.x")], &[BODY]),
            (
                "negated, with a comment",
                "a.ts",
                TS,
                &[("(p.x) {", "(!p.x) { // no")],
                &[BODY],
            ),
            ("negated", "a.py", PY, &[("p.x", "not p.x")], &[BODY]),
            (
                "compared the other way",
                "a.go",
                &less,
                &[("<", ">=")],
                &[BODY],
            ),
            (
                "null and undefined",
                "a.ts",
                &null,
                &[("=== null", "!== undefined")],
                &[BODY],
            ),
            (
                "operands swapped",
                "a.go",
                &less,
                &[("p.n < 1", "1 < p.n")],
                &[BODY],
            ),
            (
                "negated in parentheses",
                "a.go",
                &less,
                &[("p.n < 1", "!(p.n < 1)")],
                &[BODY],
            ),
            (
                "negated by De Morgan",
                "a.ts",
                &both,
                &[("p.x && p.z", "!p.x || !p.z")],
                &[BODY],
            ),
            (
                "body starts to use a tested name",
                "a.ts",
                TS,
                &[COND],
                &[("a()", "a(p)")],
            ),
            (
                "body uses a name only one tests",
                "a.ts",
                TS,
                &[COND],
                &[("a()", "y()")],
            ),
            ("another if", "a.ts", TS, &[("p.x", "q")], &[BODY]),
            ("for", "a.go", &loop_go, &[COND], &[BODY]),
            ("while", "a.ts", &loop_ts, &[COND], &[BODY]),
            ("else if", "a.js", else_if, &[COND], &[BODY]),
            (
                "a block before the if",
                "a.go",
                &two_ifs,
                &[("p.x", "p.z")],
                &[BODY],
            ),
            (
                "a string in an else if",
                "a.go",
                &kind,
                &[COND],
                &[BODY, ("\"a\"", "\"b\"")],
            ),
            (
                "a string in an elif",
                "a.py",
                &kind_py,
                &[COND],
                &[BODY, ("'a'", "'b'")],
            ),
            ("a bare loop in the header", "a.ts", &bare, &[COND], &[BODY]),
            (
                "both rewrite the condition",
                "a.ts",
                TS,
                &[COND],
                &[("p.x", "p.z"), BODY],
            ),
            (
                "the body edit leaves the block",
                "a.py",
                PY,
                &[COND],
                &[("        a()", "        pass\n    a(1)")],
            ),
        ],
        false,
    );
}

#[test]
fn a_signature_the_other_side_depends_on_conflicts() {
    let looped = SIG.replace("if c.", "for c.");
    let param = ("(id string)", "(id string, n int)");
    let named = ("(string, error)", "(s string, ok bool, err error)");
    let early = (
        "\treturn c.match",
        "\tif c.off {\n\t\treturn \"\", nil\n\t}\n\treturn c.match",
    );
    let again = ("\treturn c.match", "\tc.TrySync(id)\n\treturn c.match");
    let uses = ("\treturn c.match", "\tlog(ok)\n\treturn c.match");
    let typed = SIG.replace("(string, error)", "(v int, err error)");
    let grouped = SIG.replace("(string, error)", "(v, w int)");
    let retype = ("v int", "v string");
    let regroup = ("w int", "w string");
    let positive = ("c.disabled(id)", "c.idle(v > 0)");
    check(
        &[
            (
                "a parameter too",
                "a.go",
                SIG,
                &[param, RESULTS, RETURN],
                &[TRIP],
            ),
            (
                "a new return",
                "a.go",
                SIG,
                &[RESULTS, RETURN],
                &[TRIP, early],
            ),
            (
                "a recursive call",
                "a.go",
                SIG,
                &[RESULTS, RETURN],
                &[TRIP, again],
            ),
            (
                "a named result",
                "a.go",
                SIG,
                &[named, RETURN],
                &[TRIP, uses],
            ),
            (
                "a named result of another type",
                "a.go",
                &typed,
                &[retype, RETURN],
                &[positive],
            ),
            (
                "a grouped result of another type",
                "a.go",
                &grouped,
                &[regroup, RETURN],
                &[positive],
            ),
            (
                "a loop, not an if",
                "a.go",
                &looped,
                &[RESULTS, RETURN],
                &[TRIP],
            ),
        ],
        false,
    );
}

/// Odd input gives the same status both ways, and never a panic.
#[test]
fn odd_input_does_not_panic() {
    let accents = |s: &str| {
        s.replace("p.x", "p.x && é.ñ(\"é\")")
            .replace("keep()", "é(\"\\é\")")
    };
    let (go, ts) = (accents(GO), accents(TS));
    let py = accents(PY)
        .replace("&&", "and")
        .replace("(\"\\é", "(f\"{é}\\é");
    // A quote in a comment that never closes.
    let quote = GO.replace("p.x {", "p.x { // don't");
    let quote_ts = TS.replace("(p.x) {", "(p.x) { // don't");
    for (path, base) in [
        ("a.go", GO),
        ("a.ts", TS),
        ("a.py", PY),
        ("a.ts", TS_ELSE),
        ("a.go", &go),
        ("a.ts", &ts),
        ("a.py", &py),
        ("a.go", &quote),
        ("a.ts", &quote_ts),
    ] {
        let (cond, body) = (edit(base, &[COND]), edit(base, &[BODY]));
        let crlf = |s: &str| s.replace('\n', "\r\n");
        let want = edit(&cond, &[BODY]);
        let got = merge(path, &crlf(base), &crlf(&cond), &crlf(&body));
        assert_eq!(got, Some(crlf(&want)), "{path}: CRLF");
        // Cut after every line, with and without its newline, and with a
        // bracket that never closes.
        for cut in 1..=base.lines().count() {
            let head = |s: &str| s.split_inclusive('\n').take(cut).collect::<String>();
            for shape in [
                |s: String| s,
                |s: String| s.trim_end().to_owned(),
                |s: String| s + "(",
                |s: String| s + "}}\n",
            ] {
                let [b, x, y] = [base, &cond, &body].map(|s| shape(head(s)));
                let (one, two) = (merge(path, &b, &x, &y), merge(path, &b, &y, &x));
                assert_eq!(one.is_some(), two.is_some(), "{path}, cut at {cut}: {b}");
            }
        }
    }
}
