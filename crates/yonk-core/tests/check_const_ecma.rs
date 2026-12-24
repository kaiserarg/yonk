//! A TS/JS variable one side makes `const` while the other adds a write to
//! it: git merges it clean and the result does not build, or throws at run
//! time (bead yonk-54ifs). Every case runs in both side orders.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const LANGS: [Language; 3] = [Language::TypeScript, Language::Tsx, Language::JavaScript];
const TYPED: [Language; 2] = [Language::TypeScript, Language::Tsx];
const JS: [Language; 1] = [Language::JavaScript];

/// `make` and `add` are the edits of the two sides: text of `base` and what
/// replaces it.
#[derive(Clone, Copy, Debug)]
struct Case<'a> {
    base: &'a str,
    make: (&'a str, &'a str),
    add: (&'a str, &'a str),
}

/// The bead's own case.
const BEAD: Case = Case {
    base: "export function f(n: number) {
  let total = n * 2;
  if (n > 3) {
    console.log(n);
  }

  for (const i of [1, 2]) {
    console.log(i);
  }

  return total;
}
",
    make: ("let total", "const total"),
    add: ("  }\n\n  return total;", "  }\n  total += 1;\n  return total;"),
};

/// The same in plain JavaScript, with room for other code at `here();`.
const PLAIN: Case = Case {
    base: "function f(o, xs) {
  let total = g();
  one();
  two();
  three();
  here();
  four();
  return total;
}
",
    make: ("let total", "const total"),
    add: ("here();", "total += 1;"),
};

/// [`PLAIN`] with `code` added.
fn adding(code: &str) -> Case<'_> {
    Case {
        add: ("here();", code),
        ..PLAIN
    }
}

/// One side order of a case: its texts, and the side that makes the `const`.
struct Versions {
    base: String,
    ours: String,
    theirs: String,
    merged: String,
    maker: MergeSide,
}

fn edit(base: &str, (from, to): (&str, &str)) -> String {
    assert_eq!(base.matches(from).count(), 1, "{from}\n{base}");
    base.replace(from, to)
}

/// The case merged as git does it, in both side orders.
fn versions(case: &Case, lang: Language) -> [Versions; 2] {
    let (made, added) = (edit(case.base, case.make), edit(case.base, case.add));
    [
        (&made, &added, MergeSide::Ours),
        (&added, &made, MergeSide::Theirs),
    ]
    .map(|(ours, theirs, maker)| {
        let merged = merge_lines(case.base, ours, theirs, &Labels::default());
        assert!(merged.is_clean(), "{}", merged.text);
        for text in [case.base, ours, theirs, &merged.text] {
            // A syntax error would silence the check, and so prove nothing.
            let parsed = parse_entities(lang, text);
            assert!(parsed.is_ok(), "{lang:?}: {parsed:?}\n{text}");
        }
        Versions {
            base: case.base.to_string(),
            ours: ours.clone(),
            theirs: theirs.clone(),
            merged: merged.text,
            maker,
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

/// One finding, about `name` and quoting `write`.
fn assert_found(case: &Case, langs: &[Language], name: &str, write: &str) {
    for &lang in langs {
        for v in versions(case, lang) {
            let found = breaks(check(lang, &v.base, &v.ours, &v.theirs, &v.merged));
            let (by, other) = match v.maker {
                MergeSide::Ours => ("ours", "theirs"),
                MergeSide::Theirs => ("theirs", "ours"),
            };
            let want = Finding {
                path: None,
                kind: FindingKind::MissingField,
                symbol: name.to_string(),
                side: Some(v.maker),
                message: format!("{by} made `{name}` a `const`, but {other} added `{write}`"),
            };
            assert_eq!(found, [want], "{lang:?}\n{}", v.merged);
        }
    }
}

fn assert_silent(case: &Case, langs: &[Language]) {
    for &lang in langs {
        for v in versions(case, lang) {
            let found = breaks(check(lang, &v.base, &v.ours, &v.theirs, &v.merged));
            assert_eq!(found, [], "{lang:?}\n{}", v.merged);
        }
    }
}

#[test]
fn the_beads_case_is_reported_once() {
    assert_found(&BEAD, &TYPED, "total", "total += 1");
}

/// `yonk check` exits 2 on any finding that is not `BothEdited`.
#[test]
fn check_merge_names_the_file() {
    for v in versions(&BEAD, Language::TypeScript) {
        let found = breaks(check_merge(&[FileVersions {
            path: "a.ts",
            base: &v.base,
            ours: &v.ours,
            theirs: &v.theirs,
            merged: &v.merged,
        }]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("a.ts"));
    }
}

#[test]
fn every_form_of_write_is_seen() {
    for (code, write) in [
        ("total = 1;", "total = 1"),
        ("total += 1;", "total += 1"),
        ("total ??= 1;", "total ??= 1"),
        ("total++;", "total++"),
        ("--total;", "--total"),
        ("(total) = 1;", "(total) = 1"),
        ("[total] = xs;", "[total] = xs"),
        ("[, ...total] = xs;", "[, ...total] = xs"),
        ("({ total } = o);", "{ total } = o"),
        ("({ total = 2 } = o);", "{ total = 2 } = o"),
        ("({ a: [total] } = o);", "{ a: [total] } = o"),
        ("for (total of xs) {\n    one();\n  }", "for (total of xs)"),
        ("for (total in o) one();", "for (total in o)"),
        ("xs.map((x) => (total += x));", "total += x"),
        ("if (o) {\n    total = 1;\n  }", "total = 1"),
        ("total =\n    1 +\n    2;", "total = 1 + 2"),
        // Two writes, one finding.
        ("total = 1;\n  total = 2;", "total = 1"),
    ] {
        assert_found(&adding(code), &LANGS, "total", write);
    }
    assert_found(&adding("total!++;"), &TYPED, "total", "total!++");
}

#[test]
fn every_form_of_declaration_is_seen() {
    for (from, to) in [
        ("let total = g();", "const total = g();"),
        ("var total = g();", "const total = g();"),
        ("let { total } = g();", "const { total } = g();"),
        ("let { a: [total = 1] } = g();", "const { a: [total = 1] } = g();"),
        ("let a = 1, total = g();", "const a = 1, total = g();"),
    ] {
        let base = PLAIN.base.replace("let total = g();", from);
        let case = Case {
            base: &base,
            make: (from, to),
            ..PLAIN
        };
        assert_found(&case, &LANGS, "total", "total += 1");
    }
}

#[test]
fn a_top_level_variable_is_seen() {
    let case = Case {
        base: "let total = 0;\n\nexport function f() {\n  one();\n  here();\n  two();\n}\n",
        ..PLAIN
    };
    assert_found(&case, &LANGS, "total", "total += 1");
}

#[test]
fn a_loop_variable_is_seen() {
    for kind in ["let", "var"] {
        let head = format!("for ({kind} total of xs)");
        let base = format!(
            "function f(xs) {{\n  {head} {{\n    one(total);\n    two();\n    three();\n    here();\n    four();\n  }}\n}}\n"
        );
        let case = Case {
            base: &base,
            make: (&head, "for (const total of xs)"),
            add: PLAIN.add,
        };
        assert_found(&case, &LANGS, "total", "total += 1");
    }
}

/// The parameters of a type or a signature bind nothing around it.
#[test]
fn a_parameter_of_a_type_does_not_hide_a_write() {
    let base = PLAIN.base.replace(
        "one();",
        "let cb: (total: number) => void;\n  type T = { m(total: number): void; new (total: number): T };",
    );
    let case = Case {
        base: &base,
        ..PLAIN
    };
    assert_found(&case, &TYPED, "total", "total += 1");
}

#[test]
fn a_change_of_a_property_or_an_element_is_fine() {
    for code in [
        "total.x = 1;",
        "total.x += 1;",
        "total[0]++;",
        "[total.x, total[1]] = xs;",
        "({ a: total.x } = o);",
        "for (total.x of xs) one();",
        "delete total.x;",
        "one(total);",
        "({ total: o } = xs);",
        "({ [total]: o } = xs);",
        "[o = total] = xs;",
    ] {
        assert_silent(&adding(code), &LANGS);
    }
}

#[test]
fn an_inner_variable_of_the_same_name_is_fine() {
    for code in [
        "if (o) {\n    let total = 1;\n    total += 1;\n  }",
        "if (o) {\n    total1();\n    var x = 1;\n    let total;\n    total = 1;\n  }",
        "for (let total = 0; total < 3; total++) one();",
        "for (let total of xs) total++;",
        "xs.map((total) => total++);",
        "xs.map(total => total++);",
        "xs.map(({ a: [total] }) => (total = 1));",
        "xs.map(function (total = 1, ...rest) {\n    total = 2;\n  });",
        "xs.map(function total() {\n    total = 2;\n  });",
        "xs.map(function () {\n    total = 2;\n    if (o) {\n      var total;\n    }\n  });",
        "xs.map(function () {\n    for (var total of xs) one();\n    total = 2;\n  });",
        "try {\n    one();\n  } catch (total) {\n    total = 1;\n  }",
        "if (o) {\n    function total() {}\n    total = 1;\n  }",
        "if (o) {\n    class total {}\n    total = 1;\n  }",
        "switch (o) {\n    case 1:\n      let total = 1;\n      total = 2;\n  }",
        "({ m(total) {\n    total = 1;\n  } });",
    ] {
        assert_silent(&adding(code), &LANGS);
    }
}

#[test]
fn destructuring_that_declares_is_fine() {
    for code in [
        "if (o) {\n    const { total } = o;\n    one(total);\n  }",
        "if (o) {\n    let [total] = xs;\n    total = 1;\n  }",
        "if (o) {\n    let { a: { total = 1 } } = o;\n    total++;\n  }",
        "for (const { total } of xs) one(total);",
    ] {
        assert_silent(&adding(code), &LANGS);
    }
}

#[test]
fn a_variable_that_stays_mutable_is_fine() {
    let base = format!(
        "{}\nfunction h() {{\n  let total = 1;\n  five();\n  there();\n  six();\n  return total;\n}}\n",
        PLAIN.base
    );
    let case = Case {
        base: &base,
        make: ("let total = g()", "const total = g()"),
        add: ("there();", "total += 1;"),
    };
    assert_silent(&case, &LANGS);
}

/// Something not seen here may bind the name.
#[test]
fn a_write_that_may_be_of_something_else_is_fine() {
    let with = adding("with (o) {\n    total = 1;\n  }");
    assert_silent(&with, &JS);
    let namespace = Case {
        base: "let total = 0;\n\nnamespace N {\n  one();\n  here();\n  two();\n}\n",
        ..PLAIN
    };
    assert_silent(&namespace, &TYPED);
}

fn assert_no_break(base: &str, ours: &str, theirs: &str, merged: &str) {
    for (ours, theirs) in [(ours, theirs), (theirs, ours)] {
        for lang in LANGS {
            let found = breaks(check(lang, base, ours, theirs, merged));
            assert_eq!(found, [], "{lang:?}\n{merged}");
        }
    }
}

#[test]
fn a_change_of_one_side_only_is_fine() {
    let base = PLAIN.base;
    let made = edit(base, PLAIN.make);
    let added = edit(base, PLAIN.add);
    let both = edit(&made, PLAIN.add);
    let other = edit(base, ("four();", "five();"));
    for side in [&made, &added, &both] {
        assert_no_break(base, side, base, side);
        // The other side changes something else.
        let merged = edit(side, ("four();", "five();"));
        assert_no_break(base, side, &other, &merged);
    }
    // Both sides made it `const`, or both added the write.
    assert_no_break(base, &made, &edit(&made, ("four();", "five();")), &made);
    assert_no_break(base, &added, &edit(&added, ("four();", "five();")), &added);
}

#[test]
fn a_write_broken_before_the_merge_is_fine() {
    // Another function of base, or of one side, already writes its `const`.
    let broken = "\nfunction h() {\n  const total = 1;\n  total = 2;\n}\n";
    let base = format!("{}{broken}", PLAIN.base);
    assert_silent(
        &Case {
            base: &base,
            make: ("let total", "const total"),
            ..PLAIN
        },
        &LANGS,
    );
    let made = edit(PLAIN.base, PLAIN.make) + broken;
    let added = edit(PLAIN.base, PLAIN.add);
    let merged = edit(&made, PLAIN.add);
    assert_no_break(PLAIN.base, &made, &added, &merged);
}

#[test]
fn a_merge_with_conflict_markers_is_not_read() {
    for v in versions(&PLAIN, Language::TypeScript) {
        let merged = format!(
            "{}<<<<<<< ours\none();\n=======\ntwo();\n>>>>>>> theirs\n",
            v.merged
        );
        let found = check(Language::TypeScript, &v.base, &v.ours, &v.theirs, &merged);
        assert_eq!(breaks(found), []);
    }
}

#[test]
fn a_long_or_non_ascii_write_is_cut_between_characters() {
    let long = format!("total = \"{}\";", "é😀".repeat(5000));
    let shown = format!("total = \"{}é...", "é😀".repeat(25));
    assert_found(&adding(&long), &LANGS, "total", &shown);

    let base = PLAIN.base.replace("total", "größe");
    let case = Case {
        base: &base,
        make: ("let größe", "const größe"),
        add: ("here();", "größe = \"ü\";"),
    };
    assert_found(&case, &LANGS, "größe", "größe = \"ü\"");
}
