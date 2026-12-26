//! Python: one side drops a term of the `and` condition of an `if`, the other
//! adds keyword arguments to the call right below it (bead yonk-cw5k9.61).

use std::path::Path;
use yonk_core::line::{merge_lines_with_options, DiffAlgorithm, Labels};
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

const ALGORITHMS: [DiffAlgorithm; 2] = [DiffAlgorithm::Myers, DiffAlgorithm::Histogram];

fn options(alg: DiffAlgorithm) -> MergeOptions {
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = alg;
    opts
}

fn merge(base: &str, ours: &str, theirs: &str, alg: DiffAlgorithm) -> Option<String> {
    match merge_files(Path::new("a.py"), base, ours, theirs, &options(alg)).expect("merge") {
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
/// Why, base, the edits of the side that changes the `if`, the other's.
type Case<'a> = (&'a str, &'a str, Edits<'a>, Edits<'a>);

/// Merge every case in both side orders with both diffs. A clean one must
/// hold both sides' edits.
fn check(cases: &[Case], clean: bool) {
    for (why, base, a, b) in cases {
        let (x, y) = (edit(base, a), edit(base, b));
        let want = clean.then(|| edit(&x, b));
        for alg in ALGORITHMS {
            let line = merge_lines_with_options(base, &x, &y, &Labels::default(), &options(alg).line);
            assert!(
                !line.is_clean(),
                "{why}: the line merge is clean, so this case tests nothing"
            );
            assert_eq!(merge(base, &x, &y, alg), want, "{why} ({alg:?})");
            assert_eq!(merge(base, &y, &x, alg), want, "{why} (swapped, {alg:?})");
        }
    }
}

const PY: &str = "def publish(post, user, log):
    check(post)
    draft = post.copy()

    lock(user)
    if draft is not None and user.active:
        log.record(post, user, draft)
    post.save()
    return post
";
const ELSE: &str = "def publish(post, user, log):
    check(post)
    draft = post.copy()

    lock(user)
    if draft is not None and user.active:
        log.record(post, user, draft)
    else:
        log.skip(post)
    post.save()
    return post
";
const DROP: (&str, &str) = (" and user.active", "");
const LITERAL: (&str, &str) = ("user, draft)", "user, draft, origin=\"web\")");
const NAMED: (&str, &str) = ("user, draft)", "user, draft, origin=origin)");
const SETTER: (&str, &str) = ("    lock(user)\n", "    origin = read_origin()\n    lock(user)\n");

#[test]
fn merges_a_new_literal_argument() {
    check(
        &[
            ("string", PY, &[DROP], &[LITERAL]),
            ("first term", PY, &[("draft is not None and ", "")], &[LITERAL]),
            ("number", PY, &[DROP], &[("draft)", "draft, tries=3)")]),
            ("flag", PY, &[DROP], &[("draft)", "draft, loud=True)")]),
            ("two", PY, &[DROP], &[("draft)", "draft, loud=True, by=\"x\")")]),
            ("else kept", ELSE, &[DROP], &[LITERAL]),
        ],
        true,
    );
}

#[test]
fn merges_a_new_argument_with_a_name_set_above() {
    let nested = (
        "    lock(user)\n",
        "    origin = read_origin()\n    if origin not in KNOWN:\n        origin = \"web\"\n\n    lock(user)\n",
    );
    check(
        &[
            ("name", PY, &[DROP], &[SETTER, NAMED]),
            ("nested if", PY, &[DROP], &[nested, NAMED]),
            ("else kept", ELSE, &[DROP], &[SETTER, NAMED]),
        ],
        true,
    );
}

/// The shape of the merge this rule was written for.
const REAL: &str = "def update(
    store,
    request: Request,
    item: Item | dict,
) -> Form | None:
    if isinstance(item, Item) and flags.has(item, user=request.user):
        return None

    title = item.title if isinstance(item, Item) else None

    grave = None
    if isinstance(item, dict):
        grave = item[\"id\"]
        item = None

    form = Form(data=request.data, title=title)
    before = None
    if form.ok:
        before = take_copy(item)

    try:
        with store.atomic(Grave):
            if before is not None and isinstance(item, Item):
                History.create(item, request.user, before)
            form.save()
            if grave:
                Grave.add(grave)
    except Clash:
        return None
    return form
";
const REAL_DROP: Edits = &[
    ("item: Item | dict", "item: Item"),
    ("if isinstance(item, Item) and flags", "if flags"),
    (
        "    grave = None
    if isinstance(item, dict):
        grave = item[\"id\"]
        item = None

",
        "",
    ),
    ("store.atomic(Grave)", "store.atomic(Item)"),
    (" and isinstance(item, Item)", ""),
    ("            if grave:\n                Grave.add(grave)\n", ""),
];
const REAL_ADD: Edits = &[
    (
        "    try:\n",
        "    source = request.args.get(\"from\", \"edit\")
    if source not in (\"edit\", \"agent\"):
        source = \"edit\"

    try:\n",
    ),
    (
        "                History.create(item, request.user, before)\n",
        "                History.create(
                    item, request.user, before, source=source
                )\n",
    ),
];

#[test]
fn merges_the_real_shape() {
    check(&[("real shape", REAL, REAL_DROP, REAL_ADD)], true);
    // A changed call that is given `request.data` names `request`, too.
    let form = [REAL_DROP, &[("title=title", "title=item.title")]].concat();
    check(&[("a changed call", REAL, &form, REAL_ADD)], false);
}

/// `PY` with `setup` after its first call, and with the call `call`.
fn with(setup: &str, call: &str) -> String {
    let setup = format!("    check(post)\n{setup}\n");
    edit(PY, &[("    check(post)\n", &setup), ("log.record(", &format!("{call}("))])
}

/// The new lines above the `if`: `origin` is set from `value`.
fn setter(value: &str) -> String {
    format!("    origin = {value}\n    lock(user)\n")
}

/// Words that other rules skip are plain names here: `func` and `new` are not
/// reserved in Python, and `cls` is a parameter.
#[test]
fn keeps_names_that_other_languages_reserve() {
    for word in ["cls", "func", "new"] {
        let reads = setter(&format!("{word}.origin"));
        let add: Edits = &[("    lock(user)\n", &reads), NAMED];
        let tested = &edit(PY, &[("user.active", &format!("user.active and {word}.ready"))]);
        let set = format!("    {word} = make.audit()\n");
        let changed = &with(&set, "log.record");
        let member = &with(&set, &format!("{word}.record"));
        let plain = &with(&set, word);
        let audit = ("audit", "plain");
        let keyword = format!("draft, {word}=1)");
        check(
            &[
                ("tested", tested, &[DROP], add),
                ("a tested name as keyword", tested, &[DROP], &[("draft)", &keyword)]),
                ("the setter reads a changed name", changed, &[DROP, audit], add),
                ("a member of a changed name", member, &[DROP, audit], &[LITERAL]),
                ("a changed function", plain, &[DROP, audit], &[LITERAL]),
            ],
            false,
        );
        check(
            &[
                ("nothing else changed", changed, &[DROP], add),
                ("same function", plain, &[DROP], &[LITERAL]),
            ],
            true,
        );
    }
}

/// What the added code reads is held to the same standard as the callee.
#[test]
fn keeps_a_setter_that_reads_what_the_other_side_may_have_changed() {
    let audit = ("audit", "plain");
    let reads = setter("cfg.mode");
    let add: Edits = &[("    lock(user)\n", &reads), NAMED];
    for (why, setup, change) in [
        ("import over lines", "    from audit import (\n        cfg,\n    )\n", audit),
        (
            "with over lines",
            "    with make(\n        audit,\n    ) as cfg:\n        ping()\n",
            audit,
        ),
        ("a nested def's body", "    def cfg(a):\n        audit(a)\n", audit),
        ("a nested def's decorator", "    @audit\n    def cfg(a):\n        ping()\n", audit),
        ("a nested def's parameters", "    def cfg(a, audit):\n        ping()\n", audit),
        ("a nested class", "    class cfg:\n        mode = audit\n", audit),
        ("passed on", "    audit(cfg)\n", audit),
        ("star import", "    from audit import *\n", audit),
        ("star import gone", "    from audit import *\n", ("    from audit import *\n", "    ping()\n")),
        ("in an f-string", "    audit(f\"{cfg}\")\n", audit),
    ] {
        let base = &with(setup, "log.record");
        check(&[(why, base, &[DROP, change], add)], false);
    }
    // The same setup, left alone.
    let base = &with("    with make(\n        audit,\n    ) as cfg:\n        ping(1)\n", "log.record");
    check(
        &[
            ("left alone", base, &[DROP], add),
            ("another change", base, &[DROP, ("ping(1)", "ping(2)")], add),
        ],
        true,
    );
}

/// The header above it decides whether a statement that nobody changed runs.
#[test]
fn keeps_a_changed_header_over_what_the_new_code_uses() {
    let reads = setter("cfg.mode");
    let add: Edits = &[("    lock(user)\n", &reads), NAMED];
    let slow = ("fast", "slow");
    for (why, setup) in [
        ("if", "    if fast:\n        ping()\n        NAME = audit\n"),
        ("else", "    if fast:\n        ping()\n    else:\n        NAME = audit\n"),
        ("elif", "    if post.ok:\n        ping()\n    elif fast:\n        NAME = audit\n"),
        ("for", "    for p in fast:\n        ping()\n        NAME = p\n"),
        ("with", "    with fast():\n        ping()\n        from audit import (\n            NAME,\n        )\n"),
        ("except", "    try:\n        ping()\n    except fast:\n        NAME = audit\n"),
        ("deeper", "    if fast:\n        if post.ok:\n            ping()\n            del NAME\n"),
        ("a call", "    if fast:\n        ping()\n        audit(NAME)\n"),
    ] {
        let callee = &with(&setup.replace("NAME", "log"), "log.record");
        let read = &with(&setup.replace("NAME", "cfg"), "log.record");
        let other = &with(&setup.replace("NAME", "tmp"), "log.record");
        check(
            &[
                (why, callee, &[DROP, slow], &[LITERAL]),
                (why, read, &[DROP, slow], add),
            ],
            false,
        );
        check(&[(why, other, &[DROP, slow], add)], true);
    }
    // Another member of what the setter reads.
    let member = &with("    if fast:\n        audit(cfg.user)\n", "log.record");
    check(&[("another member", member, &[DROP, slow], add)], true);
    // Not in the block: the statement after it runs either way.
    let after = &with("    if fast:\n        ping()\n    cfg = audit\n", "log.record");
    check(&[("after the block", after, &[DROP, slow], add)], true);
}

/// An `if` elsewhere that only loses a term may name what the setter reads.
#[test]
fn allows_only_a_lost_term_that_reads_other_members() {
    let quick = |test: &str, call: &str| {
        with(&format!("    if quick and {test}:\n        ping()\n"), call)
    };
    let gone = ("quick and ", "");
    let mode = setter("cfg.mode");
    let class = setter("cls.mode");
    let whole = setter("load(cfg)");
    let read: Edits = &[("    lock(user)\n", &mode), NAMED];
    check(
        &[
            ("another member", &quick("has(cfg.user)", "log.record"), &[DROP, gone], read),
        ],
        true,
    );
    let other = "log.record";
    check(
        &[
            ("given all of it", &quick("reset(cfg)", other), &[DROP, gone], read),
            ("the same member", &quick("cfg.mode", other), &[DROP, gone], read),
            ("a member of it", &quick("cfg.mode.on", other), &[DROP, gone], read),
            (
                "the setter reads all of it",
                &quick("has(cfg.user)", other),
                &[DROP, gone],
                &[("    lock(user)\n", &whole), NAMED],
            ),
            (
                "cls",
                &quick("has(cls.user)", other),
                &[DROP, gone],
                &[("    lock(user)\n", &class), NAMED],
            ),
            ("an f-string", &quick("has(f\"{cfg.user}\")", other), &[DROP, gone], read),
            ("negated", &quick("has(cfg.user)", other), &[DROP, ("quick and ", "not ")], read),
            ("term replaced", &quick("has(cfg.user)", other), &[DROP, ("quick", "slow")], read),
            ("term added", &quick("has(cfg.user)", other), &[DROP, ("quick", "quick and slow")], read),
            ("the callee", &quick("has(log.user)", other), &[DROP, gone], &[LITERAL]),
        ],
        false,
    );
}

/// The unit's own signature may name what the setter reads.
#[test]
fn allows_only_a_signature_that_keeps_the_parameter() {
    let long = |cfg: &str| {
        let to = format!("def publish(\n    post,\n    user,\n    log,\n    {cfg},\n    kind: Kind,\n):");
        edit(PY, &[("def publish(post, user, log):", &to)])
    };
    let called = &long("cfg: Cfg = None");
    let base = &edit(called, &[("log.record", "History.record")]);
    let kind = ("kind: Kind", "kind: str");
    let reads = setter("cfg.mode");
    let add: Edits = &[("    lock(user)\n", &reads), NAMED];
    let decorated = &format!("@route(\"/\")\n{base}");
    let nested = &with("    def inner(cfg, kind: Kind):\n        ping()\n", "log.record");
    check(
        &[
            ("another parameter", base, &[DROP, kind], add),
            ("one more", base, &[DROP, ("kind: Kind", "kind: Kind,\n    size")], add),
            ("one gone", base, &[DROP, ("    kind: Kind,\n", "")], add),
            ("decorated", decorated, &[DROP, kind], add),
        ],
        true,
    );
    check(
        &[
            ("its type", base, &[DROP, ("cfg: Cfg", "cfg: Any")], add),
            ("its default", base, &[DROP, ("= None", "= BASE")], add),
            ("starred", base, &[DROP, ("cfg: Cfg = None", "*cfg: Cfg")], add),
            ("removed", base, &[DROP, ("    cfg: Cfg = None,\n", "")], add),
            ("renamed", base, &[DROP, ("cfg: Cfg", "conf: Cfg")], add),
            ("read by a default", base, &[DROP, ("kind: Kind", "kind=cfg")], add),
            ("in the result type", base, &[DROP, ("):", ") -> cfg:")], add),
            ("the callee", called, &[DROP, kind], &[LITERAL]),
            ("another function's", nested, &[DROP, kind], add),
        ],
        false,
    );
}

#[test]
fn treats_self_as_any_other_name() {
    let base = &with("    self.tries = 1\n    ping(1)\n", "self.log.record");
    check(
        &[("self changed", base, &[DROP, ("tries = 1", "tries = 2")], &[LITERAL])],
        false,
    );
    check(
        &[
            ("nothing else changed", base, &[DROP], &[LITERAL]),
            ("another change", base, &[DROP, ("ping(1)", "ping(2)")], &[LITERAL]),
        ],
        true,
    );
}

#[test]
fn keeps_an_argument_that_reads_the_condition_or_a_change() {
    let base = &edit(PY, &[("    check(post)\n", "    check(post)\n    rate = low()\n    keep()\n")]);
    let raise = ("rate = low()", "rate = high()");
    check(
        &[
            ("reads a dropped name", PY, &[DROP], &[("draft)", "draft, by=user)")]),
            ("reads a kept name", PY, &[DROP], &[("draft)", "draft, old=draft)")]),
            ("reads a member", PY, &[DROP], &[("draft)", "draft, on=user.active)")]),
            ("keyword is a tested name", PY, &[DROP], &[("draft)", "draft, active=True)")]),
            (
                "the setter reads the condition",
                PY,
                &[DROP],
                &[("    lock(user)\n", "    origin = user.origin\n    lock(user)\n"), NAMED],
            ),
            (
                "the setter's f-string reads the condition",
                PY,
                &[DROP],
                &[("    lock(user)\n", "    origin = f\"{user}\"\n    lock(user)\n"), NAMED],
            ),
            ("reads a changed name", base, &[DROP, raise], &[("draft)", "draft, rate=rate)")]),
            (
                "the setter reads a changed name",
                base,
                &[DROP, raise],
                &[("    lock(user)\n", "    origin = rate\n    lock(user)\n"), NAMED],
            ),
            ("a name from elsewhere", PY, &[DROP], &[("draft)", "draft, origin=ORIGIN)")]),
            ("a call", PY, &[DROP], &[("draft)", "draft, origin=now())")]),
        ],
        false,
    );
}

#[test]
fn keeps_any_other_change_of_the_condition() {
    let test = "draft is not None and user.active";
    let or = &edit(PY, &[(test, "draft is not None or user.active")]);
    let three = &edit(PY, &[(test, "draft is not None and user.active and post.ok")]);
    let bind = &edit(PY, &[("user.active", "(seen := user.active)")]);
    let choice = &edit(PY, &[("user.active", "(1 if user.active else 0)")]);
    check(
        &[
            ("negated", PY, &[(test, "not (draft is not None and user.active)")], &[LITERAL]),
            ("term negated", PY, &[("user.active", "not user.active")], &[LITERAL]),
            ("kept term negated", PY, &[(test, "draft is None")], &[LITERAL]),
            ("replaced", PY, &[(test, "post.ready")], &[LITERAL]),
            ("term replaced", PY, &[("user.active", "user.staff")], &[LITERAL]),
            ("new term", PY, &[("user.active", "user.active and post.ok")], &[LITERAL]),
            ("one dropped, one new", three, &[("user.active and post.ok", "post.new")], &[LITERAL]),
            ("two dropped", three, &[(" and user.active and post.ok", "")], &[LITERAL]),
            ("reordered", three, &[(&three_test(), "post.ok and draft is not None")], &[LITERAL]),
            ("and to or", PY, &[(" and ", " or ")], &[LITERAL]),
            ("dropped from an or", or, &[(" or user.active", "")], &[LITERAL]),
            ("dropped with a new or", three, &[("user.active and", "user.active or")], &[LITERAL]),
            ("a walrus", bind, &[(" and (seen := user.active)", "")], &[LITERAL]),
            ("a choice", choice, &[(" and (1 if user.active else 0)", "")], &[LITERAL]),
            ("if to while", PY, &[("if draft is not None and user.active", "while draft is not None")], &[LITERAL]),
        ],
        false,
    );
}

fn three_test() -> String {
    "draft is not None and user.active and post.ok".to_owned()
}

#[test]
fn keeps_any_other_change_of_the_call() {
    let strings = &edit(PY, &[("post, user, draft)", "post, \"a\", \"b\")")]);
    let keyed = &edit(PY, &[("user, draft)", "user, draft, loud=True)")]);
    let lambda = &edit(PY, &[("user, draft)", "lambda a, b=1: a)")]);
    let result = &edit(PY, &[("log.record", "entry = log.record")]);
    check(
        &[
            ("positional", PY, &[DROP], &[("draft)", "draft, 7)")]),
            ("changed", PY, &[DROP], &[("user, draft)", "post, draft, origin=\"web\")")]),
            ("reordered", PY, &[DROP], &[("post, user, draft)", "user, post, draft, origin=\"web\")")]),
            ("removed", PY, &[DROP], &[("user, draft)", "user, origin=\"web\")")]),
            ("keyword's value", keyed, &[DROP], &[("loud=True", "loud=False")]),
            ("keyword twice", keyed, &[DROP], &[("loud=True", "loud=True, loud=False")]),
            ("callee", PY, &[DROP], &[("log.record(post, user, draft)", "log.write(post, user, draft, origin=\"web\")")]),
            ("strings swapped, one new", strings, &[DROP], &[("\"a\", \"b\"", "\"b\", \"a\", origin=\"web\"")]),
            ("lambda", lambda, &[DROP], &[("b=1: a", "b=1, c=2: a")]),
            ("result bound", PY, &[DROP], &[("log.record(post, user, draft)", "entry = log.record(post, user, draft, origin=\"web\")")]),
            ("a bound call", result, &[DROP], &[LITERAL]),
            ("a second statement", PY, &[DROP], &[("draft)", "draft, origin=\"web\"); stop()")]),
        ],
        false,
    );
}

/// The new argument was written for the function the call had.
#[test]
fn keeps_a_callee_the_other_side_may_have_changed() {
    let audit = ("audit", "plain");
    let extra = (", **extra", "");
    for (why, setup, call, change) in [
        ("assigned", "    log = make.audit()\n", "log.record", audit),
        ("a member assigned", "    log.record = audit\n", "log.record", audit),
        ("with", "    with make.audit() as log:\n        ping()\n", "log.record", audit),
        (
            "with over lines",
            "    with make(\n        audit,\n    ) as log:\n        ping()\n",
            "log.record",
            audit,
        ),
        ("import", "    from audit import record\n", "record", audit),
        (
            "import over lines",
            "    from audit import (\n        record,\n    )\n",
            "record",
            audit,
        ),
        ("star import", "    from audit import *\n", "record", audit),
        ("def", "    def emit(a, b, c, **extra):\n        ping()\n", "emit", extra),
        (
            "def over lines",
            "    def emit(\n        a, b, c, **extra\n    ):\n        ping()\n",
            "emit",
            extra,
        ),
        (
            "def's body",
            "    def emit(a, b, c, **more):\n        send(a, **extra)\n",
            "emit",
            extra,
        ),
        (
            "def's decorator",
            "    @audit\n    def emit(a, b, c):\n        ping()\n",
            "emit",
            audit,
        ),
        ("passed on", "    audit(log)\n", "log.record", audit),
    ] {
        let base = &with(setup, call);
        check(&[(why, base, &[DROP, change], &[LITERAL])], false);
    }
    let tested = &edit(PY, &[("user.active", "user.active and log.ready")]);
    check(&[("tested", tested, &[DROP], &[LITERAL])], false);
    // The same setup, left alone or changed elsewhere, is no reason to stop.
    let base = &with("    log = make.audit()\n    ping(1)\n", "log.record");
    check(
        &[
            ("same callee", base, &[DROP], &[LITERAL]),
            ("another change", base, &[DROP, ("ping(1)", "ping(2)")], &[LITERAL]),
        ],
        true,
    );
}

#[test]
fn keeps_a_call_both_sides_changed() {
    check(
        &[
            ("another argument", PY, &[DROP, ("draft)", "draft, loud=True)")], &[LITERAL]),
            ("an argument dropped", PY, &[DROP, ("user, draft)", "user)")], &[LITERAL]),
            ("the call deleted", PY, &[DROP, ("log.record(post, user, draft)", "pass")], &[LITERAL]),
        ],
        false,
    );
}

#[test]
fn keeps_stars() {
    let args = &edit(PY, &[("user, draft)", "user, *draft)")]);
    let kwargs = &edit(PY, &[("user, draft)", "user, **draft)")]);
    check(
        &[
            ("*args there", args, &[DROP], &[("*draft)", "*draft, origin=\"web\")")]),
            ("**kwargs there", kwargs, &[DROP], &[("**draft)", "origin=\"web\", **draft)")]),
            ("*args added", PY, &[DROP], &[("draft)", "draft, *more)")]),
            ("**kwargs added", PY, &[DROP], &[("draft)", "draft, **more)")]),
            ("*args added with a name", PY, &[DROP], &[SETTER, ("draft)", "draft, origin=origin, *more)")]),
        ],
        false,
    );
}

#[test]
fn keeps_a_changed_else() {
    let added = ("draft)\n", "draft)\n    else:\n        log.skip(post)\n");
    let added_too = ("draft)\n", "draft, origin=\"web\")\n    else:\n        log.skip(post)\n");
    let elif = ("    else:", "    elif post.ok:");
    let gone = ("    else:\n        log.skip(post)\n", "");
    let body = ("log.skip(post)", "log.skip(post, 1)");
    check(
        &[
            ("else added, if side", PY, &[DROP, added], &[LITERAL]),
            ("else added, call side", PY, &[DROP], &[added_too]),
            ("else removed, if side", ELSE, &[DROP, gone], &[LITERAL]),
            ("else removed, call side", ELSE, &[DROP], &[LITERAL, gone]),
            ("else to elif, if side", ELSE, &[DROP, elif], &[LITERAL]),
            ("else to elif, call side", ELSE, &[DROP], &[LITERAL, elif]),
            ("else body, if side", ELSE, &[DROP, body], &[LITERAL]),
            ("else body, call side", ELSE, &[DROP], &[LITERAL, body]),
        ],
        false,
    );
}

#[test]
fn keeps_a_statement_moved_into_or_out_of_the_block() {
    let two = &edit(PY, &[("draft)\n", "draft)\n        ping()\n")]);
    let into = ("    post.save()\n", "        post.save()\n");
    let out = ("        ping()\n", "    ping()\n");
    let above = ("    lock(user)\n", "");
    let below = ("user.active:\n", "user.active:\n        lock(user)\n");
    check(
        &[
            ("into, if side", PY, &[DROP, into], &[LITERAL]),
            ("into, call side", PY, &[DROP], &[LITERAL, into]),
            ("out, if side", two, &[DROP, out], &[LITERAL]),
            ("out, call side", two, &[DROP], &[LITERAL, out]),
            ("from above, call side", PY, &[DROP], &[below, above, LITERAL]),
            ("from above, if side", PY, &[below, above, DROP], &[LITERAL]),
        ],
        false,
    );
}

#[test]
fn keeps_a_name_that_may_be_unset() {
    let under_if = "def f(a, b, log):
    if b:
        start()
        warm()
    if a and b:
        log.put(a)
    done()
";
    let in_try = "def f(a, b, log):
    try:
        start()
        warm()
    except Oops:
        pass
    if a and b:
        log.put(a)
    done()
";
    let set = ("        warm()\n", "        src = load()\n        warm()\n");
    let only_nested = (
        "    lock(user)\n",
        "    if ready():\n        origin = read_origin()\n    lock(user)\n",
    );
    let arg = ("log.put(a)", "log.put(a, src=src)");
    check(
        &[
            ("set under the dropped term", under_if, &[(" and b", "")], &[set, arg]),
            ("set in a try", in_try, &[(" and b", "")], &[set, arg]),
            ("set in an inserted if", PY, &[DROP], &[only_nested, NAMED]),
        ],
        false,
    );
}

#[test]
fn keeps_a_literal_the_condition_or_a_change_holds() {
    let base = "def f(kind, live, n, log):
    mode(\"slow\")
    warm()
    if kind == \"draft\" and live:
        log.put(n)
    done()
";
    let compares = &edit(base, &[("kind == \"draft\"", "n < 10")]);
    let none = &edit(base, &[("kind == \"draft\"", "kind is None")]);
    let live = (" and live", "");
    check(
        &[
            ("a string", base, &[live], &[("put(n)", "put(n, sort=\"draft\")")]),
            ("the dropped term's", base, &[("kind == \"draft\" and ", "")], &[("put(n)", "put(n, sort=\"draft\")")]),
            ("a bound", compares, &[live], &[("put(n)", "put(n, top=9)")]),
            ("None", none, &[live], &[("put(n)", "put(n, top=None)")]),
            (
                "a string the other side changed",
                base,
                &[live, ("\"slow\"", "\"fast\"")],
                &[("put(n)", "put(n, sort=\"slow\")")],
            ),
            (
                "the setter's",
                base,
                &[live],
                &[("    warm()\n", "    src = \"draft\"\n    warm()\n"), ("put(n)", "put(n, sort=src)")],
            ),
        ],
        false,
    );
}

#[test]
fn keeps_repeated_anchors() {
    let block = "    if draft is not None and user.active:\n        log.record(post, user, draft)\n";
    let twice = &edit(PY, &[("    check(post)\n", &format!("    check(post)\n{block}"))]);
    let call = &edit(PY, &[("    post.save()\n", "    post.save()\n    log.record(post, user, draft)\n")]);
    check(
        &[
            ("the whole if twice", twice, &[DROP], &[LITERAL]),
            ("the call twice", call, &[DROP], &[LITERAL]),
        ],
        false,
    );
    // The side that drops the term already has an `if` with the new header.
    let other = &edit(PY, &[("    check(post)\n", "    if draft is not None:\n        check(post)\n")]);
    check(&[("the new header twice", other, &[DROP], &[LITERAL])], false);
}

#[test]
fn keeps_an_insertion_that_does_more_than_set_a_name() {
    let above = |text: &str| format!("{text}    lock(user)\n");
    for (why, text) in [
        ("captures the next statement", "    origin = read_origin()\n    if ready():\n"),
        ("a call", "    origin = read_origin()\n    ping()\n"),
        ("a return", "    origin = read_origin()\n    if ready():\n        return\n"),
        ("a known name", "    origin = post = read_origin()\n"),
        ("sets a known name", "    origin = read_origin()\n    post = origin\n"),
        ("a member", "    origin = read_origin()\n    self.origin = origin\n"),
        ("a walrus", "    origin = (seen := read_origin())\n"),
        ("a loop", "    origin = 1\n    while ready():\n        origin = 2\n"),
        ("one line if", "    origin = read_origin()\n    if ready(): origin = 2\n"),
        ("two on a line", "    origin = read_origin(); ping()\n"),
        ("await", "    origin = await read_origin()\n"),
    ] {
        let to = if why.starts_with("captures") {
            // `lock(user)` moves into the inserted `if`.
            format!("{text}        lock(user)\n")
        } else {
            above(text)
        };
        check(&[(why, PY, &[DROP], &[("    lock(user)\n", &to), NAMED])], false);
    }
}

/// The inserted `if` would take `warm()` out of the `if` it was in.
#[test]
fn keeps_an_insertion_that_captures_the_next_statement() {
    let base = &edit(
        PY,
        &[("    lock(user)\n", "    if post.ok:\n        warm()\n    lock(user)\n")],
    );
    let captures = (
        "        warm()\n",
        "        origin = 1\n    if ready():\n        warm()\n",
    );
    let sets = ("        warm()\n", "        origin = 1\n        warm()\n");
    check(&[("captures", base, &[DROP], &[captures, LITERAL])], false);
    check(&[("only sets", base, &[DROP], &[sets, LITERAL])], true);
}

#[test]
fn never_panics() {
    let (a, b) = (edit(PY, &[DROP]), edit(PY, &[SETTER, NAMED]));
    let last = "def f(a, b):\n    if a and b:\n";
    let cut = PY.find("post, user, draft)").unwrap() + 4;
    let crlf = |t: &str| t.replace('\n', "\r\n");
    let end = "def f(a, b, log):\n    if a and b:\n        log.put(a)";
    let versions: Vec<[String; 3]> = vec![
        [String::new(), a.clone(), b.clone()],
        [PY.into(), String::new(), b.clone()],
        [PY.into(), a.clone(), String::new()],
        [PY.into(), a[..a.len() - 30].into(), b.clone()],
        [PY[..cut].into(), a[..cut - 16].into(), b[..cut + 27].into()],
        [PY.into(), a.replace("draft)", "\"draft)"), b.replace("draft,", "'draft,")],
        [last.into(), last.replace(" and b", ""), format!("{last}        log(a, c=1)\n")],
        [last.trim_end().into(), "def f(a, b):\n    if a:".into(), format!("{last}        x")],
    ];
    for [base, x, y] in &versions {
        for alg in ALGORITHMS {
            merge(base, x, y, alg);
            merge(base, y, x, alg);
        }
    }
    // Windows line ends and no newline at the end merge as usual.
    let want = edit(&a, &[SETTER, NAMED]);
    let (x, y) = (edit(end, &[(" and b", "")]), edit(end, &[("(a)", "(a, n=1)")]));
    for alg in ALGORITHMS {
        for (base, x, y, want) in [
            (crlf(PY), crlf(&a), crlf(&b), crlf(&want)),
            (end.to_owned(), x.clone(), y.clone(), edit(&x, &[("(a)", "(a, n=1)")])),
        ] {
            assert_eq!(merge(&base, &x, &y, alg).as_ref(), Some(&want));
            assert_eq!(merge(&base, &y, &x, alg).as_ref(), Some(&want));
        }
    }
}
