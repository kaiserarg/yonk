//! One side moves a statement inside a Python function, the other changes it,
//! adds a call beside it or adds a condition the move passed (bead
//! yonk-cw5k9.45).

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

/// Merge both ways, after checking that the line merge conflicts.
fn both(why: &str, [base, x, y]: [&str; 3], want: Option<&str>) {
    assert!(
        !merge_lines(base, x, y, &Labels::default()).is_clean(),
        "{why}: the line merge is clean, so this case tests nothing"
    );
    assert_eq!(merge("a.py", base, x, y).as_deref(), want, "{why}");
    assert_eq!(
        merge("a.py", base, y, x).as_deref(),
        want,
        "{why} (swapped)"
    );
}

/// Edits to the base text.
type Edits<'a> = &'a [(&'a str, &'a str)];

/// Each case: why, extra edits to base (and so to every version), the mover's
/// and the other side's.
fn stays(base: &str, cases: &[(&str, Edits, Edits, Edits)]) {
    for (why, all, mover, other) in cases {
        let base = edit(base, all);
        let (x, y) = (edit(&base, mover), edit(&base, other));
        both(why, [&base, &x, &y], None);
    }
}

// A statement moved into `finally`, a call added before it.

const PROBE: &str = "\
import door
from tools import quiet


@door.guarded
async def probe(host, errors):
    gate = door.Gate()
    try:
        async with limit(5):
            await gate.open(host)
            if host.key:
                await gate.unlock(host.key)
            with quiet(door.Stuck):
                gate.shut()
    except OSError:
        errors[\"base\"] = \"closed\"
    except Exception:
        log.exception(\"Odd\")
        errors[\"base\"] = \"odd\"
    else:
        return host.name
    return None
";
const SHUT: &str = "            with quiet(door.Stuck):\n                gate.shut()\n";
const RETURN: &str = "        return host.name\n";
const FINALLY: &str = "        return host.name
    finally:
        with quiet(door.Stuck):
            gate.shut()
";
const TO_FINALLY: [(&str, &str); 2] = [(SHUT, ""), (RETURN, FINALLY)];
const KNOCK: &str = "            # Only an answer proves that it is open.
            await gate.knock()
            with quiet(door.Stuck):
                gate.shut()
";

#[test]
fn keeps_a_call_added_before_a_statement_that_moved_into_finally() {
    let added = [
        (SHUT, KNOCK),
        (
            "    except Exception:\n",
            "    except door.Locked:\n        errors[\"base\"] = \"locked\"\n    except Exception:\n",
        ),
    ];
    let x = edit(PROBE, &TO_FINALLY);
    let y = edit(PROBE, &added);
    let want = edit(&y, &TO_FINALLY);
    both("finally", [PROBE, &x, &y], Some(&want));
}

#[test]
fn additions_that_stay_a_conflict() {
    let knock: Edits = &[(SHUT, KNOCK)];
    let before = |line: &str| [line, SHUT].concat();
    let after = |line: &str| [SHUT, line].concat();
    let late = after("            await gate.knock()\n");
    let early = before("            if host.off:\n                return None\n");
    let bound = before("            state = await gate.knock()\n");
    let walrus = before("            note(state := gate.state)\n");
    let twice = before(SHUT);
    let two = [SHUT, "            gate.drop()\n"].concat();
    let two_base = [(SHUT, two.as_str())];
    let looped = "        return host.name
    for _ in range(2):
        with quiet(door.Stuck):
            gate.shut()
";
    let nested = "        return host.name
    def later():
        with quiet(door.Stuck):
            gate.shut()
";
    let changed = "        return host.name
    finally:
        with quiet(door.Stuck, door.Bent):
            gate.shut()
";
    let copied = [
        FINALLY,
        "    with quiet(door.Stuck):\n        gate.shut()\n",
    ]
    .concat();
    let noted = "            # Shut it, always.\n            with quiet(door.Stuck):\n                gate.shut()\n";
    let noted_gone = [(noted, ""), (RETURN, FINALLY)];
    let noted_knock = ["            await gate.knock()\n", noted].concat();
    let handler = (
        "    except Exception:\n",
        "    except door.Locked:\n        gate.reset()\n    except Exception:\n",
    );
    stays(
        PROBE,
        &[
            ("after it", &[], &TO_FINALLY, &[(SHUT, &late)]),
            ("an early return", &[], &TO_FINALLY, &[(SHUT, &early)]),
            ("binds a name", &[], &TO_FINALLY, &[(SHUT, &bound)]),
            ("a walrus", &[], &TO_FINALLY, &[(SHUT, &walrus)]),
            (
                "twice in the other side",
                &[],
                &TO_FINALLY,
                &[(SHUT, &twice)],
            ),
            (
                "twice in the mover",
                &[],
                &[(SHUT, ""), (RETURN, &copied)],
                knock,
            ),
            (
                "twice in base",
                &[(
                    "    return None\n",
                    "    with quiet(door.Stuck):\n        gate.shut()\n    return None\n",
                )],
                &TO_FINALLY,
                knock,
            ),
            ("into a loop", &[], &[(SHUT, ""), (RETURN, looped)], knock),
            ("into a def", &[], &[(SHUT, ""), (RETURN, nested)], knock),
            (
                "the mover changed it too",
                &[],
                &[(SHUT, ""), (RETURN, changed)],
                knock,
            ),
            (
                "a comment above",
                &[(SHUT, noted)],
                &noted_gone,
                &[(noted, &noted_knock)],
            ),
            (
                "a new handler on the way uses its name",
                &[],
                &TO_FINALLY,
                &[(SHUT, KNOCK), handler],
            ),
            (
                "a second statement left behind it",
                &two_base,
                &[(&two, "            gate.lock()\n"), (RETURN, FINALLY)],
                knock,
            ),
        ],
    );
}

// A statement moved down over others, edited by the other side.

const REPORT: &str = "\
def report(job, out):
    first = job.first
    out.send(first, 1)
    job.mark()
    job.sweep()
    tidy(job)
    return job
";
const SEND: &str = "    out.send(first, 1)\n";
const TIDY: &str = "    tidy(job)\n";
const DOWN: [(&str, &str); 2] = [
    (SEND, ""),
    (TIDY, "    tidy(job)\n    out.send(first, 1)\n"),
];

#[test]
fn edits_a_statement_where_it_moved_to() {
    let x = edit(REPORT, &DOWN);
    for new in ["out.send(first, 2)", "out.send(first, 1, level=3)"] {
        let change = [("out.send(first, 1)", new)];
        let (y, want) = (edit(REPORT, &change), edit(&x, &change));
        both(new, [REPORT, &x, &y], Some(&want));
    }
    // Inside a class, at another depth, and in non-ASCII code.
    let class = |text: &str| {
        let body: String = text.lines().map(|l| format!("    {l}\n")).collect();
        format!("class Büro:\n    größe = \"ü\"\n\n{body}")
    };
    let y = edit(REPORT, &[("first, 1", "first, \"ß\"")]);
    let want = edit(&x, &[("first, 1", "first, \"ß\"")]);
    let [base, x, y, want] = [REPORT, &x, &y, &want].map(class);
    both("method", [&base, &x, &y], Some(&want));
}

#[test]
fn keeps_a_call_added_after_a_statement_that_moved_up() {
    let up = [
        (TIDY, ""),
        (SEND, "    tidy(job)\n    out.send(first, 1)\n"),
    ];
    let x = edit(REPORT, &up);
    let after = [(TIDY, "    tidy(job)\n    audit.close()\n")];
    let y = edit(REPORT, &after);
    let want = edit(
        &x,
        &[("    job.sweep()\n", "    job.sweep()\n    audit.close()\n")],
    );
    both("up", [REPORT, &x, &y], Some(&want));
    // Before it, the call would now run after it.
    let before = [(TIDY, "    audit.close()\n    tidy(job)\n")];
    // It uses the name that the moved statement binds.
    let binds = "    size = tidy(job)\n";
    let binds_up = [
        (binds, ""),
        (SEND, "    size = tidy(job)\n    out.send(first, 1)\n"),
    ];
    let used = [(binds, "    size = tidy(job)\n    audit.close(size)\n")];
    stays(
        REPORT,
        &[
            ("before it", &[], &up, &before),
            ("uses what it binds", &[(TIDY, binds)], &binds_up, &used),
        ],
    );
}

#[test]
fn edits_that_stay_a_conflict() {
    let edited: Edits = &[("first, 1", "first, 2")];
    let up_and_down = [
        (SEND, ""),
        ("    tidy(job)\n", ""),
        ("    job.mark()\n", "    job.mark()\n    tidy(job)\n"),
        (
            "    job.sweep()\n",
            "    job.sweep()\n    out.send(first, 1)\n",
        ),
    ];
    let binds = "    size = out.send(first, 1)\n";
    let binds_down: Edits = &[
        (binds, ""),
        (TIDY, "    tidy(job)\n    size = out.send(first, 1)\n"),
    ];
    let binds_used = [binds, "    note(size)\n"].concat();
    let long = "    out.send(first, \"\"\"a\n    b\"\"\")\n";
    let long_down = ["    tidy(job)\n", long].concat();
    let sweep: Edits = &[
        ("first, 1", "first, 2"),
        ("    job.sweep()\n", "    first = job.sweep()\n"),
    ];
    let big = "    if job.big:\n        job.grow()\n        job.pack()\n";
    let tail = "    job.tail()\n";
    let with_if = [TIDY, "    job.rest()\n", big, tail].concat();
    let big_tail = [big, "        job.tail()\n"].concat();
    let big_and_tail = [big, tail].concat();
    stays(
        REPORT,
        &[
            (
                "a second statement pulled into an `if` that got a condition",
                &[(TIDY, &with_if)],
                &[
                    (SEND, ""),
                    (TIDY, "    tidy(job)\n    out.send(first, 1)\n"),
                    (&big_and_tail, &big_tail),
                ],
                &[
                    ("first, 1", "first, 2"),
                    ("if job.big:", "if job.big and job.near:"),
                ],
            ),
            (
                "both changed it",
                &[],
                &[
                    (SEND, ""),
                    (TIDY, "    tidy(job)\n    out.send(first, 9)\n"),
                ],
                edited,
            ),
            ("two statements moved", &[], &up_and_down, edited),
            (
                "swapped with one neighbour: which one moved?",
                &[],
                &[
                    (SEND, ""),
                    (
                        "    job.mark()\n",
                        "    job.mark()\n    out.send(first, 1)\n",
                    ),
                ],
                edited,
            ),
            (
                "both moved it",
                &[],
                &DOWN,
                &[
                    (SEND, ""),
                    ("    tidy(job)\n", "    tidy(job, 1)\n"),
                    (
                        "    job.sweep()\n",
                        "    job.sweep()\n    out.send(first, 1)\n",
                    ),
                ],
            ),
            (
                "only wrapped",
                &[],
                &[(SEND, "    if first:\n        out.send(first, 1)\n")],
                edited,
            ),
            (
                "another function",
                &[],
                &DOWN,
                &[("out.send(first", "out.post(first")],
            ),
            (
                "a new call in it",
                &[],
                &DOWN,
                &[("first, 1", "first, size()")],
            ),
            (
                "a new name that is used on the way",
                &[],
                &DOWN,
                &[("first, 1", "first, job")],
            ),
            (
                "an added statement uses what it binds",
                &[(SEND, binds)],
                binds_down,
                &[(binds, &binds_used)],
            ),
            (
                "a string over two lines",
                &[(SEND, long)],
                &[(long, ""), (TIDY, &long_down)],
                &[("out.send(first, \"\"\"a", "out.send(first, \"\"\"c")],
            ),
            (
                "the other side binds its name on the way",
                &[],
                &DOWN,
                sweep,
            ),
        ],
    );
}

#[test]
fn an_edit_stays_a_conflict_when_the_other_side_may_have_moved_it_too() {
    let base: Edits = &[(
        "    out.send(first, 1)\n    job.mark()\n",
        "    job.open()\n    job.warm()\n    job.mark()\n    out.send(first, 1)\n",
    )];
    let second = "    out.send(first, 2)\n";
    let above = |line: &str| [line, "    job.open()\n"].concat();
    let (same, wrapped) = (
        above(SEND),
        above("    if job:\n        out.send(first, 1)\n"),
    );
    let (changed, kept) = (
        above("    out.send(first, 3)\n"),
        above("    n = out.send(first, 1)\n"),
    );
    let open = "    job.open()\n";
    stays(
        REPORT,
        &[
            (
                "moved up, a new one here",
                base,
                &DOWN,
                &[(SEND, second), (open, &same)],
            ),
            (
                "moved into an `if`",
                base,
                &DOWN,
                &[(SEND, second), (open, &wrapped)],
            ),
            (
                "moved and changed",
                base,
                &DOWN,
                &[(SEND, second), (open, &changed)],
            ),
            (
                "moved and its result kept",
                base,
                &DOWN,
                &[(SEND, second), (open, &kept)],
            ),
        ],
    );
}

const BUILD: &str = "\
import os
import random
from os import chdir
from random import seed as reseed


def build(job, cards):
    job.mark()
    os.system(\"make\")
    job.sweep()
    job.rest()
    try:
        job.done()
    except ValueError:
        job.fail()
";

#[test]
fn a_statement_does_not_pass_new_code_that_reaches_its_module() {
    const SWEEP: &str = "    job.sweep()\n";
    let system = "    os.system(\"make\")\n";
    let rest = |line: &str| ["    job.rest()\n", line].concat();
    let system_down = rest(system);
    let down: Edits = &[(system, ""), ("    job.rest()\n", &system_down)];
    let all = ("\"make\"", "\"make all\"");
    let added = |line: &str| format!("{SWEEP}    {line}\n");
    for line in [
        "os.environ.update(CC=\"x\")\n    os.chdir(\"/tmp\")",
        "os.chdir(\"/tmp\")",
        "chdir(\"/tmp\")",
        "job.setup(os)",
        "job.env = os.environ",
        "os.environ[\"CC\"] = \"x\"",
        "import os.path as p\n    p.reset()",
    ] {
        stays(BUILD, &[(line, &[], down, &[all, (SWEEP, &added(line))])]);
        // The other side takes such a call away.
        let old = added(line);
        stays(
            BUILD,
            &[(line, &[(SWEEP, &old)], down, &[all, (&old, SWEEP)])],
        );
    }
    let shuffle = "    random.shuffle(cards)\n";
    let shuffle_down = rest(shuffle);
    for line in ["random.seed(0)", "reseed(0)"] {
        stays(
            BUILD,
            &[(
                line,
                &[(system, shuffle)],
                &[(shuffle, ""), ("    job.rest()\n", &shuffle_down)],
                &[("(cards)", "(cards[1:])"), (SWEEP, &added(line))],
            )],
        );
    }
    // What an `except` line catches is only read, unless it takes a call.
    let x = edit(BUILD, down);
    let caught = |what: &str| {
        let new = format!("    except {what}:\n        job.stop()\n    except ValueError:\n");
        edit(BUILD, &[all, ("    except ValueError:\n", &new)])
    };
    let y = caught("(os.error, KeyError)");
    both(
        "caught",
        [BUILD, &x, &y],
        Some(&edit(
            &y,
            &[
                ("    os.system(\"make all\")\n", ""),
                (
                    "    job.rest()\n",
                    "    job.rest()\n    os.system(\"make all\")\n",
                ),
            ],
        )),
    );
    both(
        "a call in `except`",
        [BUILD, &x, &caught("os.errors()")],
        None,
    );
}

#[test]
fn a_move_between_functions_that_read_alike_stays_a_conflict() {
    let base = "\
def outer(job, out):
    def run(job):
        job.mark()
        out.send(1)
        job.sweep()
    out.add(run)
    def run(job):
        job.rest()
        job.stop()
    return run
";
    let x = edit(
        base,
        &[
            ("        out.send(1)\n", ""),
            (
                "        job.rest()\n",
                "        job.rest()\n        out.send(1)\n",
            ),
        ],
    );
    let y = edit(base, &[("send(1)", "send(2)")]);
    both("same header", [base, &x, &y], None);
}

#[test]
fn odd_texts_stay_a_conflict_and_never_panic() {
    let x = edit(REPORT, &DOWN);
    let y = edit(REPORT, &[("first, 1", "first, 2")]);
    let crlf = [REPORT, &x, &y].map(|s| s.replace('\n', "\r\n"));
    both("crlf", crlf.each_ref().map(String::as_str), None);
    // The statement ends the file, which has no final newline.
    let cut = |s: &str| s.replace("    return job\n", "").trim_end().to_owned();
    let cut = [REPORT, &x, &y].map(cut);
    both("no final newline", cut.each_ref().map(String::as_str), None);
    // A side that has no body left, or no code at all.
    for gone in [
        "def report(job, out):\n    pass\n",
        "",
        "def report(job, out):\n",
    ] {
        assert_eq!(merge("a.py", REPORT, &x, gone), None, "{gone:?}");
        assert_eq!(merge("a.py", REPORT, gone, &x), None, "{gone:?}");
    }
    // Code that already has the rule's own word in it.
    let word = [REPORT, &x, &y].map(|s| format!("{s}\n\n__yonk_moved__ = 1\n"));
    both("placeholder", word.each_ref().map(String::as_str), None);
}

// A statement moved below an `if` that both sides changed.

const START: &str = "\
@locked(
    rooms,
)
def start(room, ask):
    if known := rooms.get(room.id):
        talk = known
        fresh = False
    else:
        talk = Talk(room.id)
        fresh = True
        rooms[room.id] = talk
        announce(
            room.id,
            Event.NEW,
        )

    talk.begin = len(talk.lines)
    if ask is not None:
        talk.add(Line(ask.text))

    talk.open = True
    return talk
";
const ANNOUNCE: &str =
    "        announce(\n            room.id,\n            Event.NEW,\n        )\n";
const BODY: &str = "        talk.add(Line(ask.text))\n";
const SPLIT: &str = "        line = Line(ask.text)
        if fresh:
            talk.lines.append(line)
        else:
            talk.add(line)

    if fresh:
        announce(
            room.id,
            Event.NEW,
        )
";
const BELOW: [(&str, &str); 2] = [(ANNOUNCE, ""), (BODY, SPLIT)];
const IF: &str = "    if ask is not None:\n";
const GROWN: &str = "    # A spoken question is added later.
    if ask is not None and ask.sound is None:
";

#[test]
fn adds_a_condition_to_an_if_whose_body_the_mover_split() {
    let x = edit(START, &BELOW);
    let y = edit(START, &[(IF, GROWN)]);
    let want = edit(&x, &[(IF, GROWN)]);
    both("condition", [START, &x, &y], Some(&want));
}

#[test]
fn conditions_that_stay_a_conflict() {
    let grown: Edits = &[(IF, GROWN)];
    let or = "    if ask is not None or room.loud:\n";
    let or_grown = "    if ask is not None or room.loud and ask.sound is None:\n";
    let called = "    if ask is not None and ask.has_sound():\n";
    let other_or = "    if ask is not None or ask.sound is None:\n";
    let own_name = "    if ask is not None and room.loud:\n";
    let with_else = [BODY, "    else:\n        talk.wait()\n"].concat();
    let split_else = SPLIT.replacen(
        "            talk.add(line)\n",
        "            talk.add(line)\n    else:\n        talk.wait()\n",
        1,
    );
    let uses = SPLIT.replacen("Line(ask.text)", "Line(ask.text, ask.sound)", 1);
    let hold = "        talk.hold()\n";
    let held = [BODY, hold, ANNOUNCE].concat();
    let released = SPLIT.replacen("\n    if fresh:", &[hold, "\n    if fresh:"].concat(), 1);
    let leaks = [SPLIT, "    talk.last = line\n"].concat();
    let inside = SPLIT.replacen(
        "\n    if fresh:\n        announce(\n            room.id,\n            Event.NEW,\n        )\n",
        "        announce(\n            room.id,\n            Event.NEW,\n        )\n",
        1,
    );
    // Other code the mover pulls into the `if`, or out of it.
    // (A call: an assignment to `talk.open` conflicts for binding `talk`.)
    let open = "    talk.open()\n";
    let opens: Edits = &[("    talk.open = True\n", open)];
    let pulled = |line: &str| {
        let more = ["        ", line, "\n\n    if fresh:"].concat();
        SPLIT.replacen("\n    if fresh:", &more, 1)
    };
    let (opened, reopened) = (pulled("talk.open()"), pulled("talk.open(True)"));
    let def = "def start(room, ask):\n";
    let ring = "    ring(room)\n";
    let rung_def = [def, ring].concat();
    let rung = pulled("ring(room)");
    let with_hold = [BODY, hold].concat();
    let hold_below = [SPLIT, "    talk.hold()\n"].concat();
    stays(
        START,
        &[
            (
                "the statement after the `if` pulled into it",
                opens,
                &[(ANNOUNCE, ""), (open, ""), (BODY, &opened)],
                grown,
            ),
            (
                "the function's first statement pulled into it",
                &[(def, &rung_def)],
                &[(ANNOUNCE, ""), (ring, ""), (BODY, &rung)],
                grown,
            ),
            (
                "a statement reworded as it was pulled in",
                opens,
                &[(ANNOUNCE, ""), (open, ""), (BODY, &reopened)],
                grown,
            ),
            (
                "a statement copied into it",
                opens,
                &[(ANNOUNCE, ""), (BODY, &opened)],
                grown,
            ),
            (
                "a second statement moved out of it",
                &[(BODY, &with_hold)],
                &[(ANNOUNCE, ""), (&with_hold, &hold_below)],
                grown,
            ),
            (
                "an `or` in the old condition",
                &[(IF, or)],
                &BELOW,
                &[(or, or_grown)],
            ),
            ("a call in the new part", &[], &BELOW, &[(IF, called)]),
            ("an `or` added", &[], &BELOW, &[(IF, other_or)]),
            (
                "the new part shares a name with the moved statement",
                &[],
                &BELOW,
                &[(IF, own_name)],
            ),
            (
                "an else",
                &[(BODY, &with_else)],
                &[(ANNOUNCE, ""), (&with_else, &split_else)],
                grown,
            ),
            (
                "the new body uses what is asked",
                &[],
                &[(ANNOUNCE, ""), (BODY, &uses)],
                grown,
            ),
            (
                "the new body binds a name used after it",
                &[],
                &[(ANNOUNCE, ""), (BODY, &leaks)],
                grown,
            ),
            (
                "moved out of the `if`",
                &[(ANNOUNCE, ""), (BODY, &held)],
                &[(&held, &released)],
                grown,
            ),
            (
                "moved into the `if`",
                &[],
                &[(ANNOUNCE, ""), (BODY, &inside)],
                grown,
            ),
        ],
    );
}

// Code the mover puts into a block whose header the other side changed.

/// `REPORT` with a block of three calls below, whose first line is `header`.
/// The new code goes in the middle, so no edit touches another.
fn with_block(header: &str) -> String {
    let block = format!(
        "{TIDY}    job.rest()\n{header}        job.grow()\n        job.pack()\n        job.lift()\n        job.load()\n    job.tail()\n"
    );
    edit(REPORT, &[(TIDY, &block)])
}
const PACK: &str = "        job.pack()\n";
const SEND_IN: &str = "        job.pack()\n        out.send(first, 1)\n";
const INTO: [(&str, &str); 2] = [(SEND, ""), (PACK, SEND_IN)];

#[test]
fn edits_a_statement_that_moved_into_a_block_the_other_side_left_alone() {
    let base = with_block("    if job.big:\n");
    let change = [("first, 1", "first, 2")];
    let x = edit(&base, &INTO);
    let (y, want) = (edit(&base, &change), edit(&x, &change));
    both("into an `if`", [&base, &x, &y], Some(&want));
    // The other side changes the header of a block that nothing went into.
    let change = [
        ("first, 1", "first, 2"),
        ("if job.big:", "if not job.big:"),
    ];
    let x = edit(&base, &DOWN);
    let (y, want) = (edit(&base, &change), edit(&x, &change));
    both("not into it", [&base, &x, &y], Some(&want));
}

#[test]
fn a_statement_moved_into_a_block_with_a_changed_header_stays_a_conflict() {
    let tried = "    try:\n        job.start()\n    except ValueError:\n";
    let chain = "    if job.small:\n        job.start()\n    elif job.odd:\n        job.stop()\n    else:\n";
    let late = "    try:\n        job.start()\n    except KeyError:\n        job.stop()\n    except Exception:\n";
    let flag = "    big = job.big\n    job.wait()\n    if big:\n";
    let matched = "    match job.kind:\n      case 1:\n        job.stop()\n      case _:\n";
    for (why, header, from, to) in [
        ("negated", "    if job.big:\n", "if job.big:", "if not job.big:"),
        (
            "a condition added",
            "    if job.big:\n",
            "if job.big:",
            "if job.big and job.near:",
        ),
        (
            "a condition replaced",
            "    if job.big:\n",
            "if job.big:",
            "if job.near:",
        ),
        (
            "a `with`",
            "    with job.lock():\n",
            "with job.lock():",
            "with job.quiet():",
        ),
        ("a `for`", "    for _ in job:\n", "in job:", "in job.all:"),
        ("an `except`", tried, "except ValueError:", "except KeyError:"),
        ("the `if` of an `else`", chain, "if job.small:", "if job.near:"),
        ("an `elif` before", chain, "elif job.odd:", "elif job.near:"),
        ("an `except` before", late, "except KeyError:", "except OSError:"),
        ("a `case` before", matched, "case 1:", "case 2:"),
        (
            "what the condition reads",
            flag,
            "big = job.big\n",
            "big = not job.big\n",
        ),
        (
            "an `else` put above it",
            "    if job.big:\n",
            "        job.grow()\n",
            "        job.grow()\n    else:\n",
        ),
    ] {
        let base = with_block(header);
        stays(&base, &[(why, &[], &INTO, &[("first, 1", "first, 2"), (from, to)])]);
    }
    // Into the body of a `try` whose handler changed.
    let base = edit(
        &with_block("    try:\n"),
        &[(
            "        job.load()\n",
            "        job.load()\n    except ValueError:\n        job.stop()\n",
        )],
    );
    let other = [
        ("first, 1", "first, 2"),
        ("except ValueError:", "except KeyError:"),
    ];
    stays(&base, &[("a `try`", &[], &INTO, &other)]);
}

#[test]
fn other_code_put_into_a_block_with_a_changed_header_stays_a_conflict() {
    let base = with_block("    if job.big:\n");
    let sent = "    tidy(job)\n    out.send(first, 1)\n";
    let tail = "    job.tail()\n";
    let copied = "        job.pack()\n        job.tail()\n";
    let reworded = "        job.pack()\n        job.tail(1)\n";
    let other: Edits = &[
        ("first, 1", "first, 2"),
        ("if job.big:", "if job.big and job.near:"),
    ];
    let regrown: Edits = &[
        ("first, 1", "first, 2"),
        ("if job.big:", "if job.near:"),
    ];
    let nested =
        "        def run():\n            job.pack()\n            job.wait()\n        job.add(run)\n";
    let nested_more = "            job.pack()\n            job.tail()\n";
    for other in [other, regrown] {
        stays(
            &base,
            &[(
                "copied into a function in it",
                &[(PACK, nested)],
                &[
                    (SEND, ""),
                    (TIDY, sent),
                    ("            job.pack()\n", nested_more),
                ],
                other,
            )],
        );
        stays(
            &base,
            &[
                (
                    "copied in",
                    &[],
                    &[(SEND, ""), (TIDY, sent), (PACK, copied)],
                    other,
                ),
                (
                    "reworded as it was pulled in",
                    &[],
                    &[(SEND, ""), (TIDY, sent), (PACK, reworded), (tail, "")],
                    other,
                ),
                (
                    "pulled in",
                    &[],
                    &[(SEND, ""), (TIDY, sent), (tail, ""), (PACK, copied)],
                    other,
                ),
            ],
        );
    }
}

#[test]
fn another_changed_header_stays_a_conflict_beside_a_new_condition() {
    // The `if` gets a condition as in `START`; the moved call goes into a
    // `with` that the other side changed as well.
    let block = "    with room.lock():\n        talk.warm()\n        talk.greet()\n        talk.rest()\n    talk.open = True\n";
    let base = edit(START, &[("    talk.open = True\n", block)]);
    let split = "        line = Line(ask.text)\n        talk.lines.append(line)\n";
    let into = "        talk.greet()\n        announce(\n            room.id,\n            Event.NEW,\n        )\n";
    let mover = [
        (ANNOUNCE, ""),
        (BODY, split),
        ("        talk.greet()\n", into),
    ];
    let x = edit(&base, &mover);
    let y = edit(&base, &[(IF, GROWN)]);
    let want = edit(&x, &[(IF, GROWN)]);
    both("only the condition", [&base, &x, &y], Some(&want));
    let y = edit(&y, &[("with room.lock():", "with room.quiet():")]);
    both("the `with` too", [&base, &x, &y], None);
}
