//! One side adds a statement (or an object entry) right beside one that the
//! other side changed (bead yonk-cw5k9.7).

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
fn both(why: &str, path: &str, [base, x, y]: [&str; 3], want: Option<&str>) {
    assert!(
        !merge_lines(base, x, y, &Labels::default()).is_clean(),
        "{why}: the line merge is clean, so this case tests nothing"
    );
    assert_eq!(merge(path, base, x, y).as_deref(), want, "{why}");
    assert_eq!(merge(path, base, y, x).as_deref(), want, "{why} (swapped)");
}

/// A component whose body has `lines` between two other statements. It has
/// JSX, which the rule for adjacent statements (`merge/statements.rs`) never
/// merges, so only the rule under test can.
fn body(lines: &str) -> String {
    [
        "export function Run(job: Job, q: Queue) {\n  first(job);\n",
        lines,
        "  last(job);\n  return (\n    <Panel id={job.id} />\n  );\n}\n",
    ]
    .concat()
}

/// The base line, the line the one side makes of it, and the lines the other
/// side has, in a function body.
type Case<'a> = (&'a str, &'a str, &'a str, &'a str);

fn stays(cases: &[Case]) {
    for (why, base, changed, added) in cases {
        let texts = [base, changed, added].map(|l| body(l));
        both(why, "a.tsx", texts.each_ref().map(String::as_str), None);
    }
}

const METHOD: &str = "export class Panel {
  private title(): string {
    return 'x';
  }

  private open(id: string): State {
    const compact: boolean = settings.read(NAMESPACE).get<'full' | 'none'>(LAYOUT) === 'none';
    const state: State = {
      compact,
      id
    };
    return state;
  }
}
";
const FULL: &str =
    "    const filled: boolean = settings.read(NAMESPACE).get<'full' | 'none'>(LAYOUT) === 'full';\n";
const COMPACT_END: &str = "(LAYOUT) === 'none';\n";

#[test]
fn merges_a_new_declaration_after_a_changed_type() {
    let types = ("<'full' | 'none'>", "<'full' | 'wide' | 'none'>");
    let x = edit(METHOD, &[types]);
    let grown = [COMPACT_END, FULL].concat();
    let added = [
        (COMPACT_END, grown.as_str()),
        ("      id\n", "      id,\n      filled\n"),
    ];
    let y = edit(METHOD, &added);
    let want = edit(&x, &added);
    both("method", "a.ts", [METHOD, &x, &y], Some(&want));
}

#[test]
fn merges_a_new_let_after_a_changed_type_with_other_edits() {
    let base = "\
async function run(): Promise<void> {
  let restore: ReturnType<typeof snapshot> | undefined;
  try {
    restore = snapshot(files);
    work();
  } finally {
    restore?.({ all: true });
  }
}
";
    let types = [
        ("ReturnType<typeof snapshot> |", "(() => void) |"),
        ("restore?.({ all: true })", "restore?.()"),
    ];
    let added = [
        ("undefined;\n", "undefined;\n  let started = false;\n"),
        ("    work();\n", "    work();\n    started = true;\n"),
    ];
    let (x, y) = (edit(base, &types), edit(base, &added));
    let want = edit(&x, &added);
    both("let", "a.ts", [base, &x, &y], Some(&want));
    // The same without a final newline, and with CRLF.
    let cut = [base, &x, &y, &want].map(|s| s.trim_end().to_owned());
    both("no final newline", "a.ts", [&cut[0], &cut[1], &cut[2]], Some(&cut[3]));
    let crlf = [base, &x, &y, &want].map(|s| s.replace('\n', "\r\n"));
    both("crlf", "a.ts", [&crlf[0], &crlf[1], &crlf[2]], Some(&crlf[3]));
}

const SUITE: &str = "\
import { Panel } from './Panel';

const sendMock = jest.fn();

jest.mock('./api', () => ({ send: sendMock }));

const show = () => render(<Panel open />);

describe('Panel', () => {
  let log: jest.Mock;

  beforeEach(() => {
    openMock.mockClear();
    sendMock.mockClear();
    ready = true;
  });

  test('sends', () => {
    show();
    expect(log).toHaveBeenCalled();
  });
});
";

#[test]
fn merges_a_new_call_before_a_renamed_one() {
    let suite = SUITE.replace("jest.fn();\n", "jest.fn();\nconst openMock = jest.fn();\n");
    let x = suite.replace("sendMock", "forceSendMock");
    let new = "    focusMock.mockClear();\n";
    let line = "    sendMock.mockClear();\n";
    let forced = "    forceSendMock.mockClear();\n";
    let imported = ("'./Panel';\n", "'./Panel';\nimport { focusMock } from './mocks';\n");
    let y = edit(&suite, &[imported, (line, &[new, line].concat())]);
    let want = edit(&x, &[imported, (forced, &[new, forced].concat())]);
    both("suite", "a.test.tsx", [&suite, &x, &y], Some(&want));
}

const ENTRIES: &str = "\
async function main() {
  await start(config.path, {
    tools: env.TOOLS,
    turns: env.TURNS,
  });
}
";
const REPLACED: [(&str, &str); 2] = [
    ("    tools: env.TOOLS,\n", "    minutes: env.MINUTES,\n"),
    ("    turns: env.TURNS,\n", "    args: env.ARGS,\n"),
];

/// [`ENTRIES`] with `entry` added at its end, beside [`REPLACED`].
fn entry(why: &str, base: &str, entry: &str, clean: bool) {
    let y = base.replace("env.TURNS,\n", &format!("env.TURNS,\n{entry}"));
    let x = edit(base, &REPLACED);
    let want = x.replace("env.ARGS,\n", &format!("env.ARGS,\n{entry}"));
    both(why, "a.ts", [base, &x, &y], clean.then_some(&*want));
}

#[test]
fn merges_a_new_entry_after_replaced_ones() {
    entry("path", ENTRIES, "    binary:\n      env.BINARY,\n", true);
    entry("literal", ENTRIES, "    'dry-run': true,\n", true);
}

#[test]
fn entries_that_stay_a_conflict() {
    entry("key the other side added", ENTRIES, "    args: env.OTHER,\n", false);
    entry("quoted key", ENTRIES, "    'args': env.OTHER,\n", false);
    entry("same value under two keys", ENTRIES, "    extra: env.ARGS,\n", false);
    entry("call as a value", ENTRIES, "    extra: read(),\n", false);
    entry("function as a value", ENTRIES, "    extra: () => env.X,\n", false);
    entry("shorthand", ENTRIES, "    extra,\n", false);
    entry("computed key", ENTRIES, "    [extra]: env.X,\n", false);
    entry("method", ENTRIES, "    extra() {},\n", false);
    entry("getter", ENTRIES, "    get extra() { return 1; },\n", false);
    entry("prototype", ENTRIES, "    __proto__: env.X,\n", false);
    entry("spread", ENTRIES, "    ...extra,\n", false);
    entry("comment", ENTRIES, "    // why\n    extra: env.X,\n", false);
    let spread = ENTRIES.replace("path, {\n", "path, {\n    ...defaults,\n");
    entry("spread elsewhere", &spread, "    extra: env.X,\n", false);
    // The other side changed what the new value reads.
    let base = ENTRIES.replace("  await", "  const cfg = load(1);\n  prepare();\n  await");
    let y = base.replace("env.TURNS,\n", "env.TURNS,\n    extra: cfg.x,\n");
    let x = edit(&edit(&base, &REPLACED), &[("load(1)", "load(2)")]);
    both("name changed elsewhere", "a.ts", [&base, &x, &y], None);
    // The other side gave the object to another function.
    let x = edit(&edit(ENTRIES, &REPLACED), &[("start(", "stop(")]);
    let y = ENTRIES.replace("env.TURNS,\n", "env.TURNS,\n    extra: env.X,\n");
    both("another callee", "a.ts", [ENTRIES, &x, &y], None);
    // The same with an entry between that nobody changed.
    let base = ENTRIES.replace("path, {\n", "path, {\n    cwd: env.CWD,\n");
    let x = edit(&edit(&base, &REPLACED), &[("start(", "stop(")]);
    let y = base.replace("env.TURNS,\n", "env.TURNS,\n    extra: env.X,\n");
    both("another callee, apart", "a.ts", [&base, &x, &y], None);
}

/// The controls of the conflicts below: the same component, two statements
/// that don't depend on each other.
#[test]
fn merges_independent_statements() {
    let cases = [
        ("after", "  open(1);\n", "  open(2);\n", "", "  ping();\n"),
        ("before", "  open(1);\n", "  open(2);\n", "  ping();\n", ""),
        ("two after", "  open(1);\n", "  open(2);\n", "", "  let a = 1;\n  ping(a);\n"),
        ("renamed", "  oldMock.clear();\n", "  newMock.clear();\n", "", "  ping();\n"),
        ("renamed declaration", "  const a = f(1);\n", "  const b = f(1);\n", "", "  const c = f(2);\n"),
        ("value", "  const a = f(1);\n", "  const a = f(2);\n", "", "  const c = g(1);\n"),
        ("template", "  log(`a ${job}`);\n", "  log(`b ${job}`);\n", "", "  ping();\n"),
    ];
    for (why, old, new, before, after) in cases {
        let texts = [old, new].map(body);
        let added = body(&[before, old, after].concat());
        let want = body(&[before, new, after].concat());
        both(why, "a.tsx", [&texts[0], &texts[1], &added], Some(&want));
    }
}

#[test]
fn statements_that_can_leave_the_block() {
    let (a, b) = ("  open(1);\n", "  open(2);\n");
    let cases = [
        ("return", "return;"),
        ("throw", "throw err;"),
        ("await", "await save(job);"),
        ("exit", "process.exit(1);"),
        ("abort", "abort();"),
        ("computed exit", "process['exit'](1);"),
        ("exit by way of call", "process.exit.call(process, 1);"),
        ("if with a return", "if (job) return;"),
    ];
    for (why, new) in cases {
        let texts = [a, b, &format!("{a}  {new}\n")].map(|l| body(l).replace("export f", "async f"));
        both(why, "a.tsx", texts.each_ref().map(String::as_str), None);
        let texts = [a, b, &format!("  {new}\n{a}")].map(|l| body(l).replace("export f", "async f"));
        both(why, "a.tsx", texts.each_ref().map(String::as_str), None);
    }
    for word in ["break", "continue"] {
        let lines = |l: &str| body(&format!("  for (const x of xs) {{\n    each(x);\n{l}    end(x);\n  }}\n"));
        let texts = [a, b, &format!("{a}  {word};\n")].map(lines);
        both(word, "a.tsx", texts.each_ref().map(String::as_str), None);
    }
    // The changed statement leaves it.
    stays(&[
        ("return changed", "  return one;\n", "  return two;\n", "  log(job);\n  return one;\n"),
        ("now awaits", "  open(1);\n", "  await open(1);\n", "  open(1);\n  log(job);\n"),
    ]);
}

#[test]
fn names_the_two_share() {
    stays(&[
        (
            "the new one reads the changed name",
            "  const n = size(1);\n",
            "  const n = size(2);\n",
            "  const n = size(1);\n  log(n);\n",
        ),
        (
            "the changed one reads the new name",
            "  open(one);\n",
            "  open(two);\n",
            "  const two = pick();\n  open(one);\n",
        ),
        (
            "both write one variable",
            "  total = one;\n",
            "  total = two;\n",
            "  total = one;\n  total = three;\n",
        ),
        (
            "the new one uses the name renamed away",
            "  oldMock.clear();\n",
            "  newMock.clear();\n",
            "  oldMock.clear();\n  watch(oldMock);\n",
        ),
        (
            "the renamed declaration is read by the new one",
            "  const a = make();\n",
            "  const b = make();\n",
            "  const a = make();\n  log(a);\n",
        ),
        (
            "one receiver, a changed argument",
            "  q.take(1);\n",
            "  q.take(2);\n",
            "  q.take(1);\n  q.take(3);\n",
        ),
        (
            "a name in a template",
            "  const n = size(1);\n",
            "  const n = size(2);\n",
            "  const n = size(1);\n  log(`${n}`);\n",
        ),
        (
            "text of a template changed, shared name",
            "  log(`a ${job}`);\n",
            "  log(`b ${job}`);\n",
            "  log(`a ${job}`);\n  mark(job);\n",
        ),
    ]);
}

#[test]
fn names_changed_elsewhere() {
    let base = body("  let level = pick(1);\n  prepare();\n  open(1);\n");
    let new = ("  open(1);\n", "  open(1);\n  show(level);\n");
    let x = edit(&base, &[("pick(1)", "pick(2)"), ("open(1)", "open(2)")]);
    let y = edit(&base, &[new]);
    both("the new call reads it", "a.tsx", [&base, &x, &y], None);
    // The same when the changed line is not the one with the name.
    let across = [
        ("declaration", "  const level = pick(\n    1,\n  );\n"),
        ("pattern", "  const { level } = pick(\n    1,\n  );\n"),
        ("assignment", "  level = pick(\n    1,\n  );\n"),
        ("argument", "  fill(\n    level,\n    1,\n  );\n"),
        ("function", "  const level = () => {\n    pick(\n      1,\n    );\n  };\n"),
        ("loop", "  for (const level of pick(\n    1,\n  )) {\n    open(1);\n  }\n"),
    ];
    for (why, lines) in across {
        let base = match why {
            "loop" => body(lines),
            _ => body(&[lines, "  prepare();\n  open(1);\n"].concat()),
        };
        let x = edit(&base, &[("  1,\n", "  2,\n"), ("open(1)", "open(2)")]);
        let y = edit(&base, &[("open(1);\n", "open(1);\n  show(level);\n")]);
        both(why, "a.tsx", [&base, &x, &y], None);
        // The control: the new call reads nothing of it.
        let new = ("open(1);\n", "open(1);\n  ping();\n");
        let (y, want) = (edit(&base, &[new]), edit(&x, &[("open(2);\n", "open(2);\n  ping();\n")]));
        both(why, "a.tsx", [&base, &x, &y], Some(&want));
        // The adding side changed it, and the rewrite reads it.
        let x = edit(&base, &[("open(1)", "open(level)")]);
        let y = edit(&base, &[("  1,\n", "  2,\n"), new]);
        both(why, "a.tsx", [&base, &x, &y], None);
    }
    // The adding side changed what the rewrite now reads.
    let x = edit(&base, &[("open(1)", "open(level)")]);
    let y = edit(&base, &[("pick(1)", "pick(2)"), ("open(1);\n", "open(1);\n  ping();\n")]);
    both("the rewrite reads it", "a.tsx", [&base, &x, &y], None);
    // The adding side has a new use of the name whose value changed.
    let x = edit(&base, &[("pick(1)", "pick(2)")]);
    let used = [
        ("pick(1);\n", "pick(1);\n  ping();\n"),
        ("open(1)", "open(level)"),
    ];
    let y = edit(&base, &used);
    both("a new use", "a.tsx", [&base, &x, &y], None);
    // The renaming side still uses the old name: it is another object.
    let base = body("  oldMock.clear();\n  prepare();\n  use(oldMock);\n");
    let x = edit(&base, &[("oldMock", "newMock")]);
    let y = edit(&base, &[("clear();\n", "clear();\n  ping();\n")]);
    both("old name kept", "a.tsx", [&base, &x, &y], None);
    // The adding side still uses the name the other one renamed.
    let base = body("  const a = make();\n  prepare();\n  use(a);\n");
    let x = base.replace("const a", "const b").replace("use(a)", "use(b)");
    let y = edit(&base, &[
        ("make();\n", "make();\n  ping();\n"),
        ("use(a);\n", "use(a);\n  more(a);\n"),
    ]);
    both("renamed away", "a.tsx", [&base, &x, &y], None);
}

#[test]
fn shapes_that_are_not_two_plain_statements() {
    stays(&[
        ("comment", "  open(1);\n", "  open(2);\n", "  open(1);\n  // then\n  ping();\n"),
        ("trailing comment", "  open(1);\n", "  open(2); // why\n", "  open(1);\n  ping();\n"),
        ("no semicolon", "  open(1)\n", "  open(2)\n", "  open(1)\n  ping()\n"),
        ("function", "  open(1);\n", "  open(2);\n", "  open(1);\n  each(() => ping());\n"),
        ("increment", "  open(1);\n", "  open(2);\n", "  open(1);\n  n++;\n"),
        ("delete", "  open(1);\n", "  open(2);\n", "  open(1);\n  log(delete box.x);\n"),
        ("two names", "  open(1);\n", "  open(2);\n", "  open(1);\n  const a = 1, b = 2;\n"),
        ("pattern", "  open(1);\n", "  open(2);\n", "  open(1);\n  const { a } = box;\n"),
        ("var", "  open(1);\n", "  open(2);\n", "  open(1);\n  var a = 1;\n"),
        ("another call", "  open(1);\n", "  close(2);\n", "  open(1);\n  ping();\n"),
        ("the opposite call", "  lock();\n", "  unlock();\n", "  lock();\n  write();\n"),
        ("the opposite call, before", "  lock();\n", "  unlock();\n", "  write();\n  lock();\n"),
        ("another step", "  setup();\n", "  teardown();\n", "  setup();\n  step();\n"),
        ("the opposite call, same argument", "  lock(job);\n", "  unlock(job);\n", "  lock(job);\n  write();\n"),
        ("the result of the opposite call", "  lock().done();\n", "  unlock().done();\n", "  lock().done();\n  write();\n"),
        ("another method", "  q.lock();\n", "  q.unlock();\n", "  q.lock();\n  write();\n"),
        ("another name for a literal", "  const a = 1;\n", "  const b = 1;\n", "  const a = 1;\n  ping();\n"),
        ("a line removed", "  open(1);\n  shut();\n", "  open(2);\n", "  open(1);\n  shut();\n  ping();\n"),
        ("declared twice", "  open(1);\n", "  open(2, job);\n", "  open(1);\n  const job = 1;\n"),
    ]);
    // `if (job)` without braces: only the first line is in it.
    let lines = |l: &str| body(&format!("  if (job)\n{l}"));
    let texts = ["    open(1);\n", "    open(2);\n", "    open(1);\n    ping();\n"].map(lines);
    both("brace-less if", "a.tsx", texts.each_ref().map(String::as_str), None);
    // The uses of a name declared at the start of a suite are in other units.
    let base = SUITE.replace("let log: jest.Mock;", "let log = make();");
    let x = base.replace("log", "logger");
    let y = edit(&base, &[
        ("make();\n", "make();\n  ping();\n"),
        ("  test(", "  test('logs', () => {\n    log.check();\n  });\n\n  test("),
    ]);
    let z = edit(&base, &[("make()", "make(1)")]);
    let w = edit(&base, &[("make();\n", "make();\n  let level = 1;\n")]);
    both("declared in a suite", "a.test.tsx", [&base, &z, &w], None);
    both("renamed in a suite", "a.test.tsx", [&base, &x, &y], None);
}

#[test]
fn code_the_parser_cannot_read() {
    stays(&[
        ("the new statement", "  open(1);\n", "  open(2);\n", "  open(1);\n  ping(;\n"),
        ("the new statement, before", "  open(1);\n", "  open(2);\n", "  ping(;\n  open(1);\n"),
        ("the changed statement", "  open(1);\n", "  open(2;\n", "  open(1);\n  ping();\n"),
        ("base", "  open(1;\n", "  open(2);\n", "  open(1;\n  ping();\n"),
    ]);
    entry("an entry", ENTRIES, "    extra: env.,\n", false);
}

#[test]
fn both_sides_add() {
    stays(&[(
        "ts",
        "",
        "  register('a', job);\n",
        "  register('b', job);\n",
    )]);
    let py = |l: &str| format!("def f(job):\n    first(job)\n{l}    last(job)\n");
    let go = |l: &str| format!("package p\n\nfunc f(job Job) {{\n\tfirst(job)\n{l}\tlast(job)\n}}\n");
    let texts = ["", "    register('a', job)\n", "    register('b', job)\n"].map(py);
    both("py", "a.py", texts.each_ref().map(String::as_str), None);
    let texts = ["", "\tregister(1, job)\n", "\tregister(2, job)\n"].map(go);
    both("go", "a.go", texts.each_ref().map(String::as_str), None);
}

#[test]
fn odd_text_never_panics() {
    let marks = "<".repeat(32);
    let texts = [
        "  open(1);\n".to_owned(),
        "  open(2);\n".to_owned(),
        format!("  open(1);\n  ping(`\n{marks}\n`);\n"),
    ]
    .map(|l| body(&l));
    both("marker-like line", "a.tsx", texts.each_ref().map(String::as_str), None);
    // Names outside ASCII, clean and not.
    let base = body("  const größe: A = maß(1);\n");
    let x = base.replace(": A", ": B");
    let y = edit(&base, &[("maß(1);\n", "maß(1);\n  const länge = weite();\n")]);
    let want = edit(&x, &[("maß(1);\n", "maß(1);\n  const länge = weite();\n")]);
    both("non-ASCII", "a.tsx", [&base, &x, &y], Some(&want));
    let y = edit(&base, &[("maß(1);\n", "maß(1);\n  zeige(größe);\n")]);
    both("non-ASCII, read", "a.tsx", [&base, &x, &y], None);
    // An escaped name is not compared.
    let y = edit(&base, &[("maß(1);\n", "maß(1);\n  zeige(gr\\u00f6ße);\n")]);
    both("escaped name", "a.tsx", [&base, &x, &y], None);
}
