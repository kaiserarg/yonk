//! Tests of the statement-level merge (bead yonk-he0h).

use super::*;
use crate::line::{merge_lines, Labels};
use proptest::prelude::*;

fn opts() -> line::MergeOptions {
    line::MergeOptions::default()
}

fn run(lang: Language, base: &str, ours: &str, theirs: &str) -> Option<String> {
    merge([base, ours, theirs], lang, &opts())
}

/// Each merged case must be one git's line merge conflicts on (so the
/// statement merge only ever adds clean merges), and must merge the same
/// with ours and theirs swapped.
fn assert_merges(lang: Language, base: &str, ours: &str, theirs: &str, want: &str, why: &str) {
    assert!(
        !merge_lines(base, ours, theirs, &Labels::default()).is_clean(),
        "{why}: git's line merge is clean, not an adjacency case"
    );
    assert_eq!(
        run(lang, base, ours, theirs).as_deref(),
        Some(want),
        "{why}"
    );
    assert_eq!(
        run(lang, base, theirs, ours).as_deref(),
        Some(want),
        "{why} (sides swapped)"
    );
}

fn assert_refuses(lang: Language, base: &str, ours: &str, theirs: &str, why: &str) {
    assert_eq!(run(lang, base, ours, theirs), None, "{why}");
    assert_eq!(run(lang, base, theirs, ours), None, "{why} (sides swapped)");
}

const TS_BASE: &str = "  constructor(options: Options = {}) {
    const { code, factory } = options;
    this.code = code || 400;
    this.factory =
      options.factory || this.createFactory();
    this.load();
  }
";

#[test]
fn merges_disjoint_adjacent_statements() {
    let ts = Language::TypeScript;
    let insert = TS_BASE.replace(
        "    this.factory =\n",
        "    this.format = options.format || 'list';\n    this.factory =\n",
    );
    let rewrite = TS_BASE.replace(
        "    this.factory =\n      options.factory || this.createFactory();\n",
        "    this.factory = factory || this.createFactory();\n",
    );
    let both = "  constructor(options: Options = {}) {
    const { code, factory } = options;
    this.code = code || 400;
    this.format = options.format || 'list';
    this.factory = factory || this.createFactory();
    this.load();
  }
";
    assert_merges(
        ts,
        TS_BASE,
        &insert,
        &rewrite,
        both,
        "insert before a rewrite",
    );

    // Two rewrites of neighbouring statements.
    let a = TS_BASE.replace("code || 400;", "code ?? 400;");
    let want = both
        .replace("    this.format = options.format || 'list';\n", "")
        .replace("code || 400;", "code ?? 400;");
    assert_merges(
        ts,
        TS_BASE,
        &a,
        &rewrite,
        &want,
        "two neighbouring rewrites",
    );

    // An insertion at the end of the block, after a rewritten last statement.
    let last = TS_BASE.replace("this.load();", "this.load(true);");
    let append = TS_BASE.replace(
        "    this.load();\n",
        "    this.load();\n    this.ready = true;\n",
    );
    let want = TS_BASE.replace(
        "    this.load();\n",
        "    this.load(true);\n    this.ready = true;\n",
    );
    assert_merges(ts, TS_BASE, &last, &append, &want, "append after a rewrite");

    // An insertion at the start of the block, before a rewritten first
    // statement: the block opener is unchanged.
    let first = TS_BASE.replace(
        "const { code, factory } = options;",
        "const { code, factory } = opts();",
    );
    let prepend = TS_BASE.replace(
        "  constructor(options: Options = {}) {\n",
        "  constructor(options: Options = {}) {\n    super();\n",
    );
    let want = TS_BASE
        .replace(
            "const { code, factory } = options;",
            "const { code, factory } = opts();",
        )
        .replace(
            "  constructor(options: Options = {}) {\n",
            "  constructor(options: Options = {}) {\n    super();\n",
        );
    assert_merges(
        ts,
        TS_BASE,
        &first,
        &prepend,
        &want,
        "prepend before a rewrite",
    );

    // Python and Go.
    let py = "def f(a):\n    x = a + 1\n    y = a * 2\n    return x + y\n";
    let po = py.replace("x = a + 1", "x = a + 10");
    let pt = py.replace("y = a * 2", "y = a * 20");
    let want = py
        .replace("x = a + 1", "x = a + 10")
        .replace("y = a * 2", "y = a * 20");
    assert_merges(Language::Python, py, &po, &pt, &want, "python");

    let go = "func f(a int) int {\n\tx := a + 1\n\ty := a * 2\n\treturn x + y\n}\n";
    let gtheirs = go.replace("y := a * 2", "y := a * 20");
    let gours = go.replace("x := a + 1", "x := a + 10");
    let want = go
        .replace("x := a + 1", "x := a + 10")
        .replace("y := a * 2", "y := a * 20");
    assert_merges(Language::Go, go, &gours, &gtheirs, &want, "go");

    // Inside a callback (`describe(..., () => { ... })`): the innermost
    // bracket is the callback's block.
    let cb = "describe('x', () => {\n  server.listen(cb);\n  expect(a).toBe(1);\n});\n";
    let co = cb.replace("server.listen(cb);", "server.listen(done);");
    let ct = cb.replace("expect(a).toBe(1);", "expect(a).toEqual(1);");
    let want = cb
        .replace("server.listen(cb);", "server.listen(done);")
        .replace("expect(a).toBe(1);", "expect(a).toEqual(1);");
    assert_merges(Language::JavaScript, cb, &co, &ct, &want, "callback body");
}

const RUN_BASE: &str = "  run() {
    this.start();
    this.count = 1;
    this.flush();
  }
";

/// Bead yonk-e6qb: an insertion next to a multi-line (several statements)
/// or head-changing rewrite merges when the statement next to the
/// insertion is provably the same statement before and after.
#[test]
fn merges_insertion_next_to_provable_rewrite() {
    let ts = Language::TypeScript;
    let py = Language::Python;
    let go = Language::Go;
    let r = |s: &str, from: &str, to: &str| {
        assert!(s.contains(from), "{from:?} not in {s:?}");
        s.replace(from, to)
    };
    let before_count = r(
        RUN_BASE,
        "    this.count = 1;\n",
        "    this.ready = true;\n    this.count = 1;\n",
    );
    let after_flush = r(
        RUN_BASE,
        "    this.flush();\n",
        "    this.flush();\n    this.ready = true;\n",
    );
    let py_base = "def f(xs):\n    n = len(xs)\n    total = 0\n    return total\n";
    let go_base = "func f(a int) int {\n\tb := a + 1\n\treturn b\n}\n";
    // (lang, base, inserting side, rewriting side, want, why)
    let cases: Vec<(Language, String, String, String, String, &str)> = vec![
        (
            ts,
            RUN_BASE.into(),
            before_count.clone(),
            r(
                RUN_BASE,
                "    this.count = 1;\n    this.flush();\n",
                "    this.count = 2;\n    this.flush(true);\n    this.done();\n",
            ),
            r(
                RUN_BASE,
                "    this.count = 1;\n    this.flush();\n",
                "    this.ready = true;\n    this.count = 2;\n    this.flush(true);\n    this.done();\n",
            ),
            "insert before a rewrite of two statements into three, first kept in place",
        ),
        (
            ts,
            RUN_BASE.into(),
            after_flush.clone(),
            r(
                RUN_BASE,
                "    this.count = 1;\n    this.flush();\n",
                "    this.count = 2;\n    this.reset();\n    this.flush(true);\n",
            ),
            r(
                RUN_BASE,
                "    this.count = 1;\n    this.flush();\n",
                "    this.count = 2;\n    this.reset();\n    this.flush(true);\n    this.ready = true;\n",
            ),
            "append after a multi-statement rewrite whose last statement stays in place",
        ),
        (
            ts,
            RUN_BASE.into(),
            before_count.clone(),
            r(
                RUN_BASE,
                "    this.count = 1;\n",
                "    this.count =\n      this.limit(\n        1,\n      );\n",
            ),
            r(
                RUN_BASE,
                "    this.count = 1;\n",
                "    this.ready = true;\n    this.count =\n      this.limit(\n        1,\n      );\n",
            ),
            "insert before a one-line statement rewritten over several lines",
        ),
        (
            ts,
            "  load(id) {\n    log(id);\n    fetchUser(id, opts);\n  }\n".into(),
            "  load(id) {\n    log(id);\n    track(event);\n    fetchUser(id, opts);\n  }\n".into(),
            "  load(id) {\n    log(id);\n    loadUser(id, opts);\n  }\n".into(),
            "  load(id) {\n    log(id);\n    track(event);\n    loadUser(id, opts);\n  }\n".into(),
            "insert before a call whose callee was renamed",
        ),
        (
            ts,
            "  sum(xs) {\n    log(n);\n    let total = add(xs);\n  }\n".into(),
            "  sum(xs) {\n    log(n);\n    check(n);\n    let total = add(xs);\n  }\n".into(),
            "  sum(xs) {\n    log(n);\n    const total = add(xs);\n  }\n".into(),
            "  sum(xs) {\n    log(n);\n    check(n);\n    const total = add(xs);\n  }\n".into(),
            "insert before a declaration whose keyword changed",
        ),
        (
            py,
            py_base.into(),
            r(py_base, "    return total\n", "    print(xs)\n    return total\n"),
            r(py_base, "    total = 0\n", "    total += n\n"),
            "def f(xs):\n    n = len(xs)\n    total += n\n    print(xs)\n    return total\n".into(),
            "python: append after a compound-assignment rewrite",
        ),
        (
            go,
            go_base.into(),
            r(go_base, "\treturn b\n", "\tlog.Println(a)\n\treturn b\n"),
            r(go_base, "\treturn b\n", "\treturn b * 2\n"),
            "func f(a int) int {\n\tb := a + 1\n\tlog.Println(a)\n\treturn b * 2\n}\n".into(),
            "go: insert before a rewritten return",
        ),
        (
            py,
            py_base.into(),
            r(py_base, "    total = 0\n", "    print(xs)\n    total = 0\n"),
            r(
                py_base,
                "    total = 0\n    return total\n",
                "    total = 1\n    if n:\n        total = 2\n    return total\n",
            ),
            "def f(xs):\n    n = len(xs)\n    print(xs)\n    total = 1\n    if n:\n        total = 2\n    return total\n"
                .into(),
            "python: insert before a rewrite into a statement and a block",
        ),
    ];
    for (lang, base, ins, rew, want, why) in cases {
        assert_merges(lang, &base, &ins, &rew, &want, why);
    }
}

/// Bead yonk-e6qb: an insertion next to a rewrite whose statement next to
/// it may be a different statement (a deletion plus an insertion at the
/// same spot) stays a conflict.
#[test]
fn refuses_insertion_next_to_unprovable_rewrite() {
    let ts = Language::TypeScript;
    let py = Language::Python;
    let r = |s: &str, from: &str, to: &str| {
        assert!(s.contains(from), "{from:?} not in {s:?}");
        s.replace(from, to)
    };
    let before_count = r(
        RUN_BASE,
        "    this.count = 1;\n",
        "    this.ready = true;\n    this.count = 1;\n",
    );
    let after_flush = r(
        RUN_BASE,
        "    this.flush();\n",
        "    this.flush();\n    this.ready = true;\n",
    );
    // (lang, base, inserting side, rewriting side, why)
    let cases: Vec<(Language, String, String, String, &str)> = vec![
        (
            ts,
            RUN_BASE.into(),
            before_count.clone(),
            r(RUN_BASE, "    this.count = 1;\n", "    this.total = 1;\n"),
            "a head change with nothing else in common (this is a keyword)",
        ),
        (
            ts,
            RUN_BASE.into(),
            before_count.clone(),
            r(
                RUN_BASE,
                "    this.count = 1;\n",
                "    this.count = 2;\n    this.count = 3;\n",
            ),
            "two new statements could each be the rewritten one",
        ),
        (
            ts,
            RUN_BASE.into(),
            after_flush.clone(),
            r(
                RUN_BASE,
                "    this.count = 1;\n    this.flush();\n",
                "    this.count = 2;\n    this.flush(true);\n    this.done();\n",
            ),
            "append after a rewrite that adds a statement at its end",
        ),
        (
            ts,
            RUN_BASE.into(),
            before_count.clone(),
            r(
                RUN_BASE,
                "    this.count = 1;\n    this.flush();\n",
                "    this.flush(true);\n    this.count = 2;\n",
            ),
            "insert before a rewrite that swaps its statements",
        ),
        (
            ts,
            "  load(id) {\n    log(id);\n    fetchUser(id, opts);\n  }\n".into(),
            "  load(id) {\n    log(id);\n    track(event);\n    fetchUser(id, opts);\n  }\n".into(),
            "  load(id) {\n    log(id);\n    loadUser(key, opts);\n  }\n".into(),
            "callee and an argument both changed",
        ),
        (
            ts,
            "  load(id) {\n    log(id);\n    a();\n  }\n".into(),
            "  load(id) {\n    log(id);\n    track(event);\n    a();\n  }\n".into(),
            "  load(id) {\n    log(id);\n    b();\n  }\n".into(),
            "a renamed call with no identifier in common",
        ),
        (
            ts,
            "  load(id) {\n    x =\n      f(a);\n  }\n".into(),
            "  load(id) {\n    x =\n      f(a);\n    track(event);\n  }\n".into(),
            "  load(id) {\n    x =\n      f(b);\n  }\n".into(),
            "a rewrite that starts inside a statement",
        ),
        (
            py,
            "def f(xs):\n    n = len(xs)\n    total = 0\n    return total\n".into(),
            "def f(xs):\n    n = len(xs)\n    total = 0\n    print(xs)\n    return total\n".into(),
            "def f(xs):\n    n = len(xs)\n    if n:\n        total = 0\n    return total\n".into(),
            "python: the rewrite wraps the statement in a block",
        ),
        (
            py,
            "def f(xs):\n    n = len(xs)\n    total = 0\n    return total\n".into(),
            "def f(xs):\n    n = len(xs)\n    print(xs)\n    total = 0\n    return total\n".into(),
            "def f(xs):\n    n = len(xs)\n    total = 1\n    total = 2\n    return total\n".into(),
            "python: the new first statement's target occurs twice",
        ),
    ];
    for (lang, base, ins, rew, why) in cases {
        assert!(
            !merge_lines(&base, &ins, &rew, &Labels::default()).is_clean(),
            "{why}: git's line merge is clean, not an adjacency case"
        );
        assert_refuses(lang, &base, &ins, &rew, why);
    }
}

#[test]
fn statement_identity_helpers() {
    assert_eq!(key("const total = add(xs);").as_deref(), Some("total"));
    assert_eq!(key("total += n").as_deref(), Some("total"));
    assert_eq!(key("x ??= y;").as_deref(), Some("x"));
    assert_eq!(key("v := f()").as_deref(), Some("v"));
    assert_eq!(key("await this.save(x);").as_deref(), Some("this.save"));
    assert_eq!(key("return a + b;").as_deref(), Some("return"));
    assert_eq!(key("throw err;").as_deref(), Some("throw"));
    assert_eq!(key("= x").as_deref(), None);
    let t = |s: &str| tokens(s).collect::<Vec<_>>().join(" ");
    assert_eq!(t("  foo(a, 12);"), "foo ( a , 12 ) ;");
    let apart = |a: &str, b: &str| {
        let (x, y): (Vec<&str>, Vec<&str>) = (tokens(a).collect(), tokens(b).collect());
        one_identifier_apart(&x, &y)
    };
    assert!(apart("fetchUser(id, opts);", "loadUser(id, opts);"));
    assert!(!apart("fetchUser(id, opts);", "fetchUser(id, opts);"));
    assert!(
        !apart("f(id, 1);", "f(id, 2);"),
        "a number is not an identifier"
    );
    assert!(!apart("this.a();", "this.b();"), "only a keyword in common");
    assert!(!apart("f(a, b);", "g(a, c);"), "two tokens apart");
    assert!(!apart("f(a);", "f(a, b);"), "different lengths");
}

#[test]
fn refuses_what_is_not_provably_apart() {
    let ts = Language::TypeScript;
    let py = Language::Python;
    let js = Language::JavaScript;
    // (lang, base, ours, theirs, why)
    let cases: Vec<(Language, String, String, String, &str)> = vec![
        (
            ts,
            TS_BASE.into(),
            TS_BASE.replace("    this.factory =\n", "    this.factory = make() ||\n"),
            TS_BASE.replace("options.factory ||", "opts.factory ||"),
            "two lines of one statement",
        ),
        (
            ts,
            TS_BASE.into(),
            TS_BASE.replace("    this.load();\n", "    this.a = 1;\n    this.load();\n"),
            TS_BASE.replace("    this.load();\n", "    this.b = 2;\n    this.load();\n"),
            "two insertions at the same place",
        ),
        (
            ts,
            TS_BASE.into(),
            TS_BASE.replace("this.code = code || 400;", "this.code = code || 500;"),
            TS_BASE.replace("this.code = code || 400;", "this.code = code || 401;"),
            "both rewrite one statement",
        ),
        (
            ts,
            "  run() {\n    const a = f();\n    use(1);\n  }\n".into(),
            "  run() {\n    const b = f();\n    use(1);\n  }\n".into(),
            "  run() {\n    const a = f();\n    use(a);\n  }\n".into(),
            "ours renames a variable theirs' edit starts to use",
        ),
        (
            ts,
            "  run() {\n    let n = 1;\n    log(0);\n  }\n".into(),
            "  run() {\n    let n = 2;\n    log(0);\n  }\n".into(),
            "  run() {\n    let n = 1;\n    log(n);\n  }\n".into(),
            "ours changes a value theirs' edit reads",
        ),
        (
            ts,
            "  run() {\n    a();\n    b();\n  }\n".into(),
            "  run() {\n    if (x) {\n      a();\n      b();\n    }\n  }\n".into(),
            "  run() {\n    a2();\n    b();\n  }\n".into(),
            "a wrap around the other side's edit",
        ),
        (
            ts,
            "  run() {\n    a();\n    b();\n  }\n".into(),
            "  run() {\n    a();\n    a();\n    b();\n  }\n".into(),
            "  run() {\n    a2();\n    b();\n  }\n".into(),
            "an inserted copy that could slide across the edit",
        ),
        // Found by the property test: both sides drop "one of" two equal
        // lines; which one is up to the diff, so taking both would drop
        // both (a false clean merge: one `x = x + 1` too few).
        (
            py,
            "def f(x):\n    x = x + 1\n    x = x + 1\n    v2 = 2\n    v3 = 3\n    return x\n"
                .into(),
            "def f(x):\n    x = x + 1\n    v4 = 4\n    v3 = 3\n    return x\n".into(),
            "def f(x):\n    v5 = 5\n    x = x + 1\n    v2 = 2\n    v3 = 3\n    return x\n".into(),
            "two sides each drop one of two equal lines",
        ),
        // A side's new line equals base lines: the diff may read it as an
        // insertion at the top or as a rewrite next to ours' insertion, so
        // where ours' line goes relative to it is a guess.
        (
            py,
            "def f(x):\n    x = x + 1\n    x = x + 1\n    v6 = 6\n    return x\n".into(),
            "def f(x):\n    x = x + 1\n    x = x + 1\n    v11 = 11\n    v6 = 6\n    return x\n"
                .into(),
            "def f(x):\n    v12 = 12\n    x = x + 1\n    x = x + 1\n    x = x + 1\n    return x\n"
                .into(),
            "an inserted copy of a repeated line elsewhere in the body",
        ),
        (
            Language::Go,
            "func f(x int) int {\n  x = x + 1\n  x = x + 1\n  v2 := 2\n  v3 := 3\n  return x\n}\n"
                .into(),
            "func f(x int) int {\n  x = x + 1\n  v4 := 4\n  v3 := 3\n  return x\n}\n".into(),
            "func f(x int) int {\n  v5 := 5\n  x = x + 1\n  v2 := 2\n  v3 := 3\n  return x\n}\n"
                .into(),
            "go: two sides each drop one of two equal lines",
        ),
        (
            js,
            "function f() {\n  return p\n    .then(a)\n}\n".into(),
            "function f() {\n  return q\n    .then(a)\n}\n".into(),
            "function f() {\n  return p\n    .then(b)\n}\n".into(),
            "a method chain continuing on the next line",
        ),
        (
            js,
            "function f() {\n  var a = 1\n    , b = 2;\n}\n".into(),
            "function f() {\n  var a = 3\n    , b = 2;\n}\n".into(),
            "function f() {\n  var a = 1\n    , b = 4;\n}\n".into(),
            "a comma-first declaration list",
        ),
        (
            js,
            "function f() {\n  a()\n  b()\n}\n".into(),
            "function f() {\n  a(1)\n  b()\n}\n".into(),
            "function f() {\n  a()\n  b(1)\n}\n".into(),
            "no semicolons: no provable statement end",
        ),
        (
            js,
            "function f() {\n  if (x) {\n    a();\n  }\n  else {\n    b();\n  }\n}\n".into(),
            "function f() {\n  if (x) {\n    a(1);\n  }\n  else {\n    b();\n  }\n}\n".into(),
            "function f() {\n  if (x) {\n    a();\n  }\n  else if (y) {\n    b();\n  }\n}\n".into(),
            "an else clause after the edited block",
        ),
        (
            js,
            "function f() {\n  if (x) {\n    a();\n  }\n}\n".into(),
            "function f() {\n  if (y) {\n    a();\n  }\n}\n".into(),
            "function f() {\n  if (x) {\n    a(1);\n  }\n}\n".into(),
            "a changed block opener and its first statement",
        ),
        (
            js,
            "function f() {\n  const s = `a\nb`;\n  c();\n}\n".into(),
            "function f() {\n  const s = `a\nB`;\n  c();\n}\n".into(),
            "function f() {\n  const s = `a\nb`;\n  c(1);\n}\n".into(),
            "a template literal spanning lines",
        ),
        (
            js,
            "function f() {\n  const o = {\n    a: 1,\n    b: 2,\n  };\n}\n".into(),
            "function f() {\n  const o = {\n    a: 3,\n    b: 2,\n  };\n}\n".into(),
            "function f() {\n  const o = {\n    a: 1,\n    b: 4,\n  };\n}\n".into(),
            "two entries of one object literal",
        ),
        (
            Language::Tsx,
            "function F() {\n  return <div>\n    a;\n    b\n  </div>;\n}\n".into(),
            "function F() {\n  return <div>\n    A;\n    b\n  </div>;\n}\n".into(),
            "function F() {\n  return <div>\n    a;\n    B\n  </div>;\n}\n".into(),
            "JSX text",
        ),
        (
            py,
            "def f():\n    x = 1 + \\\n        2\n    y = 3\n".into(),
            "def f():\n    x = 10 + \\\n        2\n    y = 3\n".into(),
            "def f():\n    x = 1 + \\\n        20\n    y = 3\n".into(),
            "a backslash continuation",
        ),
        (
            py,
            "def f():\n    if a:\n        b()\n".into(),
            "def f():\n    if c:\n        b()\n".into(),
            "def f():\n    if a:\n        d()\n".into(),
            "a changed block header and its body",
        ),
        (
            Language::from_path(std::path::Path::new("f.rs")).expect("rust pack"),
            "fn f() {\n    a();\n    b();\n}\n".into(),
            "fn f() {\n    a(1);\n    b();\n}\n".into(),
            "fn f() {\n    a();\n    b(1);\n}\n".into(),
            "a language this merge does not know",
        ),
    ];
    for (lang, base, ours, theirs, why) in cases {
        assert_refuses(lang, &base, &ours, &theirs, why);
    }
}

#[test]
fn lexer_tracks_strings_comments_and_brackets() {
    let src = "a = '{' + \"(\"  # {\nb = [1,\n  2]\nc = \"\"\"x\ny\"\"\"\n";
    let l = lex(src, Family::Python).unwrap();
    assert_eq!(l[0].stack, b"");
    assert_eq!(l[0].code, "a = \"\" + \"\"");
    assert_eq!(l[1].stack, b"[");
    assert_eq!(l[2].stack, b"");
    assert!(l[3].open);
    assert!(!l[4].open);
    // Mismatched brackets: nothing is trusted.
    assert!(lex("f(]\n", Family::Ecma).is_none());
    // An unterminated one-quote string.
    assert!(lex("x = 'abc\ny = 1\n", Family::Python).is_none());
    // Block comments span lines; their brackets don't count.
    let l = lex("/* {\n } */ x();\n", Family::Ecma).unwrap();
    assert!(l[0].open && !l[1].open);
    assert_eq!(l[1].stack, b"");
}

#[test]
fn writes_finds_assigned_names() {
    let w = |code: &str| {
        let mut s = HashSet::new();
        writes(code, &mut s);
        let mut v: Vec<&str> = s.into_iter().collect();
        v.sort_unstable();
        v.join(",")
    };
    assert_eq!(w("this.format = options.format || \"\";"), "format");
    assert_eq!(w("x += 1"), "x");
    assert_eq!(w("if (a === b) {"), "");
    assert_eq!(w("if (a <= b) {"), "");
    assert_eq!(w("n <<= 1;"), "n");
    assert_eq!(w("i++;"), "i");
    assert_eq!(w("for x in xs:"), "x,xs");
    assert_eq!(w("v := f()"), "v");
    assert_eq!(w("const { a, b } = o;"), "a,b,o");
}

/// The fixtures of `tests/fixtures/same-entity/`, end to end through
/// `merge_files`: the `disjoint_statements` case merges to the person's
/// merge, and the guards stay conflicts.
#[test]
fn same_entity_fixtures_end_to_end() {
    use crate::{merge_files, MergeOptions, MergeOutcome};
    let dir = crate::test_support::manifest_dir().join("../../tests/fixtures/same-entity");
    let read = |case: &str, f: &str| std::fs::read_to_string(dir.join(case).join(f)).unwrap();
    let run = |case: &str, ext: &str| {
        let [b, o, t] = ["base", "ours", "theirs"].map(|s| read(case, &format!("{s}.{ext}")));
        let path = format!("file.{ext}");
        merge_files(
            std::path::Path::new(&path),
            &b,
            &o,
            &t,
            &MergeOptions::default(),
        )
        .unwrap()
    };
    match run("disjoint_statements", "ts") {
        MergeOutcome::Clean(text) => assert_eq!(text, read("disjoint_statements", "expected.ts")),
        other => panic!("disjoint_statements should merge clean: {other:?}"),
    }
    for case in ["guard_true_conflict", "guard_delete_vs_edit"] {
        assert!(
            matches!(run(case, "js"), MergeOutcome::Conflict { .. }),
            "{case} must stay a conflict"
        );
    }
}

/// A body of numbered statements; ours and theirs each rewrite, delete or
/// insert after some of them. The statement merge must never take an edit
/// set where both sides touched one statement (or inserted at one spot),
/// and whenever it merges, the result is exactly both sides' edits applied.
fn body(lang: Language, stmts: &[String]) -> String {
    let (head, ind, tail) = match lang {
        l if l == Language::Python => ("def f(x):\n", "    ", ""),
        l if l == Language::Go => ("func f(x int) int {\n", "\t", "}\n"),
        _ => ("function f(x: number): number {\n", "  ", "}\n"),
    };
    let mut s = head.to_owned();
    for st in stmts {
        s.push_str(ind);
        s.push_str(st);
        s.push('\n');
    }
    s.push_str(tail);
    s
}

fn stmt(lang: Language, v: u32) -> String {
    if lang == Language::Python {
        format!("v{v} = {v}")
    } else if lang == Language::Go {
        format!("v{v} := {v}")
    } else {
        format!("const v{v} = {v};")
    }
}

/// The same statement as `stmt(lang, v)` with a new value: rewritten in
/// place (bead yonk-e6qb).
fn stmt_kept(lang: Language, v: u32, fresh: u32) -> String {
    if lang == Language::Python {
        format!("v{v} = {fresh}")
    } else if lang == Language::Go {
        format!("v{v} := {fresh}")
    } else {
        format!("const v{v} = {fresh};")
    }
}

/// Per base statement: 0 keep, 1 rewrite, 2 delete, 3 insert after,
/// 4 rewrite in place (same target, new value).
fn apply(lang: Language, n: usize, edits: &[u8], fresh: u32) -> (Vec<String>, Vec<(usize, u8)>) {
    let mut out = Vec::new();
    let mut touched = Vec::new();
    for i in 0..n {
        let e = edits.get(i).copied().unwrap_or(0);
        match e {
            1 => out.push(stmt(lang, fresh + i as u32)),
            4 => out.push(stmt_kept(lang, i as u32, fresh + i as u32)),
            2 => {}
            3 => {
                out.push(stmt(lang, i as u32));
                out.push(stmt(lang, fresh + i as u32));
            }
            _ => out.push(stmt(lang, i as u32)),
        }
        if e != 0 {
            touched.push((i, e));
        }
    }
    (out, touched)
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, failure_persistence: None, ..ProptestConfig::default() })]
    #[test]
    fn random_statement_edits_never_merge_wrong(
        lang in prop::sample::select(vec![Language::TypeScript, Language::Python, Language::Go]),
        n in 2usize..8,
        ours in prop::collection::vec(0u8..5, 8),
        theirs in prop::collection::vec(0u8..5, 8),
    ) {
        let base: Vec<String> = (0..n).map(|i| stmt(lang, i as u32)).collect();
        let (o, ot) = apply(lang, n, &ours, 100);
        let (t, tt) = apply(lang, n, &theirs, 200);
        let (b, o, t) = (body(lang, &base), body(lang, &o), body(lang, &t));
        let got = run(lang, &b, &o, &t);
        // Both sides rewrote the same base statement (or one rewrote and
        // the other deleted it), or both inserted after it: never merged.
        let edit = |e: u8| e == 1 || e == 2 || e == 4;
        let shared = ot.iter().any(|&(i, e)| {
            tt.iter().any(|&(j, f)| {
                // Both deleting it is one identical change.
                i == j && ((edit(e) && edit(f) && (e, f) != (2, 2)) || (e == 3 && f == 3))
            })
        });
        if shared {
            prop_assert!(got.is_none(), "merged a shared statement:\n{b}--\n{o}--\n{t}");
        }
        if let Some(got) = got {
            // Exactly both sides' edits.
            let mut want = Vec::new();
            for i in 0..n {
                let (e, f) = (ours[i], theirs[i]);
                let (change, by) = if edit(e) { (e, 100) } else if edit(f) { (f, 200) } else { (0, 0) };
                match change {
                    1 => want.push(stmt(lang, by + i as u32)),
                    4 => want.push(stmt_kept(lang, i as u32, by + i as u32)),
                    2 => {}
                    _ => want.push(stmt(lang, i as u32)),
                }
                if e == 3 {
                    want.push(stmt(lang, 100 + i as u32));
                }
                if f == 3 {
                    want.push(stmt(lang, 200 + i as u32));
                }
            }
            prop_assert_eq!(got, body(lang, &want));
        }
    }
}

/// Bead yonk-8pj0 (Chart.js 148c66f): both sides add the same block, whose
/// `}` line repeats one of base's, so check 2 (one reading) refuses the
/// unfolded diffs. With the shared block folded into base, the two
/// adjacent edits elsewhere merge.
const FOLD_BASE: &str = "function f(a) {
  const x = a.x;
  this.z = load(
    a.z);
  if (a.w) {
    w(a.w);
  }
  done();
}
";
const FOLD_SHARED: &str = "  done();
  if (a.v) {
    v(a.v);
  }
";

#[test]
fn identical_hunks_fold_into_base() {
    let js = Language::JavaScript;
    let shared = FOLD_BASE.replace("  done();\n", FOLD_SHARED);
    let ours = shared.replace(
        "  this.z = load(\n",
        "  this.fmt = a.fmt || 'list';\n  this.z = load(\n",
    );
    let theirs = shared.replace("  this.z = load(\n    a.z);\n", "  this.z = load(a.z);\n");
    let want = shared.replace(
        "  this.z = load(\n    a.z);\n",
        "  this.fmt = a.fmt || 'list';\n  this.z = load(a.z);\n",
    );
    // Without the fold, the shared `  }` line stops the merge.
    assert_eq!(merge_once([FOLD_BASE, &ours, &theirs], js, &opts()), None);
    assert_merges(js, FOLD_BASE, &ours, &theirs, &want, "shared block folded");
    let folded = fold_identical([FOLD_BASE, &ours, &theirs], opts().diff_algorithm);
    assert_eq!(folded.as_deref(), Some(shared.as_str()));
}

/// Folding a shared hunk never resolves a real clash elsewhere, and does
/// nothing when no hunk is shared.
#[test]
fn folding_keeps_real_clashes() {
    let js = Language::JavaScript;
    let shared = FOLD_BASE.replace("  done();\n", FOLD_SHARED);
    let ours = shared.replace(
        "  this.z = load(\n    a.z);\n",
        "  this.z = load(a.z, 1);\n",
    );
    let theirs = shared.replace(
        "  this.z = load(\n    a.z);\n",
        "  this.z = load(a.z, 2);\n",
    );
    assert_refuses(js, FOLD_BASE, &ours, &theirs, "both rewrite this.z");
    // A shared hunk next to a clash: the clash still conflicts.
    let ours = shared.replace("  done();\n", "  done(1);\n");
    let theirs = shared.replace("  done();\n", "  done(2);\n");
    assert_refuses(js, FOLD_BASE, &ours, &theirs, "both rewrite done()");
    // Different additions at one spot are not shared.
    let ours = FOLD_BASE.replace("  done();\n", "  done();\n  a();\n");
    let theirs = FOLD_BASE.replace("  done();\n", "  done();\n  b();\n");
    assert_eq!(
        fold_identical([FOLD_BASE, &ours, &theirs], opts().diff_algorithm),
        None
    );
}
