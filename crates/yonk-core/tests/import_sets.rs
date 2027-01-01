//! Both sides rewrote one import block, each in its own way: the names merge
//! as a set, one statement for each module. Whole files, both ways round.

use std::collections::BTreeMap;
use std::path::Path;
use yonk_core::parse::parse_entities;
use yonk_core::{merge_files, Language, MergeOptions, MergeOutcome};

const PATHS: [(&str, Language); 2] = [("x.ts", Language::TypeScript), ("x.py", Language::Python)];

fn merge(path: &str, [base, ours, theirs]: [&str; 3]) -> Option<String> {
    let opts = MergeOptions::default();
    match merge_files(Path::new(path), base, ours, theirs, &opts).unwrap() {
        MergeOutcome::Clean(text) => Some(text),
        MergeOutcome::Conflict { .. } => None,
    }
}

/// How often each name is bound by the imports at the top of `text`: what is
/// left of each statement without its module, its keywords and what `as`
/// renames.
fn bound(text: &str) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    let imports = text.split(CODE).next().unwrap();
    for stmt in imports.replace("\n  ", " ").replace("\n}", "}").lines() {
        let python = stmt
            .split_once(" import ")
            .filter(|(f, _)| f.starts_with("from "));
        let names = match python {
            Some((_, names)) => names,
            None => match stmt.strip_prefix("import ") {
                Some(rest) => rest
                    .trim_start_matches("type {")
                    .split(" from ")
                    .next()
                    .unwrap(),
                None => continue,
            },
        };
        let names = names
            .split(['#', '/'])
            .next()
            .unwrap()
            .replace(['{', '}', '(', ')'], ",");
        for name in names.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            let name = name.rsplit(' ').next().unwrap();
            if !name.starts_with('"') {
                *out.entry(name.to_owned()).or_insert(0) += 1;
            }
        }
    }
    out
}

/// The first line below the imports.
const CODE: &str = "\n\nLIMIT = 1";

/// One version: its imports, and the names its new code uses.
type Side<'a> = (&'a str, &'a [&'a str]);

/// `imports` above code that uses `base` in one function and `new`, which
/// `side` added, in another. Sides 1 and 2 add theirs far apart.
fn file(path: &str, imports: &str, base: &[&str], side: usize, new: &[&str]) -> String {
    let python = path.ends_with(".py");
    let function = |name: &str, names: &[&str]| {
        let all = names.join(", ");
        if python {
            format!("\n\ndef {name}():\n    return [{all}]\n")
        } else {
            format!("\n\nexport function {name}() {{\n  return [{all}];\n}}\n")
        }
    };
    let mut text = format!("{imports}{CODE}\n");
    for (n, name) in ["first", "second"].iter().enumerate() {
        if side == n + 1 && !new.is_empty() {
            text += &function(name, new);
        }
        text += &function(&format!("old_{name}"), if n == 0 { base } else { &[] });
    }
    text
}

fn files(path: &str, base: Side, ours: Side, theirs: Side) -> [String; 3] {
    // A name that a side dropped is not used there.
    let kept = |imports: &str| -> Vec<&str> {
        let here = bound(&format!("{imports}{CODE}"));
        let used = base.1.iter().copied();
        used.filter(|n| here.contains_key(*n)).collect()
    };
    [
        file(path, base.0, base.1, 0, &[]),
        file(path, ours.0, &kept(ours.0), 1, ours.1),
        file(path, theirs.0, &kept(theirs.0), 2, theirs.1),
    ]
}

/// Name, `[base, ours, theirs]`, the imports with `ours` first and with
/// `theirs` first.
type Clean<'a> = (&'a str, [Side<'a>; 3], [&'a str; 2]);

fn check_clean(path: &str, lang: Language, (name, [base, ours, theirs], want): Clean) {
    let [b, o, t] = files(path, base, ours, theirs);
    for (sides, want) in [[&b, &o, &t], [&b, &t, &o]].into_iter().zip(want) {
        let got = merge(path, sides.map(String::as_str));
        let got = got.unwrap_or_else(|| panic!("{name}: conflict"));
        let (imports, code) = got.split_once(CODE).unwrap();
        assert_eq!(imports.trim_end(), want.trim_end(), "{name}");
        assert!(parse_entities(lang, &got).is_ok(), "{name}: {got}");
        // Every name that the code uses is bound once.
        let bound = bound(&got);
        for names in code.split('[').skip(1) {
            let names = names.split(']').next().unwrap();
            for n in names
                .split(", ")
                .filter(|n| !n.is_empty() && n.parse::<u8>().is_err())
            {
                assert_eq!(bound.get(n), Some(&1), "{name}: {n} in {got}");
            }
        }
        assert!(bound.values().all(|n| *n == 1), "{name}: {got}");
    }
}

#[rustfmt::skip]
const TS_CLEAN: &[Clean] = &[
    // cal.com `BookingRepository.ts`: each sorts its own way, and one also
    // turns a type into a value.
    ("two orders and a type that became a value",
     [("import { cfg } from \"@app/cfg\";\nimport type { Box, Cup } from \"@app/box\";\nimport { log } from \"@app/log\";\nimport {\n  Ash,\n  Elm,\n  Fir,\n  Oak,\n  Yew,\n} from \"@app/trees\";\n\nimport type {\n  Lid,\n  Hat,\n  Ape,\n} from \"./IShop\";\nimport { flow } from \"../flow\";\n", &["cfg", "log", "flow"]),
      ("import { cfg } from \"@app/cfg\";\nimport type { Box, Cup } from \"@app/box\";\nimport { log } from \"@app/log\";\nimport {\n  Ash,\n  Elm,\n  Fir,\n  Oak,\n  Yew,\n} from \"@app/trees\";\nimport { flow } from \"../flow\";\nimport type {\n  Ape,\n  Hat,\n  Lid,\n} from \"./IShop\";\n", &["1"]),
      ("import { cfg } from \"@app/cfg\";\nimport type {\n  Ape,\n  Hat,\n  Lid,\n} from \"./IShop\";\nimport type { Box } from \"@app/box\";\nimport { Cup } from \"@app/box\";\nimport { log } from \"@app/log\";\nimport {\n  Ash,\n  Elm,\n  Fir,\n  Oak,\n  Yew,\n} from \"@app/trees\";\n\nimport { flow } from \"../flow\";\n", &["Cup"])],
     ["import { cfg } from \"@app/cfg\";\nimport type { Box } from \"@app/box\";\nimport { Cup } from \"@app/box\";\nimport { log } from \"@app/log\";\nimport {\n  Ash,\n  Elm,\n  Fir,\n  Oak,\n  Yew,\n} from \"@app/trees\";\nimport { flow } from \"../flow\";\nimport type {\n  Ape,\n  Hat,\n  Lid,\n} from \"./IShop\";\n",
      "import { cfg } from \"@app/cfg\";\nimport type {\n  Ape,\n  Hat,\n  Lid,\n} from \"./IShop\";\nimport type { Box } from \"@app/box\";\nimport { Cup } from \"@app/box\";\nimport { log } from \"@app/log\";\nimport {\n  Ash,\n  Elm,\n  Fir,\n  Oak,\n  Yew,\n} from \"@app/trees\";\n\nimport { flow } from \"../flow\";\n"]),
    // cal.com `SelectedCalendarRepository.test.ts`: one sorts, the other adds
    // names and modules, a mock first of all.
    ("one sorts and the other adds",
     [("import { test, vi, expect } from \"runner\";\n\nimport { Shop } from \"@app/shop\";\nimport type { Db } from \"@app/db\";\n", &["test", "vi", "expect", "Shop"]),
      ("import { Shop } from \"@app/shop\";\nimport type { Db } from \"@app/db\";\nimport { expect, test, vi } from \"runner\";\n", &["2"]),
      ("import mock from \"@app/mocks/db\";\n\nimport { test, vi, expect, it } from \"runner\";\n\nimport { flags } from \"@app/flags\";\nimport { Shop } from \"@app/shop\";\nimport type { Db } from \"@app/db\";\nimport db from \"@app/db\";\n", &["mock", "it", "flags", "db"])],
     ["import mock from \"@app/mocks/db\";\nimport { flags } from \"@app/flags\";\nimport { Shop } from \"@app/shop\";\nimport type { Db } from \"@app/db\";\nimport { expect, it, test, vi } from \"runner\";\nimport db from \"@app/db\";\n",
      "import mock from \"@app/mocks/db\";\n\nimport { test, vi, expect, it } from \"runner\";\n\nimport { flags } from \"@app/flags\";\nimport { Shop } from \"@app/shop\";\nimport type { Db } from \"@app/db\";\nimport db from \"@app/db\";\n"]),
    ("a default, a namespace and a renamed name",
     [("import { b, a } from \"m\";\nimport { z } from \"z\";\n", &["a", "b", "z"]),
      ("import { z } from \"z\";\nimport { a, b } from \"m\";\n", &["3"]),
      ("import d, { b, a, c as e } from \"m\";\nimport * as all from \"m\";\nimport { z } from \"z\";\n", &["d", "e", "all"])],
     ["import { z } from \"z\";\nimport d, { a, b, c as e } from \"m\";\nimport * as all from \"m\";\n",
      "import d, { b, a, c as e } from \"m\";\nimport * as all from \"m\";\nimport { z } from \"z\";\n"]),
    ("inline types",
     [("import { b, a } from \"m\";\n\nimport { z } from \"z\";\n", &["a", "b", "z"]),
      ("import { z } from \"z\";\nimport { a, b } from \"m\";\n", &["4"]),
      ("import { b, a, type C } from \"m\";\n\nimport { z } from \"z\";\n", &["5"])],
     ["import { z } from \"z\";\nimport { a, b, type C } from \"m\";\n",
      "import { b, a, type C } from \"m\";\n\nimport { z } from \"z\";\n"]),
    ("names and a module that one side removed",
     [("import { b, a } from \"m\";\n\nimport { old } from \"old\";\nimport { z } from \"z\";\n", &["a", "b", "old", "z"]),
      ("import { z } from \"z\";\nimport { old } from \"old\";\nimport { a, b } from \"m\";\n", &["6"]),
      ("import { a } from \"m\";\n\nimport { z } from \"z\";\n", &["7"])],
     ["import { z } from \"z\";\nimport { a } from \"m\";\n",
      "import { a } from \"m\";\n\nimport { z } from \"z\";\n"]),
    ("below an import without names that stays first",
     [("import \"./setup\";\nimport { b, a } from \"m\";\n\nimport { y } from \"y\";\nimport { z } from \"z\";\n", &["a", "b", "y", "z"]),
      ("import \"./setup\";\nimport { z } from \"z\";\nimport { y } from \"y\";\nimport { a, b } from \"m\";\n", &["8"]),
      ("import \"./setup\";\nimport { b, a, c } from \"m\";\n\nimport { y } from \"y\";\nimport { z } from \"z\";\n", &["c"])],
     ["import \"./setup\";\nimport { z } from \"z\";\nimport { y } from \"y\";\nimport { a, b, c } from \"m\";\n",
      "import \"./setup\";\nimport { b, a, c } from \"m\";\n\nimport { y } from \"y\";\nimport { z } from \"z\";\n"]),
    ("two statements that one side joined",
     [("import { z } from \"z\";\nimport { a } from \"m\";\nimport { b } from \"m\";\n", &["a", "b", "z"]),
      ("import { a } from \"m\";\nimport { b } from \"m\";\nimport { y, z } from \"z\";\n", &["y"]),
      ("import { x, z } from \"z\";\nimport { a, b } from \"m\";\n", &["x"])],
     ["import { a, b } from \"m\";\nimport { x, y, z } from \"z\";\n",
      "import { x, y, z } from \"z\";\nimport { a, b } from \"m\";\n"]),
    // The comment stays above its import, which both sides left in place.
    ("a comment outside the conflict",
     [("import { b, a } from \"m\";\n\n// The last.\nimport { y } from \"y\";\nimport { z } from \"z\";\n", &["a", "b", "y", "z"]),
      ("import { z } from \"z\";\n// The last.\nimport { y } from \"y\";\nimport { a, b } from \"m\";\n", &["9"]),
      ("import { b, a, c } from \"m\";\n\n// The last.\nimport { y } from \"y\";\nimport { z } from \"z\";\n", &["c"])],
     ["import { z } from \"z\";\n// The last.\nimport { y } from \"y\";\nimport { a, b, c } from \"m\";\n",
      "import { b, a, c } from \"m\";\n\n// The last.\nimport { y } from \"y\";\nimport { z } from \"z\";\n"]),
];

#[test]
fn rewritten_ts_blocks_merge_as_sets() {
    for case in TS_CLEAN {
        let (path, lang) = PATHS[0];
        check_clean(path, lang, *case);
    }
}

#[rustfmt::skip]
const PY_CLEAN: &[Clean] = &[
    // litellm `test_redact_messages.py`: one side writes several modules in
    // one statement, and both add names from a module, at two places.
    ("modules in one statement and names at two places",
     [("import zlib\nfrom typing import Final\nfrom types import Space\n\nimport shop\nfrom shop.box import Lid\n", &["zlib", "Final", "Space", "shop", "Lid"]),
      ("import abc, json, zlib\nfrom typing import Final, Union\nfrom types import Space\n\nimport shop\nfrom shop.box import Lid\nfrom shapes import Ring\nfrom shop.tray import Tray\n", &["abc", "json", "Union", "Ring", "Tray"]),
      ("import zlib\nfrom shapes import Map\nfrom types import Proxy, Space\nfrom typing import Final\n\nimport shop\nfrom shop.box import Lid\nfrom shop.stamp import Stamp\n", &["Map", "Proxy", "Stamp"])],
     ["import abc, json, zlib\nfrom typing import Final, Union\nfrom types import Proxy, Space\n\nimport shop\nfrom shop.box import Lid\nfrom shapes import Map, Ring\nfrom shop.stamp import Stamp\nfrom shop.tray import Tray\n",
      "import zlib\nimport abc, json\nfrom shapes import Map, Ring\nfrom types import Proxy, Space\nfrom typing import Final, Union\n\nimport shop\nfrom shop.box import Lid\nfrom shop.stamp import Stamp\nfrom shop.tray import Tray\n"]),
    ("a renamed name and a renamed module",
     [("from m import b, a\n\nimport zlib\n", &["a", "b", "zlib"]),
      ("import zlib\nfrom m import a, b\n", &["9"]),
      ("from m import b, a, c as d\n\nimport zlib\nimport numpy as np\n", &["d", "np"])],
     ["import zlib\nfrom m import a, b, c as d\nimport numpy as np\n",
      "from m import b, a, c as d\n\nimport zlib\nimport numpy as np\n"]),
];

#[test]
fn rewritten_python_blocks_merge_as_sets() {
    for case in PY_CLEAN {
        let (path, lang) = PATHS[1];
        check_clean(path, lang, *case);
    }
}

/// A list that gets too long for its line gets a line for each name.
#[test]
fn a_long_list_is_broken() {
    let long = |n: &str| format!("a{n}WithQuiteALongName");
    let [one, two, three] = ["1", "2", "3"].map(long);
    let base = format!("import {{ {two} }} from \"m\";\n\nimport {{ z }} from \"z\";\n");
    let ours = format!("import {{ z }} from \"z\";\nimport {{ {one}, {two} }} from \"m\";\n");
    let theirs =
        format!("import {{ {two}, {three} }} from \"m\";\n\nimport {{ y, z }} from \"z\";\n");
    let used = [one.as_str()];
    let more = [three.as_str(), "y"];
    let [b, o, t] = files("x.ts", (&base, &["z"]), (&ours, &used), (&theirs, &more));
    let want = format!(
        "import {{ y, z }} from \"z\";\nimport {{\n  {one},\n  {two},\n  {three},\n}} from \"m\";\n"
    );
    let got = merge("x.ts", [&b, &o, &t]).unwrap();
    assert!(got.starts_with(&want), "{got}");
}

/// Name, then `[base, ours, theirs]` whole. Each is one edit away from
/// [`SHAPE`], which merges.
fn conflicts(path: &str, shape: [&str; 3], cases: &[(&str, [Edits; 3])]) {
    assert!(merge(path, shape).is_some(), "the shape itself");
    for (name, edits) in cases {
        let all = [0, 1, 2].map(|i| {
            edits[i]
                .iter()
                .fold(shape[i].to_owned(), |text, (from, to)| {
                    assert_eq!(text.matches(from).count(), 1, "{name}: {from:?} in {text}");
                    text.replace(from, to)
                })
        });
        let [b, o, t] = all.each_ref().map(String::as_str);
        for sides in [[b, o, t], [b, t, o]] {
            let got = merge(path, sides);
            assert!(got.is_none(), "{name}: {}", got.unwrap());
        }
    }
}

type Edits<'a> = &'a [(&'a str, &'a str)];

const TS_SHAPE: [&str; 3] = [
    "import { b, a } from \"m\";\n\nimport { y } from \"y\";\nimport { z } from \"z\";\n\nexport function one() {\n  return [a, b, y];\n}\n\nexport function two() {\n  return z;\n}\n",
    "import { z } from \"z\";\nimport { y } from \"y\";\nimport { a, b, c } from \"m\";\n\nexport function one() {\n  return [a, b, y, c];\n}\n\nexport function two() {\n  return z;\n}\n",
    "import { b, a, d } from \"m\";\nimport { y } from \"y\";\nimport { z } from \"z\";\n\nexport function one() {\n  return [a, b, y];\n}\n\nexport function two() {\n  return [z, d];\n}\n",
];

/// The same edit in all three.
macro_rules! all {
    ($b:expr, $o:expr, $t:expr $(,)?) => {
        [&[$b], &[$o], &[$t]]
    };
}

#[test]
fn a_doubt_about_ts_imports_conflicts() {
    const Z: &str = "import { z } from \"z\";\n";
    const Y: &str = "import { y } from \"y\";\n";
    const BARE: &str = "import { z } from \"z\";\nimport \"./setup\";\n";
    conflicts(
        "x.ts",
        TS_SHAPE,
        &[
            (
                "one name from two modules",
                [
                    &[],
                    &[("b, c }", "b, c, n }")],
                    &[(Z, "import { z } from \"z\";\nimport { n } from \"n\";\n")],
                ],
            ),
            (
                "one name for two things",
                [
                    &[],
                    &[("b, c }", "b, c, p as n }")],
                    &[("a, d }", "a, d, q as n }")],
                ],
            ),
            (
                "one name as a type and as a value",
                [
                    &[],
                    &[("b, c }", "b, c, type N }")],
                    &[("a, d }", "a, d, N }")],
                ],
            ),
            (
                "one thing under two names",
                [
                    &[],
                    &[("b, c }", "b, c, n as p }")],
                    &[("a, d }", "a, d, n as q }")],
                ],
            ),
            (
                "a removed name that the other side starts to use",
                [
                    &[],
                    &[("a, b, c }", "a, c }"), ("[a, b, y, c]", "[a, y, c]")],
                    &[("[z, d]", "[z, d, b]")],
                ],
            ),
            (
                "a removed name that a new function uses",
                [
                    &[],
                    &[("a, b, c }", "a, c }"), ("[a, b, y, c]", "[a, y, c]")],
                    &[(
                        "export function two",
                        "export function more() {\n  return b();\n}\n\nexport function two",
                    )],
                ],
            ),
            (
                "a removed name that its own side still uses",
                [&[], &[("a, b, c }", "a, c }")], &[]],
            ),
            (
                "a new name that the other side declares",
                [
                    &[],
                    &[],
                    &[("export function two", "const c = 1;\n\nexport function two")],
                ],
            ),
            (
                "an import without names in the conflict",
                all!((Z, BARE), (Z, BARE), (Z, BARE)),
            ),
            (
                "an order changed around an import without names",
                all!(
                    (Y, "import { y } from \"y\";\nimport \"./setup\";\n"),
                    (Y, "import \"./setup\";\nimport { y } from \"y\";\n"),
                    (Y, "import { y } from \"y\";\nimport \"./setup\";\n")
                ),
            ),
            (
                "a comment in the conflict",
                all!(
                    ("import { b, a }", "// The names.\nimport { b, a }"),
                    ("import { a, b, c }", "// The names.\nimport { a, b, c }"),
                    ("import { b, a, d }", "// The names.\nimport { b, a, d }"),
                ),
            ),
            (
                "a directive above an import",
                all!(
                    (Z, "// eslint-disable-next-line\nimport { z } from \"z\";\n"),
                    (Z, "// eslint-disable-next-line\nimport { z } from \"z\";\n"),
                    (Z, "// eslint-disable-next-line\nimport { z } from \"z\";\n")
                ),
            ),
            (
                "a comment behind names that change",
                all!(
                    ("from \"m\";", "from \"m\"; // both"),
                    ("from \"m\";", "from \"m\"; // both"),
                    ("from \"m\";", "from \"m\"; // both")
                ),
            ),
            (
                "a directive for the next line",
                all!(
                    ("from \"y\";", "from \"y\"; // @ts-ignore"),
                    ("from \"y\";", "from \"y\"; // @ts-ignore"),
                    ("from \"y\";", "from \"y\"; // @ts-ignore")
                ),
            ),
            (
                "a name that now comes from another module",
                [&[], &[("from \"y\"", "from \"y/new\"")], &[]],
            ),
        ],
    );
}

const PY_SHAPE: [&str; 3] = [
    "from m import b, a\n\nimport yaml\nimport zlib\n\n\ndef one():\n    return [a, b, yaml]\n\n\ndef two():\n    return zlib\n",
    "import yaml\nimport zlib\nfrom m import a, b, c\n\n\ndef one():\n    return [a, b, yaml, c]\n\n\ndef two():\n    return zlib\n",
    "from m import b, a, d\n\nimport yaml\nimport zlib\n\n\ndef one():\n    return [a, b, yaml]\n\n\ndef two():\n    return [zlib, d]\n",
];

#[test]
fn a_doubt_about_python_imports_conflicts() {
    const Z: &str = "import zlib\n";
    const Y: &str = "import yaml\nimport zlib\n";
    conflicts(
        "x.py",
        PY_SHAPE,
        &[
            (
                "one name from two modules",
                [
                    &[],
                    &[("b, c\n", "b, c, n\n"), ("yaml, c]", "yaml, c, n]")],
                    &[
                        (Z, "import zlib\nfrom n import n\n"),
                        ("[zlib, d]", "[zlib, d, n]"),
                    ],
                ],
            ),
            (
                "a removed name that the other side starts to use",
                [
                    &[],
                    &[("a, b, c\n", "a, c\n"), ("[a, b, yaml, c]", "[a, yaml, c]")],
                    &[("[zlib, d]", "[zlib, d, b]")],
                ],
            ),
            (
                "a removed name that its own side still uses",
                [&[], &[("a, b, c\n", "a, c\n")], &[]],
            ),
            (
                "a star import",
                all!(
                    (Z, "import zlib\nfrom n import *\n"),
                    (Z, "import zlib\nfrom n import *\n"),
                    (Z, "import zlib\nfrom n import *\n")
                ),
            ),
            (
                "a comment in the conflict",
                all!(
                    ("from m import b, a\n", "# The names.\nfrom m import b, a\n"),
                    (
                        "from m import a, b, c\n",
                        "# The names.\nfrom m import a, b, c\n"
                    ),
                    (
                        "from m import b, a, d\n",
                        "# The names.\nfrom m import b, a, d\n"
                    ),
                ),
            ),
            (
                "a directive behind names that change",
                all!(
                    ("b, a\n", "b, a  # noqa\n"),
                    ("b, c\n", "b, c  # noqa\n"),
                    ("a, d\n", "a, d  # noqa\n")
                ),
            ),
            (
                "an order that no sorting explains",
                [&[], &[(Y, "import zlib\nimport yaml\n")], &[]],
            ),
            (
                "a new import under a condition",
                [
                    &[],
                    &[],
                    &[("\n\ndef one", "\nif d:\n    from q import c\n\n\ndef one")],
                ],
            ),
        ],
    );
}

/// JSX uses `React` without its name, unless the side that dropped it shows
/// that it does not.
#[test]
fn a_dropped_react_import_that_new_jsx_may_need_conflicts() {
    let file = |imports: &str, one: &str, two: &str| {
        format!("{imports}\nexport const one = () => {one};\n\nexport const two = () => {two};\n")
    };
    let was =
        "import React from \"react\";\n\nimport { b, a } from \"m\";\nimport { z } from \"z\";\n";
    let new = "import React from \"react\";\n\nimport { b, a, C } from \"m\";\nimport { z } from \"z\";\n";
    let dropped = "import { z } from \"z\";\nimport { a, b } from \"m\";\n";
    for (one, clean) in [("<b />", true), ("a", false)] {
        let base = file(was, one, "z");
        let ours = file(dropped, one, "z");
        let theirs = file(new, one, "<C />");
        for sides in [[&base, &ours, &theirs], [&base, &theirs, &ours]] {
            let got = merge("x.tsx", sides.map(String::as_str));
            assert_eq!(got.is_some(), clean, "{one}: {got:?}");
        }
    }
}

/// The whole block under `if` or `try` is no block at the top of a file.
#[test]
fn python_imports_inside_a_block_conflict() {
    for (open, close) in [
        ("try:\n", "except ImportError:\n    pass\n"),
        ("if LATER:\n", ""),
        (
            "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n",
            "",
        ),
    ] {
        let all = PY_SHAPE.map(|text| {
            let (imports, code) = text.split_once("\n\n\n").unwrap();
            let inside: String = imports.lines().map(|l| format!("    {l}\n")).collect();
            format!("{open}{inside}{close}\n\n{code}")
        });
        let [b, o, t] = all.each_ref().map(String::as_str);
        assert_eq!(merge("x.py", [b, o, t]), None, "{open}");
        assert_eq!(merge("x.py", [b, t, o]), None, "{open}");
    }
}

/// Go sorts its own imports: this rule leaves them alone.
#[test]
fn a_go_block_is_left_alone() {
    let file = |imports: &str| format!("package x\n\nimport (\n{imports})\n\nvar A = 1\n");
    let base = file("\t\"m\"\n\n\t\"y\"\n\t\"z\"\n");
    let ours = file("\t\"z\"\n\t\"y\"\n\t\"c\"\n\t\"m\"\n");
    let theirs = file("\t\"d\"\n\t\"m\"\n\n\t\"y\"\n\t\"z\"\n");
    assert_eq!(merge("x.go", [&base, &ours, &theirs]), None);
}
