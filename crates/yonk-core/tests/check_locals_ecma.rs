//! A TS/JS local, parameter, loop or `catch` variable one side removes or
//! renames while the other adds a use of it in the same function: git merges
//! it clean and the name is unbound (beads yonk-d4ds4, yonk-fctiv). So is one
//! that moves a local into a narrower block (bead yonk-wjykr) or a sibling one
//! (bead yonk-zbz2e). Every case runs in both side orders.
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files_report, MergeOptions, MergeOutcome, MergeReport, MergeStrategy};
use yonk_core::{parse::parse_entities, Language};

const LANGS: [Language; 3] = [Language::TypeScript, Language::Tsx, Language::JavaScript];
const TS: [Language; 1] = [Language::TypeScript];
const JSX: [Language; 2] = [Language::Tsx, Language::JavaScript];

/// `remove` and `add` are the edits of the two sides: text of `base` and
/// what replaces it.
#[derive(Clone, Copy)]
struct Case<'a> {
    name: &'a str,
    base: &'a str,
    remove: (&'a str, &'a str),
    add: (&'a str, &'a str),
}

const REMOVED: Case = Case {
    name: "ts local removed",
    base: "function f() {\n  const x = g();\n  one();\n  two();\n  three();\n  four();\n  return 1;\n}\n",
    remove: ("  const x = g();\n", ""),
    add: ("return 1;", "return x;"),
};

const RENAMED: Case = Case {
    name: "ts local renamed",
    base: "function f() {\n  const x = g();\n  one(x);\n  two();\n  three();\n  four();\n}\n",
    remove: ("const x = g();\n  one(x);", "const y = g();\n  one(y);"),
    add: ("  four();\n", "  four();\n  five(x);\n"),
};

const PARAM: Case = Case {
    name: "parameter removed",
    base: "function f(a, b) {\n  one(a);\n  two();\n  three();\n  four();\n  return a;\n}\n",
    remove: ("f(a, b)", "f(a)"),
    add: ("return a;", "return a + b;"),
};

const LOOP: Case = Case {
    name: "loop variable renamed",
    base: "for (const v of a) {\n  one(v);\n  two();\n  three();\n  four();\n}\n",
    remove: ("const v of a) {\n  one(v);", "const w of a) {\n  one(w);"),
    add: ("  four();\n", "  four();\n  five(v);\n"),
};

const CATCH: Case = Case {
    name: "catch variable renamed",
    base: "try {\n  a();\n} catch (e) {\n  one(e);\n  two();\n  three();\n  four();\n}\n",
    remove: ("(e) {\n  one(e);", "(err) {\n  one(err);"),
    add: ("  four();\n", "  four();\n  five(e);\n"),
};

/// A block's local, in top-level code (a bare top-level `const` is an entity).
const BLOCK: Case = Case {
    name: "block local renamed",
    base: "if (a) {\n  const x = g();\n  one(x);\n  two();\n  three();\n  four();\n}\n",
    remove: RENAMED.remove,
    add: RENAMED.add,
};

const MOVED: Case = Case {
    name: "local moved into a block",
    base: "function f(a) {\n  const n = 1;\n  if (a) {\n    one(n);\n    two();\n    three();\n  }\n  four();\n  five();\n  console.log(\"end\");\n}\n",
    remove: ("  const n = 1;\n  if (a) {\n", "  if (a) {\n    const n = 1;\n"),
    add: ("(\"end\")", "(\"end\", n)"),
};

const SIBLING: Case = Case {
    name: "local moved into a sibling block",
    base: "function f(a) {\n  if (a) {\n    const n = 1;\n    one(n);\n    two();\n    three();\n    four();\n  } else {\n    five();\n    six();\n  }\n}\n",
    remove: (
        "    const n = 1;\n    one(n);\n    two();\n    three();\n    four();\n  } else {\n",
        "    two();\n    three();\n    four();\n  } else {\n    const n = 1;\n    one(n);\n",
    ),
    add: ("    three();\n", "    three();\n    seven(n);\n"),
};

/// One side order of a case: its texts, and the side that removes.
struct Versions {
    base: String,
    ours: String,
    theirs: String,
    merged: String,
    remover: MergeSide,
}

fn edit(case: &Case, (from, to): (&str, &str)) -> String {
    assert_eq!(case.base.matches(from).count(), 1, "{}: {from}", case.name);
    case.base.replace(from, to)
}

/// The case merged as git does it, in both side orders.
fn versions(case: &Case, lang: Language) -> [Versions; 2] {
    let (removed, added) = (edit(case, case.remove), edit(case, case.add));
    [
        (&removed, &added, MergeSide::Ours),
        (&added, &removed, MergeSide::Theirs),
    ]
    .map(|(ours, theirs, remover)| {
        let merged = merge_lines(case.base, ours, theirs, &Labels::default());
        assert!(merged.is_clean(), "{}: {}", case.name, merged.text);
        for text in [case.base, ours, theirs, &merged.text] {
            let parsed = parse_entities(lang, text);
            assert!(parsed.is_ok(), "{} {lang:?}: {parsed:?}\n{text}", case.name);
        }
        Versions {
            base: case.base.to_string(),
            ours: ours.clone(),
            theirs: theirs.clone(),
            merged: merged.text,
            remover,
        }
    })
}

/// Both sides edit `f`, so that review note is expected in every case.
fn breaks(found: Vec<Finding>) -> Vec<Finding> {
    found
        .into_iter()
        .filter(|f| f.kind != FindingKind::BothEdited)
        .collect()
}

fn assert_found(case: &Case, langs: &[Language], symbols: &[&str]) {
    for &lang in langs {
        for v in versions(case, lang) {
            let found = breaks(check(lang, &v.base, &v.ours, &v.theirs, &v.merged));
            let got: Vec<_> = found
                .iter()
                .map(|f| (f.kind, f.symbol.as_str(), f.side))
                .collect();
            let want: Vec<_> = symbols
                .iter()
                .map(|s| (FindingKind::BrokenReference, *s, Some(v.remover)))
                .collect();
            assert_eq!(got, want, "{} {lang:?}\n{}", case.name, v.merged);
        }
    }
}

/// [`RENAMED`] with other code added after `four();`.
fn adding<'a>(name: &'a str, add: &'a str) -> Case<'a> {
    Case {
        name,
        add: ("  four();\n", add),
        ..RENAMED
    }
}

#[test]
fn a_lost_local_is_reported_once() {
    for case in [REMOVED, RENAMED] {
        assert_found(&case, &LANGS, &["x"]);
    }
}

#[test]
fn check_merge_names_the_file_and_the_sides() {
    for v in versions(&REMOVED, Language::TypeScript) {
        let found = breaks(check_merge(&[FileVersions {
            path: "x.ts",
            base: &v.base,
            ours: &v.ours,
            theirs: &v.theirs,
            merged: &v.merged,
        }]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("x.ts"));
        let (by, other) = match v.remover {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        assert_eq!(
            found[0].message,
            format!("the local `x` was renamed or removed by {by}, but the merged code still uses it where {other} did")
        );
    }
}

#[test]
fn every_declaration_form_is_seen() {
    for decl in [
        "let x = g();",
        "var x = g();",
        "const { x } = g();",
        "const { x = 1 } = g();",
        "const { a: x } = g();",
        "const { a: { b: [x = 2] } } = g();",
        "const [, x] = g();",
        "const { a, ...x } = g();",
    ] {
        let base = REMOVED.base.replace("const x = g();", decl);
        let line = format!("  {decl}\n");
        assert_found(
            &Case {
                name: decl,
                base: &base,
                remove: (&line, ""),
                ..REMOVED
            },
            &LANGS,
            &["x"],
        );
    }
}

#[test]
fn every_form_of_use_is_seen() {
    for add in [
        "  four();\n  five({ x });\n",
        "  four();\n  x = 1;\n",
        "  four();\n  x++;\n",
        "  four();\n  [x] = a();\n",
        "  four();\n  ({ x } = a());\n",
        "  four();\n  for (x of a()) five();\n",
        "  four();\n  five(() => x.y);\n",
        "  four();\n  five(`${x}`);\n",
        "  four();\n  const { [x]: z } = a();\n",
        "  four();\n  const { z = x } = a();\n",
        "  four();\n  five({ x: x });\n",
        "  four();\n  { const x = 1; }\n  five(x);\n",
        "  four();\n  try { a(); } catch (x) {}\n  five(x);\n",
    ] {
        assert_found(&adding(add, add), &LANGS, &["x"]);
    }
    for add in [
        "  four();\n  five(x as any);\n",
        "  four();\n  five(x!);\n",
        "  four();\n  let z: typeof x;\n",
        "  four();\n  let z: [x: number] = [x];\n",
    ] {
        assert_found(&adding(add, add), &TS, &["x"]);
    }
}

#[test]
fn a_component_local_is_seen_and_a_tag_is_not() {
    let base = RENAMED.base.replace('x', "X");
    for (add, symbols) in [
        ("  four();\n  five(<X />);\n", &["X"][..]),
        ("  four();\n  five(<X>a</X>);\n", &["X"]),
        ("  four();\n  five(<X.Y>a</X.Y>);\n", &["X"]),
        ("  four();\n  five(<a X={1} />);\n", &[]),
    ] {
        assert_found(
            &Case {
                name: add,
                base: &base,
                remove: ("const X = g();\n  one(X);", "const y = g();\n  one(y);"),
                add: ("  four();\n", add),
            },
            &JSX,
            symbols,
        );
    }
    let tag = "  four();\n  five(<x>a</x>);\n";
    assert_found(&adding(tag, tag), &JSX, &[]);
}

#[test]
fn another_functions_own_local_does_not_hide_the_break() {
    let base = format!(
        "function h() {{\n  const x = 2;\n  return x;\n}}\n\n{}",
        REMOVED.base
    );
    let case = Case {
        base: &base,
        ..REMOVED
    };
    assert_found(&case, &LANGS, &["x"]);
}

#[test]
fn a_name_another_scope_still_binds_is_not_reported() {
    let f = RENAMED.base;
    let outer = format!("function o(a) {{\n  const x = 1;\n{f}  return f;\n}}\n");
    let param = format!("function o(x) {{\n{f}  return f;\n}}\n");
    let import = format!("import x from \"m\";\n\n{f}");
    let named = format!("import {{ a as x }} from \"m\";\n\n{f}");
    let space = format!("import * as x from \"m\";\n\n{f}");
    let top = format!("const x = 1;\n\n{f}");
    let function = format!("function x() {{}}\n\n{f}");
    let class = format!("class x {{}}\n\n{f}");
    let block = "function f(x) {\n  {\n  const x = g();\n  one(x);\n  }\n  two();\n  three();\n  four();\n}\n";
    let hoisted = "function f() {\n  const x = g();\n  one(x);\n  two();\n  three();\n  four();\n}\n\nif (a) {\n  var x = 1;\n}\n";
    for (name, base) in [
        ("outer function", outer.as_str()),
        ("outer parameter", &param),
        ("default import", &import),
        ("named import", &named),
        ("namespace import", &space),
        ("top-level const", &top),
        ("top-level function", &function),
        ("top-level class", &class),
        ("own parameter", block),
        ("hoisted var", hoisted),
    ] {
        assert_found(
            &Case {
                name,
                base,
                ..RENAMED
            },
            &LANGS,
            &[],
        );
    }
    for (name, head) in [
        ("import require", "import x = require(\"m\");\n"),
        ("import alias", "import x = a.b;\n"),
        ("ambient", "declare const x: number;\n"),
        ("ambient global", "declare global {\n  var x: number;\n}\n"),
        ("enum", "enum x { A }\n"),
        ("namespace", "namespace x { export const a = 1; }\n"),
        (
            "dotted namespace",
            "namespace x.y { export const a = 1; }\n",
        ),
    ] {
        let base = format!("{head}\n{f}");
        assert_found(
            &Case {
                name,
                base: &base,
                ..RENAMED
            },
            &TS,
            &[],
        );
    }
    // A namespace's exports are seen from its other blocks.
    let base = format!("namespace N {{\n  export const x = 1;\n}}\nnamespace N {{\n{f}}}\n");
    let case = Case {
        base: &base,
        ..RENAMED
    };
    assert_found(&case, &TS, &[]);
}

#[test]
fn added_code_that_binds_the_name_itself_is_not_reported() {
    for add in [
        "  four();\n  a.map(x => x);\n",
        "  four();\n  a.map((x) => x);\n",
        "  four();\n  a.map(function (x) { return x; });\n",
        "  four();\n  a.map(({ x = 1 }) => x);\n",
        "  four();\n  a.map(({ b: [x] }) => x);\n",
        "  four();\n  a.map((...x) => x);\n",
        "  four();\n  a({ m(x) { return x; } });\n",
        "  four();\n  try { a(); } catch (x) { five(x); }\n",
        "  four();\n  try { a(); } catch ({ x }) { five(x); }\n",
        "  four();\n  for (const x of a) five(x);\n",
        "  four();\n  for (const [x] of a) five(x);\n",
        "  four();\n  for (var x in a) {}\n  five(x);\n",
        "  four();\n  for (let x = 0; x < 3; x++) five(x);\n",
        "  four();\n  { let x = 1; five(x); }\n",
        "  four();\n  switch (a) { case 1: let x = 1; five(x); }\n",
        "  four();\n  if (a) { var x = 1; }\n  five(x);\n",
        "  four();\n  { class x {} five(x); }\n",
        "  four();\n  a(class x { m() { return x; } });\n",
        "  four();\n  a(function x() { x(); });\n",
        "  four();\n  a(function* x() { x(); });\n",
        "  four();\n  { function x() {} }\n  five(x);\n",
        "  four();\n  a(class { static { var x = 1; five(x); } });\n",
    ] {
        assert_found(&adding(add, add), &LANGS, &[]);
    }
    for add in [
        "  four();\n  { enum x { A } five(x.A); }\n",
        "  four();\n  a.map((x?: number): x is 1 => x);\n",
        "  four();\n  let z: (x: number) => typeof x;\n",
        "  four();\n  let z: [x: number];\n",
        "  four();\n  let z: { [x: string]: 1 };\n",
        "  four();\n  enum E { x, B = x }\n",
        "  four();\n  let z: x.T;\n",
        "  four();\n  let z: x;\n",
    ] {
        assert_found(&adding(add, add), &TS, &[]);
    }
}

#[test]
fn a_name_that_is_no_variable_is_not_reported() {
    for add in [
        "  four();\n  five(o.x);\n",
        "  four();\n  five({ x: 1 });\n",
        "  four();\n  five({ x() {} });\n",
        "  four();\n  const { x: z } = o;\n",
        "  four();\n  five(\"x\"); // x\n",
        "  four();\n  x: for (;;) break x;\n",
        "  four();\n  if (typeof x === \"undefined\") five();\n",
        "  four();\n  if (typeof (x) === \"undefined\") five();\n",
    ] {
        assert_found(&adding(add, add), &LANGS, &[]);
    }
    for tail in ["export { x } from \"m\";\n", "export * as x from \"m\";\n"] {
        let base = format!("{}\nlast();\n", RENAMED.base);
        let added = format!("last();\n{tail}");
        assert_found(
            &Case {
                name: tail,
                base: &base,
                add: ("last();\n", &added),
                ..RENAMED
            },
            &LANGS,
            &[],
        );
    }
}

#[test]
fn a_global_the_remover_already_uses_is_not_reported() {
    let case = Case {
        name: "global",
        remove: ("  const x = g();\n  one();\n", "  one(x);\n"),
        ..REMOVED
    };
    assert_found(&case, &LANGS, &[]);
}

#[test]
fn a_problem_already_in_base_is_not_reported() {
    let base = format!("function h() {{\n  return x;\n}}\n\n{}", RENAMED.base);
    let case = Case {
        name: "in base",
        base: &base,
        ..RENAMED
    };
    assert_found(&case, &LANGS, &[]);
    let guarded = base.replace("return x;", "return typeof x;");
    let case = Case {
        base: &guarded,
        ..case
    };
    assert_found(&case, &LANGS, &[]);
}

#[test]
fn a_problem_the_adder_already_has_is_not_reported() {
    let base = format!("function h() {{\n  return 2;\n}}\n\n{}", RENAMED.base);
    let removed = base.replace(RENAMED.remove.0, RENAMED.remove.1);
    let added = base.replace("return 2;", "return x;");
    for (ours, theirs) in [(&removed, &added), (&added, &removed)] {
        let merged = merge_lines(&base, ours, theirs, &Labels::default());
        assert!(merged.is_clean());
        let found = check(Language::TypeScript, &base, ours, theirs, &merged.text);
        assert_eq!(breaks(found), []);
    }
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    for case in [REMOVED, RENAMED] {
        for lang in LANGS {
            for v in versions(&case, lang) {
                let marked = format!(
                    "{}<<<<<<< ours\na();\n=======\nb();\n>>>>>>> theirs\n",
                    v.merged
                );
                assert!(parse_entities(lang, &marked).is_err());
                let found = check(lang, &v.base, &v.ours, &v.theirs, &marked);
                assert_eq!(breaks(found), [], "{} {lang:?}", case.name);
            }
        }
    }
}

/// The finding is for `yonk check`: it never turns git's clean merge into a
/// conflict, also when validation reads it (a side deleted a definition).
/// The code is in a function. Top-level code right after a definition is part
/// of that definition's unit, so there the entity merge conflicts when a side
/// deletes the definition, and the finding keeps that conflict, on purpose:
/// git's text is broken (bead yonk-u4red). See
/// `a_break_folded_into_a_deleted_definition_conflicts`,
/// `without_a_break_the_same_merge_stays_gits` and
/// `a_break_outside_the_deleted_unit_stays_gits`.
#[test]
fn the_merge_itself_stays_gits() {
    let gone = "function gone() {\n  return 0;\n}\n\n";
    let [in_loop, in_catch] = [LOOP, CATCH].map(|c| format!("function f(a) {{\n{}}}\n", c.base));
    let in_loop = Case {
        base: &in_loop,
        ..LOOP
    };
    let in_catch = Case {
        base: &in_catch,
        ..CATCH
    };
    for case in [REMOVED, RENAMED, PARAM, MOVED, SIBLING, in_loop, in_catch] {
        let base = format!("{gone}{}", case.base);
        let removed = case.base.replace(case.remove.0, case.remove.1);
        let deleting = Case {
            base: &base,
            remove: (&base, &removed),
            ..case
        };
        for case in [case, deleting] {
            for v in versions(&case, Language::TypeScript) {
                let report = merge_files_report(
                    Path::new("x.ts"),
                    &v.base,
                    &v.ours,
                    &v.theirs,
                    &MergeOptions::default(),
                )
                .expect("merges");
                assert_eq!(
                    report.outcome,
                    MergeOutcome::Clean(v.merged),
                    "{}",
                    case.name
                );
            }
        }
    }
}

const GONE: &str = "function gone() {\n  return 0;\n}\n\n";

/// Merges `case` with `head` before its code and `tail` after it, in every
/// language and both side orders, and hands each result to `see`. First the
/// remover, then the adder also deletes [`GONE`] from `head` and `tail`; if
/// it is in neither, no side deletes anything.
fn merge_around(case: &Case, head: &str, tail: &str, see: impl Fn(&Versions, MergeReport, &str)) {
    let around = |code: &str| format!("{head}{code}{tail}");
    let base = around(case.base);
    let [removed, added] = [case.remove, case.add].map(|e| around(&edit(case, e)));
    let without = |text: &str| text.replace(GONE, "");
    for (deleter, removed, added) in [
        ("remover", without(&removed), added.clone()),
        ("adder", removed.clone(), without(&added)),
    ] {
        let case = Case {
            name: case.name,
            base: &base,
            remove: (&base, &removed),
            add: (&base, &added),
        };
        for (lang, path) in LANGS.into_iter().zip(["x.ts", "x.tsx", "x.js"]) {
            for v in versions(&case, lang) {
                let report = merge_files_report(
                    Path::new(path),
                    &v.base,
                    &v.ours,
                    &v.theirs,
                    &MergeOptions::default(),
                )
                .expect("merges");
                let what = format!(
                    "{} in {path}, {:?} removes, the {deleter} deletes",
                    case.name, v.remover
                );
                see(&v, report, &what);
            }
        }
    }
}

fn assert_stays_gits(case: &Case, head: &str, tail: &str) {
    merge_around(case, head, tail, |v, report, what| {
        let git = MergeOutcome::Clean(v.merged.clone());
        assert_eq!(report.outcome, git, "{what}");
    });
}

/// The spare blank line keeps the deletion and the code's edits apart.
fn gone_before() -> String {
    format!("{GONE}\n")
}

#[test]
fn a_break_folded_into_a_deleted_definition_conflicts() {
    for (case, declared, used) in [
        (BLOCK, "const y = g();", "five(x);"),
        (LOOP, "const w of a", "five(v);"),
        (CATCH, "catch (err)", "five(e);"),
    ] {
        merge_around(&case, &gone_before(), "", |_, report, what| {
            let MergeOutcome::Conflict { merged, .. } = &report.outcome else {
                panic!("{what}: {report:?}");
            };
            assert!(merged.contains(declared), "{what}\n{merged}");
            assert!(merged.contains(used), "{what}\n{merged}");
            assert_eq!(report.strategy, MergeStrategy::Entity, "{what}");
            assert_eq!(report.breaks, 1, "{what}");
            assert!(!report.refused_clean, "{what}");
            assert_eq!(report.line_conflicts, Some(0), "{what}");
        });
    }
}

#[test]
fn without_a_break_the_same_merge_stays_gits() {
    for case in [BLOCK, LOOP, CATCH] {
        let case = Case {
            add: ("  four();\n", "  four();\n  five();\n"),
            ..case
        };
        assert_stays_gits(&case, &gone_before(), "");
    }
}

#[test]
fn a_break_outside_the_deleted_unit_stays_gits() {
    let after = format!("\n{GONE}");
    let kept_between = format!("{GONE}function keep() {{\n  return 1;\n}}\n\n");
    for case in [BLOCK, LOOP, CATCH] {
        for (head, tail) in [("", ""), ("", after.as_str()), (&kept_between, "")] {
            assert_stays_gits(&case, head, tail);
        }
    }
}

#[test]
fn a_lost_parameter_loop_or_catch_variable_is_reported() {
    for (case, symbol) in [(PARAM, "b"), (LOOP, "v"), (CATCH, "e")] {
        assert_found(&case, &LANGS, &[symbol]);
    }
}

#[test]
fn every_parameter_pattern_is_seen() {
    let report = |params: &str, langs: &[Language]| {
        let head = format!("f{params}");
        let base = PARAM.base.replace("f(a, b)", &head);
        let case = Case {
            name: params,
            base: &base,
            remove: (&head, "f(a)"),
            ..PARAM
        };
        assert_found(&case, langs, &["b"]);
    };
    for params in [
        "(a, b = 1)",
        "({ a, b })",
        "({ a, b = 1 })",
        "({ a, c: b })",
        "([a, b])",
        "(a, ...b)",
        "({ a, ...b })",
        "(a, { c: { d: [b = 2] } } = {})",
    ] {
        report(params, &LANGS);
    }
    for params in ["(a: A, b?: B)", "(a: A, b: B = 1)"] {
        report(params, &TS);
    }
}

#[test]
fn every_function_form_is_seen() {
    let body = "\n  one();\n  two();\n  three();\n  four();\n  return 1;\n}";
    for (head, without, tail) in [
        ("const f = (a, b) => {", "const f = (a) => {", ";\n"),
        ("const f = b => {", "const f = () => {", ";\n"),
        (
            "const f = function (a, b) {",
            "const f = function (a) {",
            ";\n",
        ),
        ("function* f(a, b) {", "function* f(a) {", "\n"),
        ("class C {\n  m(a, b) {", "class C {\n  m(a) {", "\n}\n"),
        (
            "const o = {\n  m(a, b) {",
            "const o = {\n  m(a) {",
            "\n};\n",
        ),
    ] {
        let base = format!("{head}{body}{tail}");
        let case = Case {
            name: head,
            base: &base,
            remove: (head, without),
            add: ("return 1;", "return b;"),
        };
        assert_found(&case, &LANGS, &["b"]);
    }
}

#[test]
fn every_loop_and_catch_form_is_seen() {
    for (from, to) in [
        ("let v of", "let w of"),
        ("const v in", "const w in"),
        ("const [v] of", "const [w] of"),
        ("const { v } of", "const { w } of"),
    ] {
        let base = LOOP.base.replace("const v of", from);
        let remove = [(from, "v"), (to, "w")].map(|(h, n)| format!("{h} a) {{\n  one({n});"));
        let case = Case {
            name: from,
            base: &base,
            remove: (&remove[0], &remove[1]),
            ..LOOP
        };
        assert_found(&case, &LANGS, &["v"]);
    }
    let base = CATCH.base.replace("(e) {", "({ e }) {");
    let case = Case {
        name: "destructured catch",
        base: &base,
        remove: ("({ e }) {\n  one(e);", "({ err }) {\n  one(err);"),
        ..CATCH
    };
    assert_found(&case, &LANGS, &["e"]);
    // A `var` outlives its loop.
    let case = Case {
        name: "var after the loop",
        base: "for (var v of a) {\n  one(v);\n}\ntwo();\nthree();\nfour();\n",
        remove: ("var v of a) {\n  one(v);", "var w of a) {\n  one(w);"),
        add: ("four();\n", "four();\nfive(v);\n"),
    };
    assert_found(&case, &LANGS, &["v"]);
}

#[test]
fn the_same_name_in_another_scope_does_not_hide_the_break() {
    for (case, head, symbol) in [
        (PARAM, "function h(b) {\n  return b;\n}\n\n", "b"),
        (LOOP, "for (const v of c) six(v);\n\n", "v"),
        (CATCH, "try { c(); } catch (e) { six(e); }\n\n", "e"),
    ] {
        let base = format!("{head}{}", case.base);
        assert_found(
            &Case {
                base: &base,
                ..case
            },
            &LANGS,
            &[symbol],
        );
    }
}

/// The remover declares the name anew, in another form and function.
#[test]
fn another_form_does_not_make_up_for_the_lost_one() {
    let case = Case {
        name: "local to parameter",
        base: REMOVED.base,
        remove: (
            "function f() {\n  const x = g();\n",
            "function h(x) { return x; }\nfunction f() {\n",
        ),
        add: REMOVED.add,
    };
    assert_found(&case, &LANGS, &["x"]);
    let case = Case {
        name: "parameter to local",
        remove: (
            "function f(a, b) {",
            "function h() { const b = 1; return b; }\nfunction f(a) {",
        ),
        ..PARAM
    };
    assert_found(&case, &LANGS, &["b"]);
}

#[test]
fn a_parameter_or_loop_name_that_still_resolves_is_not_reported() {
    let f = PARAM.base;
    let outer = format!("function o(b) {{\n{f}  return f;\n}}\n");
    let import = format!("import b from \"m\";\n\n{f}");
    let top = format!("const b = 1;\n\n{f}");
    let global = f.replace("(a, b)", "(a, fetch)");
    for case in [
        Case {
            name: "outer parameter",
            base: &outer,
            ..PARAM
        },
        Case {
            name: "import",
            base: &import,
            ..PARAM
        },
        Case {
            name: "top-level const",
            base: &top,
            ..PARAM
        },
        Case {
            name: "parameter made a local",
            remove: ("f(a, b) {\n", "f(a) {\n  const b = g();\n"),
            ..PARAM
        },
        Case {
            name: "ambient name the remover reads",
            remove: ("f(a, b) {\n  one(a);", "f(a) {\n  one(b);"),
            ..PARAM
        },
        Case {
            name: "global",
            base: &global,
            remove: ("(a, fetch)", "(a)"),
            add: ("return a;", "return fetch(a);"),
        },
        Case {
            name: "loop that assigns",
            base: "let v, w;\nfor (v of a) {\n  one();\n  two();\n  three();\n  four();\n}\n",
            remove: ("(v of a)", "(w of a)"),
            ..LOOP
        },
    ] {
        assert_found(&case, &LANGS, &[]);
    }
}

#[test]
fn an_added_use_a_nested_scope_binds_is_not_reported() {
    for (case, from, add) in [
        (PARAM, "return a;", "return a.map(b => b);"),
        (PARAM, "return a;", "return a.map(({ b }) => b);"),
        (
            LOOP,
            "  four();\n",
            "  four();\n  for (const v of c) five(v);\n",
        ),
        (
            CATCH,
            "  four();\n",
            "  four();\n  try { a(); } catch (e) { five(e); }\n",
        ),
    ] {
        let case = Case {
            name: add,
            add: (from, add),
            ..case
        };
        assert_found(&case, &LANGS, &[]);
    }
}

/// [`MOVED`] with another head: `from` is what stands before `one(n);` in
/// base, and `to` what the mover makes of it.
fn assert_moved(from: &str, to: &str, symbols: &[&str]) {
    let base = MOVED.base.replace(MOVED.remove.0, from);
    let case = Case {
        name: to,
        base: &base,
        remove: (from, to),
        ..MOVED
    };
    assert_found(&case, &LANGS, symbols);
}

#[test]
fn a_local_moved_into_a_narrower_scope_is_reported() {
    assert_found(&MOVED, &LANGS, &["n"]);
    for (from, to) in [
        ("  let n = 1;\n  if (a) {\n", "  if (a) {\n    let n = 1;\n"),
        (
            "  const { n } = g();\n  if (a) {\n",
            "  if (a) {\n    const { n } = g();\n",
        ),
        ("  const n = 1;\n  {\n", "  {\n    const n = 1;\n"),
        (
            "  const n = 1;\n  try { six(); } finally {\n",
            "  try { six(); } finally {\n    const n = 1;\n",
        ),
        (
            "  const n = 1;\n  switch (a) {\n    case 1:\n",
            "  switch (a) {\n    case 1:\n    const n = 1;\n",
        ),
        (
            "  const n = 1;\n  const h = () => {\n",
            "  const h = () => {\n    const n = 1;\n",
        ),
        (
            "  let n = 0;\n  for (; n < 3; n++) {\n",
            "  for (let n = 0; n < 3; n++) {\n",
        ),
        (
            "  var n = 1;\n  function h() {\n",
            "  function h() {\n    var n = 1;\n",
        ),
        // The `var` was the whole function's.
        (
            "  if (a) {\n    var n = 1;\n",
            "  if (a) {\n    const n = 1;\n",
        ),
        // A function in the declaration doesn't change the scope of the rest.
        (
            "  var h = () => { const b = 1; }, n = 1;\n  if (a) {\n",
            "  var h = () => { const b = 1; };\n  if (a) {\n    let n = 1;\n",
        ),
    ] {
        assert_moved(from, to, &["n"]);
    }
}

#[test]
fn a_local_moved_in_a_try_block_is_reported() {
    let case = Case {
        name: "try",
        base: "function f() {\n  const n = 1;\n  try {\n    one(n);\n    two();\n  } catch {}\n  four();\n  five();\n  six(\"end\");\n}\n",
        remove: ("  const n = 1;\n  try {\n", "  try {\n    const n = 1;\n"),
        ..MOVED
    };
    assert_found(&case, &LANGS, &["n"]);
}

#[test]
fn a_moved_local_is_reported_beside_another_function_and_at_top_level() {
    let base = format!(
        "function h() {{\n  const n = 2;\n  return n;\n}}\n\n{}",
        MOVED.base
    );
    assert_found(
        &Case {
            name: "another function's own local",
            base: &base,
            ..MOVED
        },
        &LANGS,
        &["n"],
    );
    let base = MOVED
        .base
        .replace("function f(a) {\n", "")
        .replace("(\"end\");\n}\n", "(\"end\");\n");
    assert_found(
        &Case {
            name: "top level",
            base: &base,
            ..MOVED
        },
        &LANGS,
        &["n"],
    );
}

#[test]
fn a_var_moved_into_a_block_is_not_reported() {
    for (from, to) in [
        ("  var n = 1;\n  if (a) {\n", "  if (a) {\n    var n = 1;\n"),
        (
            "  const n = 1;\n  if (a) {\n",
            "  if (a) {\n    var n = 1;\n",
        ),
        (
            "  var n = 0;\n  for (; n < 3; n++) {\n",
            "  for (var n = 0; n < 3; n++) {\n",
        ),
    ] {
        assert_moved(from, to, &[]);
    }
}

#[test]
fn a_moved_local_an_outer_binding_replaces_is_not_reported() {
    let f = MOVED.base;
    for (name, base) in [
        ("top-level const", format!("const n = 0;\n\n{f}")),
        (
            "outer parameter",
            format!("function o(n) {{\n{f}  return f;\n}}\n"),
        ),
        (
            "own parameter",
            f.replace("f(a) {\n", "f(a, n) {\n  {\n") + "}\n",
        ),
        ("import", format!("import {{ n }} from \"m\";\n\n{f}")),
    ] {
        assert_found(
            &Case {
                name,
                base: &base,
                ..MOVED
            },
            &LANGS,
            &[],
        );
    }
}

#[test]
fn a_use_the_moved_local_does_not_break_is_not_reported() {
    for add in [
        ("    three();\n", "    three();\n    six(n);\n"),
        ("(\"end\")", "([1].map(n => n))"),
        ("(\"end\")", "(typeof n)"),
    ] {
        let case = Case {
            name: add.1,
            add,
            ..MOVED
        };
        assert_found(&case, &LANGS, &[]);
    }
}

#[test]
fn check_merge_says_the_local_was_moved() {
    for v in versions(&MOVED, Language::TypeScript) {
        let found = breaks(check_merge(&[FileVersions {
            path: "x.ts",
            base: &v.base,
            ours: &v.ours,
            theirs: &v.theirs,
            merged: &v.merged,
        }]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("x.ts"));
        assert_eq!(found[0].side, Some(v.remover));
        let (by, other) = match v.remover {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        assert_eq!(
            found[0].message,
            format!("the local `n` was moved into a narrower scope by {by}, but the merged code still uses it outside that scope where {other} did")
        );
    }
}

/// A case whose first scope opens with `head` and holds `decl`, and whose
/// second one follows `between`: the mover takes `decl` and its use there.
fn assert_sibling(head: &str, decl: &str, between: &str, tail: &str, symbols: &[&str]) {
    let (stay, code) = ("two();\nthree();\nfour();\n", format!("{decl}\none(n);\n"));
    let base = format!("{head}{code}{stay}{between}five();\nsix();\n{tail}");
    let moved = format!("{head}{stay}{between}{code}five();\nsix();\n{tail}");
    let case = Case {
        name: &moved,
        base: &base,
        remove: (&base, &moved),
        add: ("three();\n", "three();\nseven(n);\n"),
    };
    assert_found(&case, &LANGS, symbols);
}

#[test]
fn a_local_moved_between_scopes_of_equal_depth_is_reported() {
    assert_found(&SIBLING, &LANGS, &["n"]);
    let decl = "const n = 1;";
    for (head, decl, between, tail) in [
        ("function f() {\n{\n", decl, "}\n{\n", "}\n}\n"),
        ("try {\n", decl, "} finally {\n", "}\n"),
        ("const g = () => {\n", decl, "};\nconst h = () => {\n", "};\n"),
        ("function g() {\n", decl, "}\nfunction h() {\n", "}\n"),
        ("function g() {\n", "var n = 1;", "}\nfunction h() {\n", "}\n"),
        ("if (a) {\n", "let n = 1;", "} else {\n", "}\n"),
        ("if (a) {\n", "const { n } = g();", "} else {\n", "}\n"),
    ] {
        assert_sibling(head, decl, between, tail, &["n"]);
    }
}

#[test]
fn a_block_split_between_a_local_and_its_new_use_is_reported() {
    let case = Case {
        name: "block split",
        remove: ("    two();\n", "  }\n  if (b) {\n    two();\n"),
        add: ("    four();\n", "    four();\n    seven(n);\n"),
        ..SIBLING
    };
    assert_found(&case, &LANGS, &["n"]);
}

#[test]
fn a_new_local_of_equal_depth_does_not_make_up_for_a_lost_one() {
    let case = Case {
        name: "made up for elsewhere",
        base: RENAMED.base,
        remove: (
            "function f() {\n  const x = g();\n  one(x);\n",
            "function h() {\n  const x = 2;\n  return x;\n}\nfunction f() {\n",
        ),
        add: RENAMED.add,
    };
    assert_found(&case, &LANGS, &["x"]);
}

#[test]
fn the_side_that_moved_the_local_is_named_whatever_it_adds() {
    // The mover adds a use too, and the adder repeats a line of base.
    let to = format!("{}    eight(n);\n", SIBLING.remove.1);
    let case = Case {
        name: "both add a use",
        remove: (SIBLING.remove.0, &to),
        add: ("    three();\n", "    three();\n    one(n);\n"),
        ..SIBLING
    };
    assert_found(&case, &LANGS, &["n"]);
}

#[test]
fn a_var_moved_between_blocks_of_a_function_is_not_reported() {
    let (head, between, tail) = ("function f(a) {\nif (a) {\n", "} else {\n", "}\n}\n");
    assert_sibling(head, "var n = 1;", between, tail, &[]);
    assert_sibling(head, "let n = 1;", between, tail, &["n"]);
}

#[test]
fn a_use_an_outer_binding_replaces_after_a_sibling_move_is_not_reported() {
    let f = SIBLING.base;
    for (name, base) in [
        (
            "outer local",
            format!("function o() {{\n  const n = 0;\n{f}  return f;\n}}\n"),
        ),
        ("own parameter", f.replace("f(a)", "f(a, n)")),
        ("import", format!("import {{ n }} from \"m\";\n\n{f}")),
    ] {
        let case = Case {
            name,
            base: &base,
            ..SIBLING
        };
        assert_found(&case, &LANGS, &[]);
    }
}

#[test]
fn a_use_a_sibling_move_does_not_break_is_not_reported() {
    for add in [
        ("    three();\n", "    three();\n    seven(typeof n);\n"),
        // In the block the local moved to, with the adder's own declaration.
        (
            "    six();\n",
            "    six();\n    {\n      const n = 2;\n      seven(n);\n    }\n",
        ),
    ] {
        let case = Case {
            name: add.1,
            add,
            ..SIBLING
        };
        assert_found(&case, &LANGS, &[]);
    }
}

#[test]
fn a_read_unbound_before_a_sibling_move_is_not_reported() {
    // In base.
    let base = format!("function h() {{\n  return n;\n}}\n\n{}", SIBLING.base);
    let case = Case {
        name: "in base",
        base: &base,
        ..SIBLING
    };
    assert_found(&case, &LANGS, &[]);
    // On the mover's side, then on the adder's.
    let to = format!("    nine(n);\n{}", SIBLING.remove.1);
    let case = Case {
        name: "on the mover's side",
        remove: (SIBLING.remove.0, &to),
        ..SIBLING
    };
    assert_found(&case, &LANGS, &[]);
    let add = "    three();\n    seven(n);\n    four();\n  } else {\n    five();\n    six(n);\n";
    let case = Case {
        name: "on the adder's side",
        add: (
            "    three();\n    four();\n  } else {\n    five();\n    six();\n",
            add,
        ),
        ..SIBLING
    };
    for lang in LANGS {
        let (ours, theirs) = (edit(&case, case.remove), edit(&case, case.add));
        // Git conflicts here, so this is the merge someone made by hand.
        let merged = ours
            .replace("    three();\n", "    three();\n    seven(n);\n")
            .replace("six();", "six(n);");
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            assert_eq!(breaks(check(lang, case.base, o, t, &merged)), []);
        }
    }
}

#[test]
fn the_same_sibling_move_on_both_sides_is_not_reported() {
    let moved = edit(&SIBLING, SIBLING.remove);
    let ours = moved.replace("    three();\n", "    three();\n    ten();\n");
    let theirs = moved.replace("    six();\n", "    six();\n    eleven();\n");
    for lang in LANGS {
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            let merged = merge_lines(SIBLING.base, o, t, &Labels::default());
            assert!(merged.is_clean(), "{}", merged.text);
            assert_eq!(breaks(check(lang, SIBLING.base, o, t, &merged.text)), []);
        }
    }
}

#[test]
fn check_merge_says_the_scope_of_the_local_was_changed() {
    for v in versions(&SIBLING, Language::TypeScript) {
        let found = breaks(check_merge(&[FileVersions {
            path: "x.ts",
            base: &v.base,
            ours: &v.ours,
            theirs: &v.theirs,
            merged: &v.merged,
        }]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("x.ts"));
        assert_eq!(found[0].side, Some(v.remover));
        let (by, other) = match v.remover {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        assert_eq!(
            found[0].message,
            format!("the scope of the local `n` was changed by {by}, but the merged code still uses it outside that scope where {other} did")
        );
    }
}
