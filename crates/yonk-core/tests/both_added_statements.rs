//! Both sides add a statement of their own at the same place, in a run of
//! statements of that shape (bead yonk-bmcju).

use std::path::Path;
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files(Path::new(path), base, ours, theirs, &MergeOptions::default()).expect("merge")
}

fn line_conflicts(why: &str, base: &str, x: &str, y: &str) {
    assert!(
        !merge_lines(base, x, y, &Labels::default()).is_clean(),
        "{why}: the line merge is clean, so this case tests nothing"
    );
}

/// A file made of a head, the added lines and a tail.
type File = [&'static str; 2];

fn with(file: File, added: &str) -> String {
    [file[0], added, file[1]].concat()
}

const GO: File = [
    "package check

func removed(name, value string) {
	report(name, value)
}

func (c *Checker) options(options *Options, old bool) {
	if options.Strict.IsFalse() {
		removed(\"strict\", \"false\")
	}

",
    "	c.finish(options)
}
",
];

const PY: File = [
    "from app.options import FLAG_DISK, FLAG_LIVE, register

# Mail
register(\"mail.host\", default=\"localhost\", flags=FLAG_DISK)

# Alerts
register(
    \"alerts.limit\",
    default=10,
    flags=FLAG_DISK | FLAG_LIVE,
)
",
    "# Alerts - end


def load():
    return FLAG_LIVE
",
];

const GO_X: &str = "	if options.Target == core.TargetOld {
		removed(\"target\", \"old\")
	}

";
const GO_Y: &str = "	// Gone since version 7.
	if !options.Legacy.IsUnknown() {
		removed(\"legacy\", \"\")
	}

";
const PY_X: &str = "
# Sources that are tracked.
# They become tags.
register(
    \"alerts.sources\",
    type=Sequence,
    default=[],
    flags=FLAG_LIVE,
)
";
const PY_Y: &str = "
# Alerts compared a day. 0 turns it off.
register(\"alerts.shadow.daily-limit\", type=Int, default=0, flags=FLAG_LIVE)
";

/// Both side orders keep both statements, ours first.
fn keeps(why: &str, path: &str, file: File, x: &str, y: &str) {
    let [base, ours, theirs] = ["", x, y].map(|l| with(file, l));
    line_conflicts(why, &base, &ours, &theirs);
    for (o, t, a, b) in [(&ours, &theirs, x, y), (&theirs, &ours, y, x)] {
        let want = with(file, &[a, b].concat());
        assert_eq!(merge(path, &base, o, t), MergeOutcome::Clean(want), "{why}");
    }
}

fn stays_files(why: &str, path: &str, [base, x, y]: [&str; 3]) {
    line_conflicts(why, base, x, y);
    for (o, t) in [(x, y), (y, x)] {
        let got = merge(path, base, o, t);
        assert!(got.conflicts() > 0, "{why}: {}", got.text());
    }
}

fn stays(why: &str, path: &str, file: File, x: &str, y: &str) {
    let [base, x, y] = ["", x, y].map(|l| with(file, l));
    stays_files(why, path, [&base, &x, &y]);
}

fn go_if(condition: &str, body: &str) -> String {
    format!("\tif {condition} {{\n\t\t{body}\n\t}}\n\n")
}

#[test]
fn keeps_two_go_blocks() {
    keeps("go", "a.go", GO, GO_X, GO_Y);
}

#[test]
fn keeps_two_commented_python_calls() {
    keeps("py", "a.py", PY, PY_X, PY_Y);
}

#[test]
fn keeps_both_beside_unrelated_edits() {
    let edit = |s: &str| s.replace("report(name, value)", "report(value, name)");
    let [base, x, y] = ["", GO_X, GO_Y].map(|l| with(GO, l));
    // `removed` itself is not to be touched, another function is.
    let extra = "\nfunc other() int {\n\treturn 1\n}\n";
    let more = |s: &str| [s, extra].concat();
    let (base, y) = (more(&base), more(&y));
    let x = more(&x).replace("return 1", "return 2");
    line_conflicts("edit", &base, &x, &y);
    let want = more(&with(GO, &[GO_X, GO_Y].concat())).replace("return 1", "return 2");
    assert_eq!(merge("a.go", &base, &x, &y), MergeOutcome::Clean(want));
    stays_files("callee edited", "a.go", [&base, &edit(&x), &y]);
}

#[test]
fn go_blocks_that_must_stay_a_conflict() {
    let legacy = "!options.Legacy.IsUnknown()";
    let call = "removed(\"target\", \"old\")";
    let cases = [
        ("same condition", go_if(legacy, call)),
        ("negated condition", go_if("options.Legacy.IsUnknown()", call)),
        ("reads a part of it", go_if("options == nil", call)),
        ("same key", go_if("options.Target", "removed(\"legacy\", \"x\")")),
        ("return", go_if("options.Target", "return")),
        ("call and return", go_if("options.Target", "removed(\"target\", \"old\")\n\t\treturn")),
        ("break", go_if("options.Target", "break")),
        ("panic", go_if("options.Target", "panic(\"target\")")),
        ("writes what the other reads", go_if("options.Target", "options.Legacy = nil")),
        ("method callee", go_if("options.Target", "c.removed(\"target\", \"old\")")),
        ("another function", go_if("options.Target", "reset(\"target\", \"old\")")),
        ("argument that is no literal", go_if("options.Target", "removed(\"target\", next())")),
        ("condition that calls", go_if("options.Clear()", call)),
        ("condition that calls a function", go_if("ready(options)", call)),
        ("initializer", go_if("options := next(); options.Target", call)),
        (
            "else",
            go_if("options.Target", "removed(\"target\", \"old\")\n\t} else {\n\t\tremoved(\"target\", \"new\")"),
        ),
        ("two statements", [GO_X, &go_if("options.Base", "removed(\"base\", \"\")")].concat()),
        ("blank line on one side only", GO_X.trim_end().to_owned() + "\n"),
        ("no if", "\tremoved(\"target\", \"old\")\n\n".to_owned()),
        ("directive", format!("\t//go:generate x\n{GO_X}")),
        ("loose comment", format!("\t// Targets.\n\n{GO_X}")),
    ];
    for (why, x) in &cases {
        stays(why, "a.go", GO, x, GO_Y);
    }
}

#[test]
fn python_calls_that_must_stay_a_conflict() {
    let cases = [
        ("same key", "\nregister(\"alerts.shadow.daily-limit\", type=Int, default=5)\n"),
        ("same key, other quotes", "\nregister('alerts.shadow.daily-limit', default=5)\n"),
        ("same key, other case", "\nregister(\"Alerts.Shadow.daily-limit\", default=5)\n"),
        ("raise", "\nraise ValueError(\"alerts\")\n"),
        ("break", "\nfor a in ALL:\n    break\n"),
        ("route", "\nregister(\"alerts/<id>\", default=1)\n"),
        ("no options", "\nregister(\"alerts.sources\")\n"),
        ("positional", "\nregister(\"alerts.sources\", 1)\n"),
        ("method", "\noptions.register(\"alerts.sources\", default=1)\n"),
        ("another function", "\nremove(\"alerts.sources\", default=1)\n"),
        ("value that calls", "\nregister(\"alerts.sources\", default=load())\n"),
        ("lambda", "\nregister(\"alerts.sources\", default=lambda: 1)\n"),
        ("f-string", "\nregister(\"alerts.sources\", default=f\"{pop()}\")\n"),
        ("splat", "\nregister(\"alerts.sources\", **FLAGS)\n"),
        ("sets a name", "\nFLAG_LIVE = register(\"alerts.sources\", default=1)\n"),
        ("sets a name in a value", "\nregister(\"alerts.sources\", default=(FLAG_LIVE := 1))\n"),
        ("key elsewhere", "\nregister(\"mail.host\", default=1)\n"),
        ("condition", "\nif FLAG_LIVE:\n    register(\"alerts.sources\", default=1)\n"),
        ("formatter switch", "\n# fmt: off\nregister(\"alerts.sources\", default=1)\n"),
    ];
    for (why, x) in cases {
        stays(why, "a.py", PY, x, PY_Y);
    }
}

#[test]
fn a_function_that_may_leave_stays_a_conflict() {
    for name in [
        "panicIf", "failWith", "logFatal", "raise", "throw", "must", "bail", "crash", "assert",
        "throwIf", "Must", "assertUnset",
    ] {
        let all = [with(GO, ""), with(GO, GO_X), with(GO, GO_Y)]
            .map(|s| s.replace("removed(", &format!("{name}(")));
        stays_files(name, "a.go", all.each_ref().map(String::as_str));
    }
    for name in ["raise_for", "throw", "must_set", "bail", "crash", "assert_set"] {
        let all = [with(PY, ""), with(PY, PY_X), with(PY, PY_Y)]
            .map(|s| s.replace("register", name));
        stays_files(name, "a.py", all.each_ref().map(String::as_str));
    }
}

#[test]
fn a_go_key_that_names_what_the_other_reads_stays_a_conflict() {
    let set = |condition: &str, args: &str| go_if(condition, &format!("removed({args})"));
    let verbose = set("options.Verbose", "\"trace\", \"1\"");
    // The same pair without the shared name is clean.
    let quiet = set("options.Debug", "\"quiet\", \"1\"");
    keeps("no shared name", "a.go", GO, &quiet, &verbose);
    // The last one passes the other side's key.
    for args in [
        "\"verbose\", \"1\"",
        "\"VERBOSE\", \"1\"",
        "\"options.verbose\", \"1\"",
        "\"verbose.level\", \"1\"",
        "\"level\", \"verbose\"",
        "\"level\", `verbose`",
        "\"level\", \"verb\\x6fse\"",
        "\"trace.level\", \"trace\"",
    ] {
        let x = set("options.Debug", args);
        stays(args, "a.go", GO, &x, &verbose);
    }
    for (condition, args) in [
        ("options.IsVerbose()", "\"verbose\", \"1\""),
        ("options.DailyLimit", "\"alerts.daily-limit\", \"1\""),
        ("options.DailyLimit", "\"daily_limit\", \"1\""),
        ("mode == \"verbose\"", "\"verbose\", \"1\""),
    ] {
        let [x, y] = [set("options.Debug", args), set(condition, "\"trace\", \"1\"")];
        stays(condition, "a.go", GO, &x, &y);
    }
}

#[test]
fn a_python_key_that_names_what_the_other_reads_stays_a_conflict() {
    let timeout = "\nregister(\"timeout\", default=5)\n";
    keeps("no shared name", "a.py", PY, timeout, "\nregister(\"retry\", default=cfg.tries)\n");
    for value in [
        "cfg.timeout",
        "timeout",
        "TIMEOUT",
        "FLAG_LIVE | cfg.Timeout",
        "cfg.timeout.seconds",
        "\"timeout\"",
        "[\"timeout\"]",
        "\"time\\x6fut\"",
    ] {
        let y = format!("\nregister(\"retry\", default={value})\n");
        stays(value, "a.py", PY, timeout, &y);
    }
    let dotted = "\nregister(\"mail.timeout\", default=5)\n";
    stays("dotted", "a.py", PY, dotted, "\nregister(\"retry\", default=cfg.timeout)\n");
    let long = "\nregister(\"mail.daily-limit\", default=5)\n";
    stays("dashed", "a.py", PY, long, "\nregister(\"retry\", default=DAILY_LIMIT)\n");
}

#[test]
fn the_same_go_key_in_another_spelling_stays_a_conflict() {
    for (x, y) in [
        ("\"legacy\"", "`legacy`"),
        ("\"legacy\"", "\"leg\\x61cy\""),
        ("\"legacy\"", "\"LEGACY\""),
        ("\"max-size\"", "\"max_size\""),
        ("1", "0x1"),
        ("1", "2"),
        ("'a'", "'\\x61'"),
        ("nil", "\"nil\""),
    ] {
        let [a, b] = [("options.Target", x), ("options.Base", y)]
            .map(|(condition, key)| go_if(condition, &format!("removed({key}, \"\")")));
        stays(&format!("{x} and {y}"), "a.go", GO, &a, &b);
    }
}

#[test]
fn no_run_to_join_stays_a_conflict() {
    // The statement before is not of the shape, or a comment is there.
    let call = ["package p\n\nfunc f(options *O) {\n	start()\n\n", "	end()\n}\n"];
    stays("other statement", "a.go", call, GO_X, GO_Y);
    let first = ["package p\n\nfunc f(options *O) {\n", "	end()\n}\n"];
    stays("first in the function", "a.go", first, GO_X, GO_Y);
    let other = [
        "package p\n\nfunc f(options *O) {\n	if options.A {\n		added(\"a\")\n	}\n\n",
        "	end()\n}\n",
    ];
    stays("run of another function", "a.go", other, GO_X, GO_Y);
    let comment = [
        "package p\n\nfunc f(options *O) {\n	if options.A {\n		removed(\"a\", \"\")\n	}\n	// About the end.\n",
        "	end()\n}\n",
    ];
    stays("comment just above", "a.go", comment, GO_X, GO_Y);
    let inside = ["def f():\n    register(\"a\", default=1)\n", "    end()\n"];
    let [x, y] = ["    register(\"x\", default=1)\n", "    register(\"y\", default=2)\n"];
    stays("inside a Python function", "a.py", inside, x, y);
}

#[test]
fn other_edits_that_matter_stay_a_conflict() {
    let [base, x, y] = ["", GO_X, GO_Y].map(|l| with(GO, l));
    let head = "options *Options, old bool) {\n";
    for (why, line) in [
        ("rebinds", "\toptions := load()\n"),
        ("assigns a field", "\toptions.Legacy = nil\n"),
        ("calls a method", "\toptions.Reset()\n"),
        ("takes the address", "\tfill(&options.Legacy)\n"),
        ("binds the function", "\tremoved := c.removed\n"),
    ] {
        let x = x.replace(head, &[head, line].concat());
        assert!(x.contains(line));
        stays_files(why, "a.go", [&base, &x, &y]);
    }
    let [base, x, y] = ["", PY_X, PY_Y].map(|l| with(PY, l));
    for (why, from, to) in [
        ("import", "import FLAG_DISK, ", "import ALL, FLAG_DISK, "),
        ("import all", "\n# Mail\n", "from app.flags import *\n\n# Mail\n"),
        ("assignment", "\n# Mail\n", "FLAG_LIVE = 4\n\n# Mail\n"),
        ("definition", "\n# Mail\n", "\ndef register(key, **options):\n    pass\n\n\n# Mail\n"),
    ] {
        let x = x.replacen(from, to, 1);
        assert!(x.contains(to));
        stays_files(why, "a.py", [&base, &x, &y]);
    }
}

#[test]
fn a_moved_statement_stays_a_conflict() {
    // Theirs moved the block that was at the end of the function.
    let base = with([GO[0], "	c.finish(options)\n\n	if !options.Legacy.IsUnknown() {\n		removed(\"legacy\", \"\")\n	}\n}\n"], "");
    let x = base.replacen("	c.finish", &[GO_X, "	c.finish"].concat(), 1);
    stays_files("moved", "a.go", [&base, &x, &with(GO, GO_Y)]);
}

#[test]
fn a_second_conflict_keeps_the_file_in_conflict() {
    let [base, x, y] = ["", PY_X, PY_Y].map(|l| with(PY, l));
    let x = x.replace("return FLAG_LIVE", "return 1");
    let y = y.replace("return FLAG_LIVE", "return 2");
    stays_files("second conflict", "a.py", [&base, &x, &y]);
}

#[test]
fn odd_input_never_panics() {
    let marker = "<".repeat(32) + "\n";
    type Change<'a> = (&'a str, &'a dyn Fn(&str) -> String);
    let odd: [Change; 5] = [
        ("crlf", &|s| s.replace('\n', "\r\n")),
        ("no final newline", &|s| s.trim_end().to_owned()),
        ("non-ASCII", &|s| s.replace("alerts", "älerts→").replace("target", "zïel")),
        ("marker line", &|s| [s, "/*\n", &marker, "*/\n"].concat()),
        ("syntax error", &|s| [s, "func ((\n"].concat()),
    ];
    for (path, file, x, y) in [("a.go", GO, GO_X, GO_Y), ("a.py", PY, PY_X, PY_Y)] {
        let all = ["", x, y].map(|l| with(file, l));
        for (why, change) in odd {
            let [b, o, t] = all.each_ref().map(|s| change(s));
            for (o, t) in [(&o, &t), (&t, &o)] {
                let got = merge(path, &b, o, t);
                if got.conflicts() == 0 {
                    // Nothing of either side is lost.
                    let (o, t) = (change(x), change(y));
                    for part in [o.trim(), t.trim()] {
                        assert!(got.text().contains(part), "{path} {why}: {}", got.text());
                    }
                }
            }
        }
        merge(path, "", &all[1], &all[2]);
        merge(path, &all[0], "", &all[2]);
        merge(path, &all[0], &all[1], "");
    }
}
