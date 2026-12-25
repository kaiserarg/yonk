//! Edits on touching lines that change different things (bead yonk-cw5k9.25):
//! imports, items both sides removed, a list's new bracket and JSX siblings.
//! One clean case per rule, and the look-alikes that must stay a conflict.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

const JSX: &[&str] = &["a.tsx", "a.jsx"];
const TS: &[&str] = &["a.ts", "a.tsx"];
const PY: &[&str] = &["a.py"];

/// Merge in both side orders, for each path, with the default diff and with
/// the merge driver's (histogram).
fn each_way(
    paths: &[&str],
    [base, ours, theirs]: [&str; 3],
    mut check: impl FnMut(&str, MergeOutcome),
) {
    for path in paths {
        for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
            for (order, o, t) in [("as is", ours, theirs), ("swapped", theirs, ours)] {
                let mut opts = MergeOptions::default();
                opts.line.diff_algorithm = diff;
                let got = merge_files(Path::new(path), base, o, t, &opts).expect("never errors");
                check(&format!("{path}, {order}, {diff:?}"), got);
            }
        }
    }
}

fn assert_clean(paths: &[&str], texts: [&str; 3], want: &str) {
    each_way(paths, texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{how}"),
        MergeOutcome::Conflict { merged, .. } => panic!("{how} conflicts:\n{merged}"),
    });
}

fn assert_conflict(why: &str, paths: &[&str], texts: [&str; 3]) {
    each_way(paths, texts, |how, got| {
        if let MergeOutcome::Clean(text) = got {
            panic!("{why}: {how} merges clean:\n{text}");
        }
    });
}

/// `text` with each `from`, which must be in it once, replaced by `to`.
fn edit(text: &str, edits: &[(&str, &str)]) -> String {
    edits.iter().fold(text.to_owned(), |text, (from, to)| {
        assert_eq!(text.matches(from).count(), 1, "{from:?} in:\n{text}");
        text.replacen(from, to, 1)
    })
}

/// `base` edited on each side merges to `base` with `want`'s edits.
fn clean(paths: &[&str], base: &str, [ours, theirs, want]: [&[(&str, &str)]; 3]) {
    let [o, t, w] = [ours, theirs, want].map(|e| edit(base, e));
    assert_clean(paths, [base, &o, &t], &w);
    // The same with Windows line ends.
    let [b, o, t, w] = [base, &o, &t, &w].map(|s| s.replace('\n', "\r\n"));
    assert_clean(paths, [&b, &o, &t], &w);
}

fn stays(why: &str, paths: &[&str], base: &str, [ours, theirs]: [&[(&str, &str)]; 2]) {
    let [o, t] = [ours, theirs].map(|e| edit(base, e));
    assert_conflict(why, paths, [base, &o, &t]);
}

// ---------------------------------------------------------------- imports

const IMPORTS: &str = "import { cake } from './cake';
import { oven } from './oven';
import { plate } from './plate';

export function bake() {
  oven(cake);
  return plate(cake);
}

export function clean() {
  return 1;
}
";
const OVEN: &str = "import { oven } from './oven';\n";
const OVEN_TIMER: &str = "import { oven } from './oven';\nimport { timer } from 'timers';\n";
const NO_OVEN: (&str, &str) = ("  oven(cake);\n", "");

#[test]
fn an_import_added_beside_one_replaced_by_a_comment_merges() {
    let note = "// bake() heats up by itself\n";
    clean(
        TS,
        IMPORTS,
        [
            &[(OVEN, OVEN_TIMER), ("return 1", "return timer(1)")],
            &[(OVEN, note), NO_OVEN],
            &[
                (OVEN, &format!("{note}import {{ timer }} from 'timers';\n")),
                NO_OVEN,
                ("return 1", "return timer(1)"),
            ],
        ],
    );
}

#[test]
fn an_import_added_beside_one_with_other_names_merges() {
    clean(
        TS,
        IMPORTS,
        [
            &[(OVEN, OVEN_TIMER)],
            &[("{ oven }", "{ type Heat, oven }")],
            &[(
                OVEN,
                "import { type Heat, oven } from './oven';\nimport { timer } from 'timers';\n",
            )],
        ],
    );
}

#[test]
fn a_different_name_added_to_one_import_on_each_side_merges() {
    let base = "import { a, b } from './m';\n\nexport const x = a + b;\n";
    let ours = edit(base, &[("{ a, b }", "{ a, b, c }")]);
    let theirs = edit(base, &[("{ a, b }", "{ a, b, d }")]);
    each_way(TS, [base, &ours, &theirs], |how, got| {
        let MergeOutcome::Clean(text) = got else {
            panic!("{how} conflicts")
        };
        for name in ["a", "b", "c", "d"] {
            let list = text.lines().next().unwrap();
            assert!(list.contains(&format!(" {name}")), "{how}: {text}");
        }
    });
}

#[test]
fn imports_that_must_conflict() {
    let gone: (&str, &str) = (OVEN, "");
    for (why, ours, theirs) in [
        (
            "the removed name is used in new code",
            &[(OVEN, OVEN_TIMER), ("return 1", "return oven(1)")][..],
            &[gone, NO_OVEN][..],
        ),
        (
            "the removed name is used in a new function",
            &[
                (OVEN, OVEN_TIMER),
                (
                    "export function clean",
                    "export const hot = () => oven(2);\n\nexport function clean",
                ),
            ],
            &[gone, NO_OVEN],
        ),
        (
            "a directive would end up on the new import",
            &[(OVEN, OVEN_TIMER)],
            &[(OVEN, "// @ts-expect-error no types\n"), NO_OVEN],
        ),
        (
            "one name from two paths",
            &[(
                OVEN,
                "import { oven } from './oven';\nimport { heat } from './heat';\n",
            )],
            &[("{ oven }", "{ heat, oven }")],
        ),
        (
            "both sides changed the statement",
            &[(OVEN, "import { oven, grill } from './stove';\nimport { timer } from 'timers';\n")],
            &[gone, NO_OVEN],
        ),
    ] {
        stays(why, TS, IMPORTS, [ours, theirs]);
    }
}

// ---------------------------------------------------------------- lists

const CARD: &str = "type Props = {
  title: string;
  loading?: boolean;
  urgent?: boolean;
  owner?: string;
};

export function card({
  title,
  loading,
  urgent,
  owner,
}: Props) {
  if (urgent) {
    ring();
  }
  const text = memo(() => draw(title, owner), [
    title,
    loading,
    urgent,
    owner,
  ]);
  return loading ? null : text;
}

export function other() {
  return 2;
}
";
const NO_LOADING: &[(&str, &str)] = &[
    ("  loading?: boolean;\n", ""),
    ("  title,\n  loading,\n  urgent,", "  title,\n  urgent,"),
    ("    loading,\n    urgent,", "    urgent,"),
    ("loading ? null : text", "text"),
];
const NO_URGENT: &[(&str, &str)] = &[
    ("  urgent?: boolean;\n", ""),
    ("  loading,\n  urgent,\n  owner,\n}", "  loading,\n  owner,\n}"),
    ("    loading,\n    urgent,", "    loading,"),
    ("  if (urgent) {\n    ring();\n  }\n", ""),
];

#[test]
fn different_fields_parameters_and_items_removed_merge() {
    let want: &[(&str, &str)] = &[
        ("  loading?: boolean;\n  urgent?: boolean;\n", ""),
        ("  loading,\n  urgent,\n  owner,\n}", "  owner,\n}"),
        ("    loading,\n    urgent,\n", ""),
        ("  if (urgent) {\n    ring();\n  }\n", ""),
        ("loading ? null : text", "text"),
    ];
    clean(TS, CARD, [NO_LOADING, NO_URGENT, want]);
}

const PLAN: &str = "def plan(
    name,
    speed,
    color,
    size,
):
    return name, size


def run():
    return 1
";

#[test]
fn different_python_parameters_removed_merge() {
    clean(
        PY,
        PLAN,
        [
            &[("    speed,\n", "")],
            &[("    color,\n", "")],
            &[("    speed,\n    color,\n", "")],
        ],
    );
}

#[test]
fn an_item_of_several_lines_is_removed_whole() {
    let base = "export const f = () =>\n  g(\n    a,\n    {\n      b: 1,\n    },\n    c,\n    d,\n  );\n";
    clean(
        TS,
        base,
        [
            &[("    {\n      b: 1,\n    },\n", "")],
            &[("    c,\n", "")],
            &[("    {\n      b: 1,\n    },\n    c,\n", "")],
        ],
    );
}

fn with<'a>(edits: &[(&'a str, &'a str)], more: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    [edits, more].concat()
}

#[test]
fn removed_items_that_must_conflict() {
    let new = |to| [("return 2", to)];
    for (why, ours) in [
        (
            "another function starts to use a removed name",
            with(NO_URGENT, &new("return loading")),
        ),
        (
            "a new call passes a removed name as a key",
            with(NO_URGENT, &new("return show({'loading': 1})")),
        ),
        (
            "a new call of a function that lost a parameter",
            with(NO_URGENT, &new("return card(all)")),
        ),
    ] {
        stays(why, TS, CARD, [&ours, NO_LOADING]);
    }
    let speed = ("    speed,\n", "");
    let color = ("    color,\n", "");
    for (why, ours, theirs) in [
        (
            "the same function starts to use a removed name",
            &[speed, ("return name, size", "return name, size, color")][..],
            &[color][..],
        ),
        (
            "both remove one item, and one side its neighbour",
            &[("    speed,\n    color,\n", "")],
            &[color],
        ),
        (
            "nothing would stay",
            &[("    name,\n    speed,\n", "")],
            &[("    color,\n    size,\n", "")],
        ),
        (
            "one side removes where the other adds",
            &[speed],
            &[("    color,\n", "    weight,\n    color,\n")],
        ),
        (
            "both sides changed a line",
            &[("    speed,\n", "    speed=1,\n")],
            &[("    speed,\n", "    speed=2,\n")],
        ),
        (
            "a new positional call",
            &[speed, ("return 1", "return plan(1, 2, 3)")],
            &[color],
        ),
    ] {
        stays(why, PY, PLAN, [ours, theirs]);
    }
}

#[test]
fn a_bare_star_never_stays_behind() {
    let base = "def f(\n    a,\n    *,\n    b,\n    c,\n):\n    return a\n";
    stays(
        "keyword-only parameters",
        PY,
        base,
        [&[("    b,\n", "")], &[("    c,\n", "")]],
    );
}

#[test]
fn removed_enum_members_conflict() {
    let base = "enum E {\n  A,\n  B,\n  C,\n  D,\n}\n";
    stays(
        "the numbers of the others change",
        TS,
        base,
        [&[("  B,\n", "")], &[("  C,\n", "")]],
    );
}

/// Statements are no list items: their order matters. (Where each side only
/// removes one, the older rule `statements` merges them.)
#[test]
fn ordered_statements_of_a_body_conflict() {
    let base = "export function f() {\n  start();\n  open();\n  stop();\n}\n";
    let after = |new: &str| [("  open();\n", format!("  open();\n  {new}();\n"))];
    let [lock, unlock] = [after("lock"), after("unlock")];
    let [lock, unlock] = [&lock, &unlock].map(|e| [(e[0].0, e[0].1.as_str())]);
    stays("TypeScript", TS, base, [&lock, &unlock]);
    let base = "def f():\n    start()\n    stop()\n";
    let start = "    start()\n";
    stays(
        "Python",
        PY,
        base,
        [
            &[(start, "    start()\n    lock()\n")],
            &[(start, "    start()\n    unlock()\n")],
        ],
    );
}

// ---------------------------------------------------------------- brackets

const FILES: &str = "from pathlib import Path

SOURCES = [
    \"a.txt\",
    \"b.txt\",
]
TARGETS = [
    \"c.txt\",
]


def run():
    return 1
";
const PATHS: &str = "from pathlib import Path


def paths(*names: str) -> list[Path]:
    return [Path(n) for n in names]


SOURCES = paths(
    \"a.txt\",
    \"b.txt\",
)
TARGETS = paths(
    \"c.txt\",
)


def run():
    return 1
";
const NEW_FILE: &[(&str, &str)] = &[("    \"b.txt\",\n", "    \"b.txt\",\n    \"new.txt\",\n")];

#[test]
fn a_string_added_to_a_list_that_became_a_call_merges() {
    let [theirs, want] = [FILES, PATHS].map(|f| edit(f, NEW_FILE));
    assert_clean(PY, [FILES, PATHS, &theirs], &want);
    let untyped = [("*names: str", "*names")];
    assert_clean(
        PY,
        [FILES, &edit(PATHS, &untyped), &theirs],
        &edit(&want, &untyped),
    );
}

#[test]
fn a_list_that_became_a_call_must_conflict_when() {
    let fixed: &[(&str, &str)] = &[("*names: str", "names: str, more: str")];
    let imported: &[(&str, &str)] = &[(
        "\n\ndef paths(*names: str) -> list[Path]:\n    return [Path(n) for n in names]\n",
        "from lib import paths\n",
    )];
    for (why, ours, theirs) in [
        ("the function takes a fixed number", fixed, NEW_FILE),
        ("the function is not in the file", imported, NEW_FILE),
        (
            "the function has another parameter",
            &[("*names: str", "*names: str, root=None")],
            NEW_FILE,
        ),
        (
            "the function has a decorator",
            &[("def paths", "@pairs\ndef paths")],
            NEW_FILE,
        ),
        (
            "the function gets another meaning",
            &[("SOURCES = ", "paths = print\nSOURCES = ")],
            NEW_FILE,
        ),
        (
            "the wrapping side changed an item",
            &[("\"b.txt\"", "\"B.txt\"")],
            NEW_FILE,
        ),
        (
            "the new item is no string",
            &[],
            &[("    \"b.txt\",\n", "    \"b.txt\",\n    run,\n")],
        ),
        (
            "the new item is there already",
            &[],
            &[("    \"b.txt\",\n", "    \"b.txt\",\n    \"a.txt\",\n")],
        ),
        (
            "an item was removed too",
            &[],
            &[(
                "    \"a.txt\",\n    \"b.txt\",\n",
                "    \"b.txt\",\n    \"new.txt\",\n",
            )],
        ),
        (
            "new code still takes it for a list of strings",
            &[],
            &[NEW_FILE[0], ("return 1", "return SOURCES[0].upper()")],
        ),
    ] {
        let [o, t] = [edit(PATHS, ours), edit(FILES, theirs)];
        assert_conflict(why, PY, [FILES, &o, &t]);
    }
}

// ---------------------------------------------------------------- JSX

const PAGE: &str = "function Note({text}) {
  return <i>{text}</i>;
}

export function Page({items, busy}) {
  return (
    <main>
      <Panel>
        <List all={items} />
      </Panel>
      <Banner />
      <Foot />
    </main>
  );
}
";
const GRID: &[(&str, &str)] = &[
    ("<Panel>", "<Grid\n        rows=\"auto\"\n      >"),
    ("</Panel>", "</Grid>"),
];
const BANNER: &str = "      <Banner />\n";

#[test]
fn new_tags_around_a_changed_element_merge() {
    let child = ("<List all={items} />", "<List />");
    clean(JSX, PAGE, [GRID, &[child], &with(GRID, &[child])]);
}

#[test]
fn an_element_added_beside_a_removed_one_merges() {
    let new = "      {busy ? (\n        <Spinner />\n      ) : null}\n";
    for side in [[BANNER, new].concat(), [new, BANNER].concat()] {
        clean(
            JSX,
            PAGE,
            [&[(BANNER, "")], &[(BANNER, &side)], &[(BANNER, new)]],
        );
    }
    let side = [BANNER, "      <Clock />\n"].concat();
    clean(
        JSX,
        PAGE,
        [
            &[(BANNER, "")],
            &[(BANNER, &side)],
            &[(BANNER, "      <Clock />\n")],
        ],
    );
}

#[test]
fn tags_that_must_conflict() {
    let list = "<List all={items} />";
    for (why, ours, theirs) in [
        (
            "one side changed both",
            &with(GRID, &[(list, "<List some />")])[..],
            &[(list, "<List />")][..],
        ),
        (
            "both changed the tags",
            GRID,
            &[("<Panel>", "<Panel wide>"), (list, "<List />")],
        ),
        ("another element", GRID, &[(list, "<Table all={items} />")]),
        (
            "two elements",
            GRID,
            &[(list, "<List />\n        <List />")],
        ),
        (
            "the element uses what the tags brought in",
            &[
                ("<Panel>", "<Grid rows={busy}>"),
                ("</Panel>", "</Grid>"),
            ],
            &[(list, "<List all={busy} />")],
        ),
    ] {
        stays(why, JSX, PAGE, [ours, theirs]);
    }
}

#[test]
fn siblings_that_must_conflict() {
    let beside = |new: &str| format!("{BANNER}      {new}\n");
    let gone = (BANNER, "");
    for (why, new, theirs) in [
        ("the new one has the removed tag", "<Banner big />", &[gone][..]),
        (
            "the new one has the removed tag in it",
            "<p><Banner big /></p>",
            &[gone],
        ),
        (
            "its component changed its props",
            "<Note text=\"hi\" />",
            &[gone, ("{text})", "{body})"), ("{text}<", "{body}<")],
        ),
        (
            "its component got another body",
            "<Note />",
            &[gone, ("<i>{text}</i>", "<i>{text.body}</i>")],
        ),
        (
            "the removed one was moved",
            "<Clock />",
            &[gone, ("<Foot />", "<Foot>\n        <Banner />\n      </Foot>")],
        ),
        ("the new one is text", "hello", &[gone]),
        ("the new one is any expression", "{draw()}", &[gone]),
        (
            "the condition uses a removed name",
            "{busy ? <Clock /> : null}",
            &[gone, ("{items, busy}", "{items}")],
        ),
    ] {
        stays(why, JSX, PAGE, [&[(BANNER, &beside(new))], theirs]);
    }
}

// ---------------------------------------------------------------- odd input

#[test]
fn odd_text_never_panics() {
    let cut = |s: &str, n: usize| s.chars().take(n).collect::<String>();
    let page = edit(PAGE, &[(BANNER, "      <Banner />\n      <Größe größe=\"ß→\" />\n")]);
    let gone = edit(PAGE, &[(BANNER, "")]);
    let string = edit(FILES, &[("    \"b.txt\",\n", "    \"b.txt\",\n    \"ß→.txt\",\n")]);
    let timer = edit(IMPORTS, &[(OVEN, OVEN_TIMER)]);
    let no_oven = edit(IMPORTS, &[(OVEN, "// größer →\n")]);
    let [loading, urgent] = [NO_LOADING, NO_URGENT].map(|e| edit(CARD, e));
    for (paths, texts) in [
        (JSX, [PAGE, &gone, &page]),
        (PY, [FILES, PATHS, &string]),
        (TS, [IMPORTS, &timer, &no_oven]),
        (TS, [CARD, &loading, &urgent]),
    ] {
        each_way(paths, texts, |_, _| {});
        let longest = texts.iter().map(|t| t.chars().count()).max().unwrap();
        for n in (0..longest).step_by(23) {
            let [b, o, t] = texts.map(|s| cut(s, n));
            each_way(&paths[..1], [&b, &o, &t], |_, _| {});
            each_way(&paths[..1], [texts[0], &o, texts[2]], |_, _| {});
        }
        each_way(paths, ["", texts[1], texts[2]], |_, _| {});
        each_way(paths, [texts[0], "", texts[2]], |_, _| {});
    }
}
