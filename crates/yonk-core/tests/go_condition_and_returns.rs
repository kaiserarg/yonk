//! One side adds a value to a Go function's results and to its `return`s, the
//! other changes an `if` condition above one of them (bead yonk-cw5k9.8).

use std::path::Path;
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

fn merge(base: &str, ours: &str, theirs: &str) -> Option<String> {
    let opts = MergeOptions::default();
    match merge_files(Path::new("a.go"), base, ours, theirs, &opts).expect("merge") {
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
/// Why, base, one side's edits, the other side's edits.
type Case<'a> = (&'a str, &'a str, Edits<'a>, Edits<'a>);

/// Merge every case both ways. A clean one must hold both sides' edits.
fn check(cases: &[Case], clean: bool) {
    for (why, base, a, b) in cases {
        let (x, y) = (edit(base, a), edit(base, b));
        assert!(
            !merge_lines(base, &x, &y, &Labels::default()).is_clean(),
            "{why}: the line merge is clean, so this case tests nothing"
        );
        let want = clean.then(|| edit(&x, b));
        assert_eq!(merge(base, &x, &y), want, "{why}");
        assert_eq!(merge(base, &y, &x), want, "{why} (swapped)");
    }
}

/// The shape of the real files: the `if` sits right above its `return`,
/// inside another `if`.
const NESTED: &str = "package q

func (m *mgr) Offer(id string, t *task) (outcome, error) {
\tif !t.relayed() {
\t\tm.touch()
\t\tm.count(id)
\t\tif off, _ := m.hooks.Get(id); off {
\t\t\treturn idle, nil
\t\t}
\t}

\treturn m.inner.Offer(id, t)
}
";
const NESTED_RESULTS: (&str, &str) = ("(outcome, error)", "(outcome, bool, error)");
const NESTED_RETURN: (&str, &str) = ("idle, nil", "idle, false, nil");
const NESTED_IF: (&str, &str) = (
    "\t\tif off, _ := m.hooks.Get(id); off {",
    "
\t\t// Skipped by a switch.
\t\tif reg := m.engine.switches; reg != nil &&
\t\t\tskipOffer.On(reg, id) {",
);

/// The `if` is the first statement, so its edit touches the signature's, and
/// a call parts it from its `return`: `merge/header.rs` merges this one.
const FIRST: &str = "package q

func (c *manager) TrySync(id string) (string, error) {
\tif c.disabled(id) {
\t\tc.log(id)
\t\treturn noPoller, nil
\t}
\tchild := c.route(id)
\tc.count(child)
\tc.seen(child)
\treturn child.match(id)
}
";
const RESULTS: (&str, &str) = ("(string, error) {", "(string, bool, error) {");
const RETURN: (&str, &str) = ("noPoller, nil", "noPoller, false, nil");
const TRIP: (&str, &str) = ("c.disabled(id)", "c.switches.Trip(skipSync, id)");
/// Put `code` far below the changed `if`.
macro_rules! far {
    ($code:literal) => {
        ("\tc.seen(", concat!($code, "\tc.seen("))
    };
}

#[test]
fn merges_a_condition_and_a_new_result() {
    let lines = edit(
        FIRST,
        &[("(id string) (string, error)", "(\n\tid string,\n) (string, error)")],
    );
    check(
        &[
            (
                "above its return, nested",
                NESTED,
                &[NESTED_RESULTS, NESTED_RETURN],
                &[NESTED_IF],
            ),
            ("first statement", FIRST, &[RESULTS, RETURN], &[TRIP]),
            ("multi-line signature", &lines, &[RESULTS, RETURN], &[TRIP]),
            (
                "a new closure's return is its own",
                FIRST,
                &[RESULTS, RETURN],
                &[
                    TRIP,
                    far!("\tc.each(func() (string, error) {\n\t\treturn noPoller, nil\n\t})\n"),
                ],
            ),
            (
                "same results, so a new return fits",
                FIRST,
                &[("(id string)", "(id string, force bool)")],
                &[
                    TRIP,
                    far!("\tif c.full() {\n\t\treturn noPoller, nil\n\t}\n"),
                ],
            ),
        ],
        true,
    );
}

/// The other side adds code written for the old results.
#[test]
fn a_new_return_or_recursive_call_conflicts() {
    let named = edit(
        FIRST,
        &[
            ("(string, error)", "(who string, err error)"),
            ("return child.match(id)", "who, err = child.match(id)\n\treturn"),
        ],
    );
    let named_results = ("(who string, err error)", "(who string, ok bool, err error)");
    let long = edit(
        FIRST,
        &[(
            "return child.match(id)",
            "return child.match(\n\t\tid,\n\t\tc.now(),\n\t)",
        )],
    );
    let closure = edit(
        FIRST,
        &[far!(
            "\tc.each(func() (string, error) {\n\t\treturn noPoller, nil\n\t})\n"
        )],
    );
    let mine: Edits = &[RESULTS, RETURN];
    check(
        &[
            (
                "far below",
                FIRST,
                mine,
                &[
                    TRIP,
                    far!("\tif c.full() {\n\t\treturn noPoller, nil\n\t}\n"),
                ],
            ),
            (
                "inside the changed if",
                FIRST,
                mine,
                &[
                    TRIP,
                    (
                        "\t\tc.log(id)\n",
                        "\t\tif c.full() {\n\t\t\treturn \"\", errFull\n\t\t}\n\t\tc.log(id)\n",
                    ),
                ],
            ),
            (
                "a call that returns every value",
                FIRST,
                mine,
                &[
                    TRIP,
                    far!("\tif c.full() {\n\t\treturn c.wait(id)\n\t}\n"),
                ],
            ),
            (
                "a bare return",
                &named,
                &[named_results, RETURN],
                &[TRIP, far!("\tif c.full() {\n\t\treturn\n\t}\n")],
            ),
            (
                "a line inside an old return",
                &long,
                mine,
                &[TRIP, ("\t\tc.now(),\n", "\t\tc.now(),\n\t\tc.limit,\n")],
            ),
            (
                "a closure's return became the function's",
                &closure,
                mine,
                &[
                    TRIP,
                    ("\tc.each(func() (string, error) {\n", "\tif c.full() {\n"),
                    ("\t})\n", "\t}\n"),
                ],
            ),
            (
                "the function's return became a closure's",
                &named,
                &[named_results, RETURN],
                &[
                    TRIP,
                    ("\twho, err =", "\tc.each(func() {\n\twho, err ="),
                    ("\treturn\n}", "\treturn\n\t})\n\tselect {}\n}"),
                ],
            ),
            (
                "a recursive call",
                FIRST,
                mine,
                &[TRIP, far!("\twho, err := c.TrySync(child.id)\n\tc.note(who, err)\n")],
            ),
            (
                "far below, nested",
                NESTED,
                &[NESTED_RESULTS, NESTED_RETURN],
                &[
                    NESTED_IF,
                    (
                        "\n\treturn m.inner",
                        "\n\tif m.full() {\n\t\treturn idle, nil\n\t}\n\treturn m.inner",
                    ),
                ],
            ),
        ],
        false,
    );
}

/// The other side turns one closure into a plain block and one plain block
/// into a closure. The function has as many `return`s as before and none of
/// their lines changed, but they are not the same ones.
#[test]
fn a_swapped_closure_conflicts() {
    const BASE: &str = "package q

func (c *manager) TrySync(id string) (who string, err error) {
\tif c.disabled(id) {
\t\tc.log(id)
\t\treturn noPoller, nil
\t}
\tc.each(func() (string, error) {
\t\tc.log(one)
\t\treturn one, nil
\t})
\tc.count(id)
\tc.seen(id)
\tif c.n > 1 {
\t\tc.log(two)
\t\treturn
\t}
\twho = c.route(id)
\treturn
}
";
    let mine: Edits = &[
        ("(who string, err error)", "(who string, ok bool, err error)"),
        RETURN,
    ];
    // The closure's `return` sits inside one of the function's own.
    let inside = edit(
        BASE,
        &[
            ("\tc.each(func()", "\treturn c.each(func()"),
            ("\t\treturn\n", "\t\tc.stop()\n"),
        ],
    );
    check(
        &[
            (
                "one unwrapped, one wrapped",
                BASE,
                mine,
                &[
                    TRIP,
                    ("\tc.each(func() (string, error) {\n", "\tif c.n > 5 {\n"),
                    ("\t})\n", "\t}\n"),
                    ("\tif c.n > 1 {\n", "\tc.run(func() {\n"),
                    ("\t\treturn\n\t}\n", "\t\treturn\n\t})\n"),
                ],
            ),
            (
                "one unwrapped, another return deleted",
                BASE,
                mine,
                &[
                    TRIP,
                    ("\tc.each(func() (string, error) {\n", "\tif c.n > 5 {\n"),
                    ("\t})\n", "\t}\n"),
                    ("\t\treturn\n", ""),
                ],
            ),
            (
                "one wrapped",
                BASE,
                mine,
                &[
                    TRIP,
                    ("\tif c.n > 1 {\n", "\tc.run(func() {\n"),
                    ("\t\treturn\n\t}\n", "\t\treturn\n\t})\n"),
                ],
            ),
            (
                "unwrapped from inside a return",
                &inside,
                mine,
                &[
                    TRIP,
                    (
                        "\treturn c.each(func() (string, error) {\n",
                        "\tif c.n > 5 {\n",
                    ),
                    ("\t})\n", "\t}\n"),
                ],
            ),
        ],
        false,
    );
}

/// The new condition reads a name the side that changed the results removed.
#[test]
fn a_condition_on_a_removed_name_conflicts() {
    let local = edit(
        FIRST,
        &[
            ("\tif c.disabled", "\tkey := c.key(id)\n\tif c.disabled"),
            ("c.count(child)", "c.count(key)"),
        ],
    );
    let param = edit(
        FIRST,
        &[("id string", "id string, force bool"), ("c.log(id)", "c.log(force)")],
    );
    check(
        &[
            (
                "local",
                &local,
                &[
                    RESULTS,
                    RETURN,
                    ("\tkey := c.key(id)\n", ""),
                    ("c.count(key)", "c.count(child)"),
                ],
                &[("c.disabled(id)", "c.off(key)")],
            ),
            (
                "parameter",
                &param,
                &[RESULTS, RETURN, (", force bool", ""), ("c.log(force)", "c.log(id)")],
                &[("c.disabled(id)", "c.off(force)")],
            ),
        ],
        false,
    );
    // (what, the declaration, its removal, the condition that reads it)
    let decls = [
        ("const", "\nconst skipSync = 1\n", "", "c.off(skipSync)"),
        ("var", "\nvar skip = newSkip()\n", "", "skip.on(id)"),
        ("function", "\nfunc off() bool {\n\treturn true\n}\n", "", "off()"),
        (
            "method",
            "\nfunc (c *manager) off() bool {\n\treturn true\n}\n",
            "",
            "c.off()",
        ),
        (
            "field",
            "\ntype manager struct {\n\tlimit  int\n\tpaused bool\n}\n",
            "\ntype manager struct {\n\tlimit int\n}\n",
            "c.paused",
        ),
    ];
    for (why, decl, left, cond) in decls {
        let base = format!("{FIRST}{decl}");
        check(
            &[(
                why,
                &base,
                &[RESULTS, RETURN, (decl, left)],
                &[("c.disabled(id)", cond)],
            )],
            false,
        );
    }
    let import = edit(
        FIRST,
        &[("package q\n", "package q\n\nimport (\n\t\"os\"\n\t\"strings\"\n)\n\nvar host = strings.ToLower(os.Args[0])\n")],
    );
    check(
        &[(
            "import",
            &import,
            &[
                RESULTS,
                RETURN,
                ("\t\"strings\"\n", ""),
                ("strings.ToLower(os.Args[0])", "os.Args[0]"),
            ],
            &[("c.disabled(id)", "strings.Contains(id, host)")],
        )],
        false,
    );
}
