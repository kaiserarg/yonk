//! A key both sides add to one Python dict inside a function, on different
//! lines: git merges it clean and Python keeps only the last value (bead
//! yonk-1lp83.41). Every case runs in both side orders.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// `text` has `{1}` and `{2}`, each alone on a line. Ours puts `ours` in the
/// place of `{1}` and theirs puts `theirs` in the place of `{2}`; a mark not
/// replaced goes away with its line.
struct Case {
    name: &'static str,
    text: &'static str,
    ours: &'static str,
    theirs: &'static str,
}

const RETURN: Case = Case {
    name: "return",
    text: "def f():\n    return {\n{1}\n        'b': 1,\n        'c': 2,\n        'd': 3,\n{2}\n    }\n",
    ours: "        \"n\": \"n1\",",
    theirs: "        \"n\": \"n9\",",
};

/// [`RETURN`] with these two entries.
const fn entries(name: &'static str, ours: &'static str, theirs: &'static str) -> Case {
    Case {
        name,
        ours,
        theirs,
        ..RETURN
    }
}

/// [`RETURN`] with this text.
const fn text(name: &'static str, text: &'static str) -> Case {
    Case {
        name,
        text,
        ..RETURN
    }
}

fn fill(text: &str, one: &str, two: &str) -> String {
    let line = |s: &str| match s {
        "" => String::new(),
        s => format!("{s}\n"),
    };
    text.replace("{1}\n", &line(one))
        .replace("{2}\n", &line(two))
}

/// `[base, ours, theirs, merged]`, merged as git does it, in both side orders.
fn versions(case: &Case) -> [[String; 4]; 2] {
    let base = fill(case.text, "", "");
    let ours = fill(case.text, case.ours, "");
    let theirs = fill(case.text, "", case.theirs);
    [(&ours, &theirs), (&theirs, &ours)].map(|(o, t)| {
        let merged = merge_lines(&base, o, t, &Labels::default());
        assert!(merged.is_clean(), "{}: {}", case.name, merged.text);
        let all = [base.clone(), o.clone(), t.clone(), merged.text];
        for text in &all {
            let parsed = parse_entities(Language::Python, text);
            assert!(parsed.is_ok(), "{}: {parsed:?}\n{text}", case.name);
        }
        all
    })
}

fn duplicates(found: Vec<Finding>) -> Vec<Finding> {
    found
        .into_iter()
        .filter(|f| f.kind == FindingKind::DuplicateDefinition)
        .collect()
}

fn assert_symbols(case: &Case, want: &[&str]) {
    for [base, ours, theirs, merged] in versions(case) {
        let found = duplicates(check(Language::Python, &base, &ours, &theirs, &merged));
        let got: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
        assert_eq!(got, want, "{}: {found:?}\n{merged}", case.name);
    }
}

fn assert_silent(cases: &[Case]) {
    for case in cases {
        assert_symbols(case, &[]);
    }
}

#[test]
fn the_smallest_case_names_the_key_and_its_lines() {
    let case = text(
        "bead",
        "def f():\n    return {\n{1}\n        \"b\": \"b\",\n        \"c\": \"c\",\n        \"d\": \"d\",\n        \"e\": \"e\",\n{2}\n    }\n",
    );
    for [base, ours, theirs, merged] in versions(&case) {
        let found = duplicates(check_merge(&[FileVersions {
            path: "a.py",
            base: &base,
            ours: &ours,
            theirs: &theirs,
            merged: &merged,
        }]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("a.py"));
        assert_eq!(found[0].symbol, "n");
        assert_eq!(
            found[0].message,
            "line 8 of the merged file repeats the key `n` of one dict (first on line 3); Python keeps only the last value"
        );
    }
}

#[test]
fn a_key_is_reported_wherever_the_dict_is() {
    let cases = [
        RETURN,
        text(
            "assignment",
            "def f():\n    x = {\n{1}\n        'b': 1,\n        'c': 2,\n{2}\n    }\n    return x\n",
        ),
        text(
            "call argument",
            "def f():\n    g({\n{1}\n        'b': 1,\n        'c': 2,\n{2}\n    })\n",
        ),
        text(
            "method",
            "class A:\n    def f(self):\n        return {\n{1}\n        'b': 1,\n        'c': 2,\n{2}\n        }\n",
        ),
        text(
            "async def",
            "async def f():\n    return {\n{1}\n        'b': 1,\n        'c': 2,\n{2}\n    }\n",
        ),
        text(
            "nested def",
            "def f():\n    def g():\n        return {\n{1}\n        'b': 1,\n        'c': 2,\n{2}\n        }\n    return g\n",
        ),
        text(
            "after a nested def",
            "def f():\n    def g():\n        pass\n    return {\n{1}\n        'b': 1,\n        'c': 2,\n{2}\n    }\n",
        ),
        text(
            "nested dict",
            "def f():\n    return {'a': {\n{1}\n        'b': 1,\n        'c': 2,\n{2}\n    }, 'z': 1}\n",
        ),
        text(
            "beside a spread",
            "def f(x):\n    return {\n{1}\n        'b': 1,\n        **x,\n        'c': 2,\n{2}\n    }\n",
        ),
    ];
    for case in &cases {
        assert_symbols(case, &["n"]);
    }
}

#[test]
fn keys_are_equal_as_in_python() {
    // The symbol is the last key as written, a string without its quotes.
    let cases = [
        (entries("quotes", "        \"n\": 1,", "        'n': 2,"), "n"),
        (entries("triple", "        \"n\": 1,", "        '''n''': 2,"), "n"),
        (entries("raw, u", "        r\"n\": 1,", "        U'n': 2,"), "n"),
        (entries("1, True", "        1: 1,", "        True: 2,"), "True"),
        (entries("False, 0", "        False: 1,", "        0: 2,"), "0"),
        (entries("None", "        None: 1,", "        None: 2,"), "None"),
        (entries("int", "        10: 1,", "        10: 2,"), "10"),
        (entries("bytes", "        b'n': 1,", "        Rb\"n\": 2,"), "Rb\"n\""),
        (entries("empty", "        '': 1,", "        \"\": 2,"), "\"\""),
        (entries("non-ASCII", "        'é→': 1,", "        \"é→\": 2,"), "é→"),
    ];
    for (case, symbol) in &cases {
        assert_symbols(case, &[symbol]);
    }
}

#[test]
fn values_that_only_look_equal_are_reported() {
    let cases = [
        entries("space in a string", "        'n': 'a b',", "        'n': 'ab',"),
        entries("space in two strings", "        'n': 'a ' 'b',", "        'n': 'ab',"),
        entries("str and bytes", "        'n': 'a',", "        'n': b'a',"),
        entries("raw escape", "        'n': r'\\n',", "        'n': '\\n',"),
        entries("f-string", "        'n': f'{b}',", "        'n': '{b}',"),
        entries("tuple of one", "        'n': (a,),", "        'n': (a),"),
        entries("subscript", "        'n': a[b,],", "        'n': a[b],"),
        entries("operators", "        'n': (a + b) * c,", "        'n': a + b * c,"),
    ];
    for case in &cases {
        assert_symbols(case, &["n"]);
    }
}

#[test]
fn equal_values_are_not_reported() {
    assert_silent(&[
        entries("identical", "        'n': g(1),", "        'n': g(1),"),
        entries("quotes", "        'n': \"a\",", "        'n': 'a',"),
        entries("quotes, escaped", "        'n': \"a\\n\",", "        'n': 'a\\n',"),
        entries("quotes, f-string", "        'n': f\"{a}\",", "        'n': F'{a}',"),
        entries("raw", "        'n': r'a',", "        'n': 'a',"),
        entries("joined", "        'n': 'a' \"b\",", "        'n': 'ab',"),
        entries("whitespace", "        'n': g( 1,2 ),", "        'n':g(1, 2),"),
        entries(
            "comment and lines",
            "        'n': [\n            1,  # one\n            2,\n        ],",
            "        'n': [1, 2],",
        ),
        entries("trailing comma, list", "        'n': [1,],", "        'n': [1],"),
        entries("trailing comma, set", "        'n': {1,},", "        'n': {1},"),
        entries("trailing comma, dict", "        'n': {1: 2,},", "        'n': {1: 2},"),
        entries("trailing comma, call", "        'n': g(1,),", "        'n': g(1),"),
        entries("parentheses", "        'n': ((a)),", "        'n': a,"),
    ]);
}

#[test]
fn keys_that_are_not_surely_one_constant_are_not_reported() {
    assert_silent(&[
        entries("name", "        n: 1,", "        n: 2,"),
        entries("name and string", "        n: 1,", "        'n': 2,"),
        entries("call", "        n(): 1,", "        n(): 2,"),
        entries("attribute", "        a.n: 1,", "        a.n: 2,"),
        entries("f-string", "        f'{n}': 1,", "        f'{n}': 2,"),
        entries("f-string without a hole", "        f'n': 1,", "        'n': 2,"),
        entries("escaped", "        '\\n': 1,", "        '\\n': 2,"),
        entries("int and string", "        1: 1,", "        '1': 2,"),
        entries("string and bytes", "        'a': 1,", "        b'a': 2,"),
        entries("int and float", "        1: 1,", "        1.0: 2,"),
        entries("None and string", "        None: 1,", "        'None': 2,"),
        entries("negative", "        -1: 1,", "        1: 2,"),
        entries("case", "        'n': 1,", "        'N': 2,"),
    ]);
}

#[test]
fn separate_dicts_are_not_reported() {
    assert_silent(&[
        entries("spread", "        **n,", "        'n': 2,"),
        entries("spread dict", "        **{'n': 1},", "        'n': 2,"),
        text(
            "two dicts in one function",
            "def f():\n    x = {\n{1}\n        'b': 1,\n    }\n    y = {\n        'c': 2,\n{2}\n    }\n    return x, y\n",
        ),
        text(
            "outer and inner dict",
            "def f():\n    return {\n{1}\n        'b': 1,\n        'c': {\n            'd': 2,\n{2}\n        },\n    }\n",
        ),
        // The merge driver counts these itself.
        text(
            "module level",
            "def f():\n    pass\n\n\nX = {\n{1}\n    'b': 1,\n    'c': 2,\n{2}\n}\n",
        ),
        text(
            "class level",
            "class A:\n    X = {\n{1}\n        'b': 1,\n        'c': 2,\n{2}\n    }\n",
        ),
    ]);
}

#[test]
fn a_key_an_input_already_repeats_is_not_reported() {
    // One side's repeat is ours in one order and theirs in the other.
    assert_silent(&[
        text(
            "by base, in the same dict",
            "def f():\n    return {\n{1}\n        'n': 1,\n        'b': 1,\n        'n': 2,\n{2}\n    }\n",
        ),
        text(
            "by base, in another dict, with equal values",
            "X = {'n': 1, 'n': 1}\n\n\ndef f():\n    return {\n{1}\n        'b': 1,\n        'c': 2,\n{2}\n    }\n",
        ),
        entries(
            "by one side",
            "        'n': 1,\n        'n': 2,",
            "        'n': 3,",
        ),
        entries(
            "by one side, with equal values",
            "        'n': 1,\n        'n': 1,",
            "        'n': 3,",
        ),
        entries(
            "by one side alone",
            "        'n': 1,\n        'n': 2,",
            "        'm': 3,",
        ),
    ]);
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    for [base, ours, theirs, merged] in versions(&RETURN) {
        let broken = format!("{merged}\ndef (((\n");
        assert!(parse_entities(Language::Python, &broken).is_err());
        let found = duplicates(check(Language::Python, &base, &ours, &theirs, &broken));
        assert!(found.is_empty(), "{found:?}");
    }
}

#[test]
fn empty_dicts_are_not_reported() {
    assert_silent(&[Case {
        name: "empty dicts",
        text: "def f():\n{1}\n    a = {}\n    b = {}\n{2}\n    return {}\n",
        ours: "    c = {}",
        theirs: "    d = {}",
    }]);
}

#[test]
fn a_deeply_nested_value_does_not_overflow_the_stack() {
    let dict = |a: &str, b: &str| {
        format!("def f():\n    return {{\n{a}        'b': 1,\n        'c': 2,\n{b}    }}\n")
    };
    let entry = |leaf: &str| {
        let (open, close) = ("[".repeat(3000), "]".repeat(3000));
        format!("        'n': {open}{leaf}{close},\n")
    };
    for (one, two, want) in [("1", "2", 1), ("1", "1", 0)] {
        let (one, two) = (entry(one), entry(two));
        let merged = dict(&one, &two);
        assert!(parse_entities(Language::Python, &merged).is_ok());
        let found = duplicates(check(
            Language::Python,
            &dict("", ""),
            &dict(&one, ""),
            &dict("", &two),
            &merged,
        ));
        assert_eq!(found.len(), want, "{found:?}");
    }
}
