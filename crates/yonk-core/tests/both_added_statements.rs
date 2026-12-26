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

const GO_CLOSURE: &str = "package check

import \"app/core\"

type Checker struct{}

func (c *Checker) options(options *Options) {
	removed := func(name, value string) {
		BODY
	}
	if options.Strict.IsFalse() {
		removed(\"strict\", \"false\")
	}

ADDED	c.finish(options)
}
";

/// `level` is a variable of the package that one condition reads.
const GO_PACKAGE: &str = "package check

import \"app/core\"

var level int

func removed(name, value string) {
	BODY
}

func check(options *Options) {
	if options.Strict.IsFalse() {
		removed(\"strict\", \"false\")
	}

ADDED	finish(options)
}
";

const PY_DEF: &str = "from app.options import FLAG_LIVE

REGISTRY = {}
LEVEL = 1


def register(key, **options):
    BODY


register(\"mail.host\", default=\"localhost\")
ADDED
load()
";

/// The function called is imported, so that only other edits matter.
const PY_IMPORTED: &str = "from app.options import register

LEVEL = 1

# Mail
register(\"mail.host\", default=\"localhost\")
ADDED
load()
";

const GO_LEVEL: &str = "	if level != 0 {
		removed(\"depth\", \"some\")
	}

";
const PY_A: &str = "\nregister(\"alerts.sources\", default=5)\n";
const PY_LEVEL: &str = "\nregister(\"alerts.limit\", default=LEVEL)\n";

/// `file` with its parts filled in, each of which it must have.
fn fill(file: &str, parts: &[(&str, &str)]) -> String {
    parts.iter().fold(file.to_owned(), |s, (from, to)| {
        assert!(s.contains(from), "no {from:?} in {s}");
        s.replace(from, to)
    })
}

/// A file with this body of the called function and `more` at its end.
fn defined(file: &str, body: &str, more: &str) -> String {
    fill(file, &[("BODY", body)]) + more
}

fn both_defined(file: &str, x: &str, y: &str) -> [String; 3] {
    ["", x, y].map(|added| fill(file, &[("ADDED", added)]))
}

fn keeps_defined(why: &str, path: &str, file: &str, x: &str, y: &str) {
    let [base, ours, theirs] = both_defined(file, x, y);
    line_conflicts(why, &base, &ours, &theirs);
    for (o, t, a, b) in [(&ours, &theirs, x, y), (&theirs, &ours, y, x)] {
        let want = fill(file, &[("ADDED", &[a, b].concat())]);
        assert_eq!(merge(path, &base, o, t), MergeOutcome::Clean(want), "{why}");
    }
}

fn stays_defined(why: &str, path: &str, file: &str, x: &str, y: &str) {
    let all = both_defined(file, x, y);
    stays_files(why, path, all.each_ref().map(String::as_str));
}

#[test]
fn a_harmless_function_of_the_file_is_clean() {
    let report = "report(name, value)";
    let asks = "if name != \"\" && !(value == \"off\") {\n\t\treport(name, value)\n\t}";
    for (why, body) in [
        ("plain", report),
        ("comment that names what is read", "// Not options or level.\n\treport(name, value)"),
        ("condition on the parameters", asks),
        ("function of a package", "notes.Report(name, 1, true, nil)"),
    ] {
        let [closure, package] = [GO_CLOSURE, GO_PACKAGE].map(|file| {
            let file = fill(file, &[("\"app/core\"", "\"app/core\"\nimport \"app/notes\"")]);
            defined(&file, body, "")
        });
        keeps_defined(why, "a.go", &closure, GO_X, GO_Y);
        keeps_defined(why, "a.go", &package, GO_X, GO_LEVEL);
    }
    let var = fill(GO_CLOSURE, &[("removed := func", "var removed = func")]);
    keeps_defined("var", "a.go", &defined(&var, report, ""), GO_X, GO_Y);
}

#[test]
fn a_function_that_uses_more_than_its_parameters_stays_a_conflict() {
    let helper = "\nfunc note(name string) {\n\tseen[name] = true\n}\n";
    let max = "\nfunc note(name string) {\n\twidth = core.Max(width, len(name))\n}\n";
    let around = "\nfunc note(name string) {\n\tagain(name)\n}\n\nfunc again(name string) {\n\tnote(name)\n}\n";
    for (why, body, more) in [
        ("helper", "note(name)", helper),
        ("helper that uses the package", "note(name)", max),
        ("helper that mentions a name in a comment", "note(name)", "\nfunc note(name string) {\n\t// Not options.\n}\n"),
        ("helpers that call each other", "note(name)", around),
        ("item", "report(name[0])", ""),
        ("other variable", "report(other)", ""),
        ("other variable called", "report(name)", "\nvar report = load()\n"),
        ("method", "other.Report(name)", ""),
        ("package it reads from", "core.Report(name)", ""),
        ("string that names what is read", "report(name, \"options level\")", ""),
        ("raw string that names what is read", "report(name, `options level`)", ""),
        ("assignment", "name = value", ""),
        ("address", "report(&name)", ""),
        ("new variable", "size := len(name)\n\treport(size)", ""),
        ("return", "return", ""),
        ("deferred", "defer report(name)", ""),
        ("goroutine", "go report(name)", ""),
        ("loop", "for {\n\t\treport(name)\n\t}", ""),
        ("closure", "each(func() {})", ""),
        ("send", "changes <- name", ""),
        ("receive", "report(<-name)", ""),
        ("type argument", "report[int](name)", ""),
        ("division", "report(1 / name)", ""),
    ] {
        stays_defined(why, "a.go", &defined(GO_CLOSURE, body, more), GO_X, GO_Y);
        stays_defined(why, "a.go", &defined(GO_PACKAGE, body, more), GO_X, GO_LEVEL);
    }
    let level = defined(GO_PACKAGE, "report(level)", "");
    stays_defined("what the other reads", "a.go", &level, GO_X, GO_LEVEL);
    for file in [GO_CLOSURE, GO_PACKAGE] {
        let file = fill(file, &[("(name, value string) {", "(name, value string) bool {")]);
        let file = defined(&file, "report(name, value)", "");
        stays_defined("result", "a.go", &file, GO_X, GO_Y);
    }
    let python = defined(PY_DEF, "REGISTRY[key] = options", "");
    stays_defined("def", "a.py", &python, PY_A, PY_LEVEL);
}

#[test]
fn a_go_closure_that_writes_what_the_other_reads_stays_a_conflict() {
    for body in [
        "options.Legacy = nil",
        "options.Legacy.Reset()",
        "fill(&options.Legacy)",
        "fill(options)",
        "c.options.Legacy = nil",
        "func() { options.Legacy = nil }()",
    ] {
        stays_defined(body, "a.go", &defined(GO_CLOSURE, body, ""), GO_X, GO_Y);
    }
}

#[test]
fn a_go_function_that_writes_what_the_other_reads_stays_a_conflict() {
    for body in ["level++", "level = 2", "level += 1", "fill(&level)"] {
        stays_defined(body, "a.go", &defined(GO_PACKAGE, body, ""), GO_X, GO_LEVEL);
    }
    for (why, body, more) in [
        ("helper", "note()", "\nfunc note() {\n\tlevel++\n}\n"),
        ("method", "c.note()", "\nfunc (c *Checker) note() {\n\tlevel++\n}\n"),
        ("deferred", "defer note()", "\nfunc note() {\n\tlevel++\n}\n"),
        ("passed on", "each(note)", "\nfunc note() {\n\tlevel++\n}\n"),
        ("closure", "note()", "\nvar note = func() {\n\tlevel++\n}\n"),
        ("two away", "a()", "\nfunc a() {\n\tb()\n}\n\nfunc b() {\n\tlevel++\n}\n"),
    ] {
        stays_defined(why, "a.go", &defined(GO_PACKAGE, body, more), GO_X, GO_LEVEL);
    }
}

#[test]
fn a_go_function_whose_body_may_leave_stays_a_conflict() {
    for (body, more) in [
        ("panic(name)", ""),
        ("os.Exit(1)", ""),
        ("if name == value {\n\t\tpanic(name)\n\t}", ""),
        ("handlers[name](value)", ""),
        ("handlers[name](name, value)", ""),
        ("(panic)(name)", ""),
        ("note(name)", "\nfunc note(name string) {\n\tpanic(name)\n}\n"),
        ("c.note(name)", "\nfunc (c *Checker) note(name string) {\n\tpanic(name)\n}\n"),
    ] {
        for file in [GO_CLOSURE, GO_PACKAGE] {
            stays_defined(body, "a.go", &defined(file, body, more), GO_X, GO_Y);
        }
    }
}

#[test]
fn a_go_function_that_is_not_found_once_stays_a_conflict() {
    let report = "report(name, value)";
    let package = defined(GO_PACKAGE, report, "");
    let closure = defined(GO_CLOSURE, report, "");
    let head = "func check(options *Options) {\n";
    let definition = "func removed(name, value string) {\n\treport(name, value)\n}\n\n";
    let shadow = [head, "\tremoved := func(name, value string) {}\n"].concat();
    let elsewhere = "func other() {\n\tremoved := func(name, value string) {}\n\tremoved(\"\", \"\")\n}\n\n";
    for (why, file, from, to) in [
        ("another file", &package, definition, ""),
        ("shadowed", &package, head, shadow.as_str()),
        ("closure of another function", &package, definition, elsewhere),
        ("package variable", &package, "func removed(", "var removed = func("),
        ("parameter", &package, "check(options *Options)", "check(options *Options, removed func(a, b string))"),
        ("wrapped", &closure, "removed := func(name, value string) {\n\t\treport(name, value)\n\t}", "removed := wrap(func(name, value string) {})"),
        ("written again", &closure, "\tif options.Strict", "\tremoved = other\n\tif options.Strict"),
    ] {
        stays_defined(why, "a.go", &fill(file, &[(from, to)]), GO_X, GO_Y);
    }
}

#[test]
fn a_python_function_that_may_leave_or_write_stays_a_conflict() {
    for (body, more) in [
        ("global LEVEL\n    LEVEL += 1", ""),
        ("globals()[\"LEVEL\"] = 2", ""),
        ("raise ValueError(key)", ""),
        ("if key in REGISTRY:\n        raise ValueError(key)", ""),
        ("assert key", ""),
        ("sys.exit(1)", ""),
        ("note(key)", "\n\ndef note(key):\n    raise ValueError(key)\n"),
        ("note(key)", "\n\ndef note(key):\n    global LEVEL\n    LEVEL += 1\n"),
        ("Note(key)", "\n\nclass Note:\n    def __init__(self, key):\n        raise ValueError(key)\n"),
    ] {
        stays_defined(body, "a.py", &defined(PY_DEF, body, more), PY_A, PY_LEVEL);
    }
}

#[test]
fn a_python_function_that_is_not_found_once_stays_a_conflict() {
    let file = defined(PY_DEF, "REGISTRY[key] = options", "");
    let definition = "def register(key, **options):\n    REGISTRY[key] = options\n";
    let twice = [definition, "\n\n", definition].concat();
    for (why, to) in [
        ("nowhere", ""),
        ("decorated", "@wrap\ndef register(key, **options):\n    pass\n"),
        ("two defs", &twice),
        ("two imports", "try:\n    from a import register\nexcept ImportError:\n    from b import register\n"),
        ("import in try", "try:\n    from a import register\nfinally:\n    pass\n"),
        ("import of everything", "from a import *\nfrom b import register\n"),
        ("variable", "register = wrap(load)\n"),
        ("module", "import register\n"),
        ("import under another name", "from a import register as other\n"),
    ] {
        stays_defined(why, "a.py", &fill(&file, &[(definition, to)]), PY_A, PY_LEVEL);
    }
    let alias = fill(&file, &[(definition, "from a import add as register\n")]);
    keeps_defined("alias", "a.py", &alias, PY_A, PY_LEVEL);
}

/// `BODY` is what `removed` does, `ASKS` what the condition's method does.
const GO_METHOD: &str = "package check

import \"app/core\"

type Tracker struct {
	open bool
}

var count int
var problems []string

func (t *Tracker) IsFull() bool {
	ASKS
}

func removed(name, value string) {
	BODY
}

func check(options *Options, tracker *Tracker) {
	if options.Strict.IsFalse() {
		removed(\"strict\", \"false\")
	}

ADDED	finish(options)
}
";

const GO_FULL: &str = "	if tracker.IsFull() {
		removed(\"depth\", \"some\")
	}

";

#[test]
fn a_method_of_the_file_that_only_reads_other_names_is_clean() {
    for (why, asks, more) in [
        ("field", "return t.open", ""),
        ("size", "if t == nil {\n\t\treturn false\n\t}\n\treturn len(problems) > 0", ""),
        ("helper", "return t.HasRoom()", "\nfunc (t *Tracker) HasRoom() bool {\n\treturn !t.open\n}\n"),
    ] {
        let file = fill(GO_METHOD, &[("ASKS", asks)]);
        let file = defined(&file, "report(name, value)", more);
        keeps_defined(why, "a.go", &file, GO_X, GO_FULL);
    }
}

#[test]
fn a_method_that_reads_what_the_function_writes_stays_a_conflict() {
    let room = |body: &str| format!("\nfunc (t *Tracker) room() bool {{\n\t{body}\n}}\n");
    let (count, append) = ("return count > 1", "problems = append(problems, name)");
    for (asks, body, more) in [
        (count, "count++", String::new()),
        (count, "count = 2", String::new()),
        ("n := count\n\treturn n > 1", "count++", String::new()),
        (count, "note()", "\nfunc note() {\n\tcount++\n}\n".to_owned()),
        ("return t.open", "last.open = true", String::new()),
        ("return len(problems) > 0", append, String::new()),
        ("return t.room()", "count++", room(count)),
        ("return *current > 1", "count++", "\nvar current = &count\n".to_owned()),
        ("return view.IsBig()", "count++", "\nvar view = &count\n".to_owned()),
    ] {
        let file = defined(&fill(GO_METHOD, &[("ASKS", asks)]), body, &more);
        stays_defined(&format!("{asks} and {body}"), "a.go", &file, GO_X, GO_FULL);
    }
    // The same with a method that has another name to ask by.
    let file = fill(GO_METHOD, &[("IsFull", "HasErrors"), ("ASKS", "return len(problems) > 0")]);
    let errors = fill(GO_FULL, &[("tracker.IsFull", "!tracker.HasErrors")]);
    stays_defined("has", "a.go", &defined(&file, append, ""), GO_X, &errors);
}

#[test]
fn a_method_that_does_more_than_read_stays_a_conflict() {
    for (asks, more) in [
        ("panic(1)", ""),
        ("if t.open {\n\t\tpanic(1)\n\t}\n\treturn true", ""),
        ("t.open = true\n\treturn true", ""),
        ("total++\n\treturn true", ""),
        ("return t.take()", ""),
        ("return ask(&t.open)", ""),
        ("return <-t.ready", ""),
        ("return t.take()", "\nfunc (t *Tracker) take() bool {\n\tpanic(1)\n}\n"),
        ("return len(t)", "\nfunc len(t *Tracker) bool {\n\tpanic(1)\n}\n"),
    ] {
        let file = defined(&fill(GO_METHOD, &[("ASKS", asks)]), "report(name, value)", more);
        stays_defined(asks, "a.go", &file, GO_X, GO_FULL);
    }
}

#[test]
fn a_method_whose_reads_a_side_changes_stays_a_conflict() {
    let file = defined(&fill(GO_METHOD, &[("ASKS", "return count > 1")]), "report(name)", "");
    let [base, x, y] = both_defined(&file, GO_X, GO_FULL);
    let head = "tracker *Tracker) {\n";
    let x = fill(&x, &[(head, &[head, "\tcount = 5\n"].concat())]);
    stays_files("count", "a.go", [&base, &x, &y]);
}

#[test]
fn a_go_function_reached_by_another_name_stays_a_conflict() {
    let bump = "\nfunc bump(name string) {\n\tlevel++\n}\n";
    let each = "for _, h := range hooks {\n\t\th(name)\n\t}";
    for (why, body, more) in [
        ("variable", "hook(name)", "\nvar hook = bump\n"),
        ("list", each, "\nvar hooks = []func(string){bump}\n"),
        ("list passed on", "each(hooks, name)", "\nvar hooks = []func(string){bump}\n"),
        ("map passed on", "each(hooks, name)", "\nvar hooks = map[string]func(string){\"a\": bump}\n"),
        ("two names", "each(second)", "\nvar first = bump\nvar second = first\n"),
        ("local", "hook := bump\n\thook(name)", ""),
        ("local passed on", "hook := bump\n\teach(hook)", ""),
        ("set later", "each(hook)", "\nvar hook func(string)\n\nfunc init() {\n\thook = bump\n}\n"),
        ("only declared", "hook(name)", "\nvar hook func(string)\n"),
        ("not followed", "hook(name)", "\nvar hook = load()\n"),
        ("item set later", "each(hooks)", "\nvar hooks [1]func(string)\n\nfunc init() {\n\thooks[0] = bump\n}\n"),
        ("field", "c.hook(name)", "\nvar c = Config{hook: bump}\n"),
        ("field set later", "c.hook(name)", "\nfunc init() {\n\tc.hook = bump\n}\n"),
        ("given to a method", "registry.Run(name)", "\nfunc init() {\n\tregistry.Add(bump)\n}\n"),
        ("object passed on", "each(c)", "\nfunc init() {\n\tc.hook = bump\n}\n"),
        ("field and method", "c.hook(name)", "\nvar c = Config{hook: bump}\n\nfunc (o *Other) hook(name string) {}\n"),
        ("pointer", "*current = 2", "\nvar current = &level\n"),
        ("pointer passed on", "fill(current)", "\nvar current = &level\n"),
        ("parameter set", "note(nil)", "\nfunc note(hook func(string)) {\n\thook = bump\n\teach(hook)\n}\n"),
    ] {
        let file = defined(GO_PACKAGE, body, &[more, bump].concat());
        stays_defined(why, "a.go", &file, GO_X, GO_LEVEL);
    }
}

#[test]
fn a_python_function_reached_by_another_name_stays_a_conflict() {
    let bump = "\n\ndef bump(key):\n    global LEVEL\n    LEVEL += 1\n";
    let head = "def register(key, **options)";
    let default = "def register(key, hook=bump, **options)";
    let typed = "def register(key, hook: Hook = bump, **options)";
    let none = "def register(key, hook=None, **options)";
    let each = "for hook in HOOKS:\n        hook(key)";
    for (why, signature, body, more) in [
        ("variable", head, "hook(key)", "\n\nhook = bump\n"),
        ("list", head, each, "\n\nHOOKS = [bump]\n"),
        ("list passed on", head, "each(HOOKS)", "\n\nHOOKS = [bump]\n"),
        ("item added", head, "each(HOOKS)", "\n\nHOOKS = []\nHOOKS.append(bump)\n"),
        ("dict passed on", head, "each(HOOKS)", "\n\nHOOKS = {\"a\": bump}\n"),
        ("default", default, "hook(key)", ""),
        ("default passed on", default, "each(hook)", ""),
        ("typed default", typed, "each(hook)", ""),
        ("parameter set", none, "hook = bump\n    each(hook)", ""),
        ("plain parameter set", "def register(key, hook, **options)", "hook = bump\n    each(hook)", ""),
        ("set by a function", head, "each(HOOK)", "\n\ndef use():\n    global HOOK\n    HOOK = bump\n"),
        ("attribute", head, "app.hook(key)", "\n\napp.hook = bump\n"),
        ("object passed on", head, "each(app)", "\n\napp.hook = bump\n"),
        ("lambda", head, "hook(key)", "\n\nhook = lambda key: bump(key)\n"),
        ("wrapped helper", head, "note(key)", "\n\n@around(bump)\ndef note(key):\n    pass\n"),
    ] {
        let file = fill(PY_DEF, &[(head, signature)]);
        let file = defined(&file, body, &[bump, more].concat());
        stays_defined(why, "a.py", &file, PY_A, PY_LEVEL);
    }
}

#[test]
fn a_python_property_that_the_function_changes_stays_a_conflict() {
    let more = "\n\nclass Config:\n    @property\n    def limit(self):\n        return LEVEL\n";
    let file = defined(PY_DEF, "global LEVEL\n    LEVEL += 1", more);
    let y = "\nregister(\"alerts.max\", default=cfg.limit)\n";
    stays_defined("property", "a.py", &file, PY_A, y);
}

#[test]
fn a_name_of_the_file_that_would_have_to_be_followed_stays_a_conflict() {
    let note = "\nfunc note(name string) {\n\treport(name)\n}\n";
    for (why, body, more) in [
        ("list", "each(hooks)", "\nvar hooks = []func(string){note}\n"),
        ("method and field", "c.note(name)", "\nvar d = Config{note: size}\n\nfunc (c *Checker) note(name string) {}\n"),
        ("a field has its name", "once()", "\nvar once = core.Memoize(func() int { return 1 })\nvar d = Config{once: size, two: level > 1}\n"),
        ("computed from it", "report(big, max)", "\nvar big = level > 1\nvar max = size(level)\n"),
        ("wrapped closure", "once()", "\nvar once = core.Memoize(func() int { return 1 })\n"),
        ("hidden by a parameter", "note(name)", "\nfunc other() {\n\tname := level\n\treport(name)\n}\n"),
    ] {
        let file = defined(GO_PACKAGE, body, &[more, note].concat());
        stays_defined(why, "a.go", &file, GO_X, GO_LEVEL);
    }
    // What the function does not mention does not matter.
    let once = "\nvar once = core.Memoize(func() int { return load() })\n";
    let file = defined(GO_PACKAGE, "report(name, value)", once);
    keeps_defined("package", "a.go", &file, GO_X, GO_LEVEL);
    let python = defined(PY_DEF, "each(HOOKS)", "\n\nHOOKS = [note]\n\n\ndef note(key):\n    pass\n");
    stays_defined("python", "a.py", &python, PY_A, PY_LEVEL);
}

/// `SETUP` runs before `removed`, whose body is `BODY`.
const GO_VIEW: &str = "package check

import \"app/core\"
import \"app/notes\"

type Checker struct {
	view  *View
	found bool
}

func (s *Checker) options(options *Options) {
	state := s.view.State()
	SETUP
	removed := func(name, value string) {
		BODY
	}
	if options.Strict {
		removed(\"strict\", \"false\")
	}

ADDED	finish(options)
}
";

const GO_TARGET: &str = "	if options.Target {
		removed(\"target\", \"old\")
	}

";
const GO_FOUND: &str = "	if state.Found {
		removed(\"depth\", \"some\")
	}

";

#[test]
fn an_object_that_was_given_another_stays_a_conflict() {
    let setups = [
        ("s.view.Attach(s)", "s.Reset()"),
        ("s.view.Watch(&s.found)", "s.found = true"),
        ("core.Attach(s.view, s)", "s.Reset()"),
        ("view := s.view\n\tview.Attach(s)", "s.Reset()"),
        ("s.view.OnChange(func() { s.found = true })", "s.fire(name)"),
        ("s.view.changes <- s", "s.Reset()"),
        ("s.view.Use(core.State)", "notes.Reset(core.State)"),
        ("s.view.Share(s.cfg)", "s.raw().Reset()"),
    ];
    for (setup, body) in setups {
        let file = fill(GO_VIEW, &[("SETUP", setup)]);
        stays_defined(setup, "a.go", &defined(&file, body, ""), GO_TARGET, GO_FOUND);
    }
    // It is the body that decides: this one can't reach any of them.
    let file = fill(GO_VIEW, &[("SETUP", "s.view.Attach(s)")]);
    let file = defined(&file, "report(name, value)", "");
    keeps_defined("control", "a.go", &file, GO_TARGET, GO_FOUND);
}

/// `view` is made by `VALUE`, and one condition reads it.
const GO_MADE: &str = "package check

type View struct {
	state *State
}

var state = &State{}

func newView(of *State) *View {
	return &View{state: of}
}

func cur() *State {
	return state
}

func check(options *Options) {
	view := VALUE
	removed := func(name, value string) {
		BODY
	}
	if options.Strict {
		removed(\"strict\", \"false\")
	}

ADDED	finish(options)
}

func other() {
	begin()
}
";

const GO_VIEWED: &str = "	if view.Found {
		removed(\"depth\", \"some\")
	}

";

#[test]
fn a_variable_made_by_a_call_stays_a_conflict() {
    for value in ["newView(state)", "cur()"] {
        for body in ["view.Reset()", "state.Reset()"] {
            let file = defined(&fill(GO_MADE, &[("VALUE", value)]), body, "");
            stays_defined(value, "a.go", &file, GO_TARGET, GO_VIEWED);
        }
    }
    let clear = "ALIAS.clear()";
    let class = "\n\nclass Box:\n    def __init__(self, on):\n        self.on = on\n\n    def clear(self):\n        self.on.clear()\n\n\nALIAS = Box(CFG)\n";
    let each = "for c in ALL:\n        c.clear()";
    let limit = "\nregister(\"alerts.limit\", default=CFG.limit)\n";
    for (body, more) in [(clear, class), (each, "\n\nALL = []\nALL.append(CFG)\n")] {
        let file = defined(PY_DEF, body, more);
        stays_defined(body, "a.py", &file, PY_A, limit);
    }
}

#[test]
fn a_side_that_changes_what_a_read_variable_is_made_from_stays_a_conflict() {
    for value in [
        "cur()",
        "newView(state)",
        "load(state)",
        "state.View()",
        "&View{state: state}",
        "state.view",
    ] {
        let file = fill(GO_MADE, &[("VALUE", value)]);
        let file = defined(&file, "report(name, value)", "");
        keeps_defined(value, "a.go", &file, GO_TARGET, GO_VIEWED);
        let [base, x, y] = both_defined(&file, GO_TARGET, GO_VIEWED);
        let x = fill(&x, &[("\tbegin()\n", "\tbegin()\n\tstate.Reset()\n")]);
        stays_files(value, "a.go", [&base, &x, &y]);
    }
    // `cur` by another name, as a closure, and with a result that has a name.
    let result = "func cur() *State {\n\treturn state\n}\n";
    let named = "func cur() (of *State) {\n\tof = state\n\treturn\n}\n";
    for (value, definition) in [
        ("cur()", named),
        ("get()", "func cur() *State {\n\treturn state\n}\n\nvar get = cur\n"),
        ("get()", "var get = func() *State {\n\treturn state\n}\n"),
    ] {
        let file = fill(GO_MADE, &[("VALUE", value), (result, definition)]);
        let file = defined(&file, "report(name, value)", "");
        let [base, x, y] = both_defined(&file, GO_TARGET, GO_VIEWED);
        let x = fill(&x, &[("\tbegin()\n", "\tbegin()\n\tstate.Reset()\n")]);
        stays_files(definition, "a.go", [&base, &x, &y]);
    }
}

#[test]
fn a_python_edit_that_binds_what_the_other_reads_stays_a_conflict() {
    let file = PY_IMPORTED;
    let edited = |line: &str, code: &str, y: &str| {
        let [base, x, y] = both_defined(file, PY_A, y);
        [base, fill(&x, &[(line, &[line, code].concat())]), y]
    };
    let quiet = "\nregister(\"alerts.limit\", default=OTHER)\n";
    for code in [
        "match x:\n    case LEVEL:\n        pass\n",
        "match x:\n    case [LEVEL, *_]:\n        pass\n",
        "match x:\n    case [1, *LEVEL]:\n        pass\n",
        "match x:\n    case {\"level\": LEVEL}:\n        pass\n",
        "match x:\n    case {\"level\": 1, **LEVEL}:\n        pass\n",
        "match x:\n    case Limit(level=LEVEL):\n        pass\n",
        "match x:\n    case (1 | 2) as LEVEL:\n        pass\n",
        "match x:\n    case 1, LEVEL:\n        pass\n",
        "match x:\n    case LEVEL if ready:\n        pass\n",
        "type LEVEL = int\n",
        "type LEVEL[T] = list[T]\n",
        "try:\n    pass\nexcept ValueError as LEVEL:\n    pass\n",
        "try:\n    pass\nexcept* ValueError as LEVEL:\n    pass\n",
        "for LEVEL in x:\n    pass\n",
        "with x as LEVEL:\n    pass\n",
        "LEVEL += 1\n",
    ] {
        let [base, x, y] = edited("LEVEL = 1\n", code, PY_LEVEL);
        stays_files(code, "a.py", [&base, &x, &y]);
        // The same edit is clean when the other side reads another name.
        let [base, x, y] = edited("LEVEL = 1\n", code, quiet);
        line_conflicts(code, &base, &x, &y);
        for (o, t) in [(&x, &y), (&y, &x)] {
            let got = merge("a.py", &base, o, t);
            assert_eq!(got.conflicts(), 0, "{code}: {}", got.text());
            for part in [code, PY_A, quiet] {
                assert!(got.text().contains(part), "{code}: {}", got.text());
            }
        }
    }
    // Another subject for a name that a `case` binds in every version.
    let matched = "match x:\n    case LEVEL:\n        pass\n";
    let file = fill(file, &[("LEVEL = 1\n", matched)]);
    let [base, x, y] = both_defined(&file, PY_A, PY_LEVEL);
    let x = fill(&x, &[("match x:", "match z:")]);
    stays_files("subject", "a.py", [&base, &x, &y]);
}

#[test]
fn a_go_type_switch_that_binds_what_the_other_reads_stays_a_conflict() {
    let head = "options *Options, old bool) {\n";
    let switch = "\tswitch options := v.(type) {\n\tcase int:\n\t\tnote(1)\n\t}\n";
    let [base, x, y] = ["", GO_X, GO_Y].map(|l| with(GO, l));
    let x = fill(&x, &[(head, &[head, switch].concat())]);
    stays_files("type switch", "a.go", [&base, &x, &y]);
}

#[test]
fn a_variable_that_a_case_binds_stands_for_the_subject() {
    for bound in [
        "match state:\n    case {\"level\": LEVEL}:\n        pass\n",
        "match state, x:\n    case LEVEL, 1:\n        pass\n",
        "type LEVEL = state\n",
    ] {
        let file = fill(PY_IMPORTED, &[("LEVEL = 1\n", &["begin()\n", bound].concat())]);
        let [base, x, y] = both_defined(&file, PY_A, PY_LEVEL);
        let edit = |line| fill(&x, &[("begin()\n", &["begin()\n", line].concat())]);
        stays_files(bound, "a.py", [&base, &edit("state.clear()\n"), &y]);
        // Another object may change.
        let x = edit("other.clear()\n");
        line_conflicts(bound, &base, &x, &y);
        assert_eq!(merge("a.py", &base, &x, &y).conflicts(), 0, "{bound}");
        assert_eq!(merge("a.py", &base, &y, &x).conflicts(), 0, "{bound}");
    }
}

#[test]
fn a_go_function_that_sets_the_name_the_other_reads_stays_a_conflict() {
    for body in ["setLevel(value)", "set_level(value)", "notes.SetLevel(value)"] {
        let file = fill(GO_PACKAGE, &[("\"app/core\"", "\"app/core\"\nimport \"app/notes\"")]);
        stays_defined(body, "a.go", &defined(&file, body, ""), GO_X, GO_LEVEL);
    }
    // `IsFull` asks what `setFull` sets.
    let full = "\tif options.IsFull() {\n\t\tremoved(\"room\", \"none\")\n\t}\n\n";
    let file = defined(GO_PACKAGE, "setFull(value)", "");
    stays_defined("asked", "a.go", &file, GO_LEVEL, full);
}

/// Too deep for the stack, were it read by recursion.
#[test]
fn a_very_deep_expression_stays_a_conflict() {
    let n = 20_000;
    let nested = ["(".repeat(n), "options.Target".to_owned(), ")".repeat(n)].concat();
    for (why, condition) in [
        ("parentheses", nested),
        ("negations", "!".repeat(n) + "options.Target"),
        ("&& chain", vec!["options.Target"; n].join(" && ")),
        ("path", "options".to_owned() + &".next".repeat(n)),
        ("path of a method", "options".to_owned() + &".next".repeat(n) + ".IsOpen()"),
    ] {
        let x = go_if(&condition, "removed(\"target\", \"old\")");
        stays(why, "a.go", GO, &x, GO_Y);
    }
    for (why, value) in [
        ("| chain", vec!["FLAG_LIVE"; n].join(" | ")),
        ("path", "cfg".to_owned() + &".next".repeat(n)),
        ("lists", "[".repeat(n) + &"]".repeat(n)),
    ] {
        let x = format!("\nregister(\"alerts.sources\", default={value})\n");
        stays(why, "a.py", PY, &x, PY_Y);
    }
    // As the statement before the place, that both sides have.
    let deep = vec!["options.Strict"; n].join(" && ");
    let file = fill(GO[0], &[("options.Strict.IsFalse()", &deep)]);
    let [base, x, y] = ["", GO_X, GO_Y].map(|l| [&file, l, GO[1]].concat());
    stays_files("the run", "a.go", [&base, &x, &y]);
}

#[test]
fn an_expression_of_a_usual_depth_is_clean() {
    let chain = vec!["options.Target"; 20].join(" && ");
    let x = go_if(&format!("(({chain}))"), "removed(\"target\", \"old\")");
    keeps("go", "a.go", GO, &x, GO_Y);
    let flags = vec!["cfg.flags.LIVE"; 20].join(" | ");
    let x = format!("\nregister(\"alerts.sources\", default={flags})\n");
    keeps("python", "a.py", PY, &x, PY_Y);
}
