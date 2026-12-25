//! `yonk check --base/--head` leaves out Python files that only the base
//! changed and that can't have a part in a finding (bead yonk-1lp83.44). The
//! output has to be the one of `YONK_CHECK_EVERY_FILE=1`, which checks every
//! file. Real git repositories and the built binary; no network.

#[path = "../src/test_support.rs"]
mod test_support;

use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// A temp git repo, removed on drop.
struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "yonk-check-far-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .expect("git is installed");
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "git {args:?}: {error}");
    }

    /// Write `text`, or delete the file if that is empty.
    fn write(&self, path: &str, text: impl AsRef<[u8]>) {
        let path = self.0.join(path);
        if text.as_ref().is_empty() {
            let _ = std::fs::remove_file(path);
            return;
        }
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
    }

    /// The whole JSON output for the branch `pr` on `main`, and how long it
    /// took.
    fn check(&self, every_file: bool) -> (serde_json::Value, Duration) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_yonk"));
        command
            .args(["check", "--base", "main", "--head", "pr", "--format", "json"])
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("YONK_CHECK_EVERY_FILE");
        if every_file {
            command.env("YONK_CHECK_EVERY_FILE", "1");
        }
        let start = Instant::now();
        let out: Output = command.output().expect("run yonk check");
        let took = start.elapsed();
        let json = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("bad JSON ({e}): {out:?}"));
        (json, took)
    }

    /// The output, which has to be the same with every file checked.
    fn same_output(&self, what: &str) -> serde_json::Value {
        let (few, _) = self.check(false);
        let (every, _) = self.check(true);
        assert_eq!(few, every, "{what}");
        few
    }
}

/// A path, and its text in the merge base and on two sides; `""`: no file.
type File = (&'static str, &'static str, &'static str, &'static str);

/// A file that only the first side changes.
const fn first(path: &'static str, base: &'static str, new: &'static str) -> File {
    (path, base, new, base)
}

/// A file that only the second side changes.
const fn second(path: &'static str, base: &'static str, new: &'static str) -> File {
    (path, base, base, new)
}

/// The output of a merge of `files` with the pull request on either side, and
/// with further files that only main changes.
fn outputs(name: &str, files: &[File], by_main: &[File]) -> [serde_json::Value; 2] {
    [false, true].map(|swap| {
        let r = Repo::new();
        // Nothing to do with the rest, on either side.
        let idle = [
            first("idle_p/quiet_p.py", "QUIET_P = 1\n", "QUIET_P = 2\n"),
            second("idle_q/quiet_q.py", "QUIET_Q = 1\n", "QUIET_Q = 2\n"),
        ];
        let files = || files.iter().chain(&idle);
        for (path, base, ..) in files().chain(by_main) {
            r.write(path, base);
        }
        r.commit("base");
        r.git(&["branch", "pr"]);
        for (path, _, one, two) in files() {
            r.write(path, if swap { two } else { one });
        }
        for (path, _, new, _) in by_main {
            r.write(path, new);
        }
        r.commit("main");
        r.git(&["checkout", "-q", "pr"]);
        for (path, _, one, two) in files() {
            r.write(path, if swap { one } else { two });
        }
        r.commit("pr");
        r.same_output(&format!("{name}, swapped: {swap}"))
    })
}

/// Whether the output has a finding that is more than a review note.
fn finds(output: &serde_json::Value) -> bool {
    output["clear"] == false
}

fn assert_finds(name: &str, files: &[File]) {
    for output in outputs(name, files, &[]) {
        assert!(finds(&output), "{name}: {output:#}");
    }
}

const REQS: &str = "flask==3.0\nrequests==2.31\n";
const FOO: &str = "def foo():\n    return 1\n";
const BAR: &str = "def bar():\n    return 1\n";
const USES_FOO: &str = "from util import foo\n\n\ndef main():\n    return foo()\n";
const NO_USE: &str = "def main():\n    return 0\n";
const RENAMED: [File; 2] = [first("util.py", FOO, BAR), second("app.py", NO_USE, USES_FOO)];

const B_MOVED: [File; 3] = [
    first("a/b.py", "def f():\n    return 1\n", ""),
    first("c/b.py", "", "def f():\n    return 1\n"),
    second(
        "a/user.py",
        "def run():\n    return 1\n",
        "from a import b\n\n\ndef run():\n    return b.f()\n",
    ),
];

const K_OLD: &str = "def k(a, b=1):\n    return a\n";
const K_NEW: &str = "def k(a, c=1):\n    return a\n";
const KEYWORD: [File; 2] = [
    first("a.py", K_OLD, K_NEW),
    second("b.py", "", "from a import k\n\n\ndef h():\n    return k(1, b=2)\n"),
];

const INIT_OLD: &str = "class K:\n    def __init__(self, a, b=1):\n        self.a = a\n";
const INIT_NEW: &str = "class K:\n    def __init__(self, a, c=1):\n        self.a = a\n";
const SUPER: [File; 2] = [
    first("a.py", INIT_OLD, INIT_NEW),
    second(
        "b.py",
        "",
        "from a import K\n\n\nclass S(K):\n    def __init__(self):\n        super().__init__(1, b=2)\n",
    ),
];

const RUN: &str = "class K:\n    def run(self, n):\n        return n\n";
const RUN_MOVED: &str = "def run(n):\n    return n\n\n\nclass K:\n    pass\n";
const MOVED_METHOD: [File; 2] = [
    first("a.py", RUN, RUN_MOVED),
    second("b.py", "", "from a import K\n\nX = K().run(1)\n"),
];

const LOAD: [File; 2] = [
    first(
        "a.py",
        "from net import fetch\n\n\ndef load():\n    return fetch()\n",
        "from net import fetch\n\n\nasync def load():\n    return fetch()\n",
    ),
    second("b.py", "", "from a import load\n\n\nX = load() + 1\n"),
];

const ABSTRACT: &str =
    "from abc import ABC, abstractmethod\n\n\nclass I(ABC):\n    @abstractmethod\n    def a(self): ...\n";
const ABSTRACT_MORE: &str =
    "from abc import ABC, abstractmethod\n\n\nclass I(ABC):\n    @abstractmethod\n    def a(self): ...\n\n    @abstractmethod\n    def b(self): ...\n";

/// One case or more of each check that looks across Python files, and of two
/// other languages. From the tests in `crates/yonk-core/tests/` that each
/// comment names.
#[test]
fn the_findings_of_every_cross_file_check_are_the_same() {
    // crossfile_rename.rs
    assert_finds("a renamed function", &RENAMED);
    // crossfile_alias.rs
    assert_finds(
        "a global that is gone",
        &[
            first(
                "flask/globals.py",
                "app_ctx: object = make()\nrequest_ctx: object = make()\n",
                "app_ctx: object = make()\n",
            ),
            second(
                "tests/test_basic.py",
                "import flask\n",
                "import flask\nfrom flask.globals import request_ctx\n\n\ndef test():\n    request_ctx.a = 1\n",
            ),
        ],
    );
    // check_moved_import_python.rs
    assert_finds("a moved module", &B_MOVED);
    assert_finds(
        "a moved name",
        &[
            first("v/utils/torch.py", "def pad():\n    return 1\n\n\ndef quant(d):\n    return d\n", "def pad():\n    return 1\n"),
            first("v/kv/quant_new.py", "", "def quant(d):\n    return d\n"),
            second("v/worker/runner.py", NO_USE, "from v.utils.torch import quant\n\n\ndef main():\n    return quant(1)\n"),
        ],
    );
    assert_finds(
        "a name no longer passed on",
        &[
            first("v/hub.py", "from v.core import tick\n\nN = 1\n", "N = 1\n"),
            second("v/runner.py", NO_USE, "from v.hub import tick\n\n\ndef main():\n    return tick()\n"),
        ],
    );
    // check_impls_python.rs
    assert_finds(
        "a subclass without a new abstract method",
        &[
            first("base.py", ABSTRACT, ABSTRACT_MORE),
            second("t.py", "", "from base import I\n\n\nclass T(I):\n    def a(self):\n        return 1\n\n\nt = T()\n"),
        ],
    );
    assert_finds(
        "a call of a class made abstract",
        &[
            first(
                "a.py",
                "from abc import ABC, abstractmethod\n\n\nclass K(ABC):\n    def a(self): ...\n",
                "from abc import ABC, abstractmethod\n\n\nclass K(ABC):\n    @abstractmethod\n    def a(self): ...\n",
            ),
            second("b.py", "", "from a import K\n\n\ndef f():\n    return K()\n"),
        ],
    );
    // check_kwargs_python.rs
    assert_finds("a renamed keyword", &KEYWORD);
    assert_finds("a renamed keyword of an inherited constructor", &SUPER);
    assert_finds(
        "a renamed keyword through the module",
        &[
            first("a.py", K_OLD, K_NEW),
            second("b.py", "", "import a\n\n\ndef h():\n    return a.k(1, b=2)\n"),
        ],
    );
    // check_dataclass_python.rs
    assert_finds(
        "a new required field",
        &[
            first(
                "a.py",
                "from dataclasses import dataclass\n\n\n@dataclass\nclass P:\n    x: int\n",
                "from dataclasses import dataclass\n\n\n@dataclass\nclass P:\n    x: int\n    y: int\n",
            ),
            second("b.py", "", "from a import P\n\nO = P(1)\n"),
        ],
    );
    // check_dict_keys_python.rs
    assert_finds(
        "a removed key",
        &[
            first("a.py", "CFG = {\n    \"host\": 1,\n    \"port\": 2,\n}\n", "CFG = {\n    \"host\": 1,\n}\n"),
            second("b.py", "", "from a import CFG\n\nX = CFG[\"port\"]\n"),
        ],
    );
    // check_async_python.rs
    assert_finds("a function made async", &LOAD);
    // check_results_python.rs
    assert_finds(
        "another number of results",
        &[
            first("a.py", "def f():\n    return 1, 2\n", "def f():\n    return 1, 2, 3\n"),
            second("b.py", "", "from a import f\n\n\nx, y = f()\n"),
        ],
    );
    assert_finds(
        "another number of results of a method",
        &[
            first(
                "a.py",
                "class K:\n    def f(self):\n        return 1, 2\n",
                "class K:\n    def f(self):\n        return 1, 2, 3\n",
            ),
            second("b.py", "", "from a import K\n\n\ndef g(k: K):\n    x, y = k.f()\n    return x\n"),
        ],
    );
    // check_shape_python.rs
    assert_finds("a method moved out of its class", &MOVED_METHOD);
    // check_member_kind_python.rs
    assert_finds(
        "a method made a property",
        &[
            first(
                "a.py",
                "class K:\n    def size(self):\n        return 1\n",
                "class K:\n    @property\n    def size(self):\n        return 1\n",
            ),
            second("b.py", "", "from a import K\n\n\ndef use(k: K):\n    return k.size() + 1\n"),
        ],
    );
    // check_migrations_django.rs
    const MIGRATION: &str = "from django.db import migrations\n\n\nclass Migration(migrations.Migration):\n    dependencies = [(\"app\", \"0001_initial\")]\n    operations = []\n";
    assert_finds(
        "two migrations",
        &[
            first("app/migrations/0002_a.py", "", MIGRATION),
            second("app/migrations/0002_b.py", "", MIGRATION),
        ],
    );
    // check_py_deps.rs
    assert_finds(
        "a removed requirement",
        &[
            first("requirements.txt", REQS, "flask==3.0\n"),
            first("old.py", "import requests\n", "import os\n"),
            second("b.py", "", "import requests\n\nX = requests.get\n"),
        ],
    );
    // the tests in crates/yonk-core/src/checks/arity.rs
    assert_finds(
        "a method with another argument",
        &[
            first(
                "a.py",
                "class K:\n    def turn(self, x):\n        return x\n",
                "class K:\n    def turn(self, x, y):\n        return x\n",
            ),
            second("b.py", "", "def use(k):\n    return k.turn(1)\n"),
        ],
    );
    // crossfile_rename.rs
    assert_finds(
        "Go",
        &[
            first("util.go", "package p\n\nfunc Foo() int { return 1 }\n", "package p\n\nfunc Bar() int { return 1 }\n"),
            second("app.go", "package p\n\nfunc Run() int { return 0 }\n", "package p\n\nfunc Run() int { return Foo() }\n"),
        ],
    );
    assert_finds(
        "TypeScript",
        &[
            first("util.ts", "export function foo() {\n  return 1;\n}\n", "export function bar() {\n  return 1;\n}\n"),
            second("app.ts", "export const x = 1;\n", "import { foo } from './util';\n\nexport const x = foo();\n"),
        ],
    );
}

// check_migrations_alembic.rs
const REVISION_B: &str = "revision = \"b2\"\ndown_revision = \"a1\"\n";
const REVISION_C: &str = "revision = \"c3\"\ndown_revision = \"a1\"\n";
const REVISIONS: [File; 2] = [
    first("alembic/versions/b2.py", "", REVISION_B),
    second("alembic/versions/c3.py", "", REVISION_C),
];

/// Both sides change the class: one drops `self.b`, the other reads it.
const DROPPED_ATTRIBUTE: [File; 1] = [(
    "x.py",
    "class A:\n    def __init__(self):\n        self.a = 1\n        self.b = 2\n\n    def p(self):\n        one()\n        two()\n",
    "class A:\n    def __init__(self):\n        self.a = 1\n\n    def p(self):\n        one()\n        two()\n",
    "class A:\n    def __init__(self):\n        self.a = 1\n        self.b = 2\n\n    def p(self):\n        one()\n        two()\n\n    def h(self):\n        return self.b\n",
)];

/// Each merge has a finding, until main alone also changes the other files:
/// they silence it, so none may be left out. The number says for how many of
/// the two sides the pull request can be on.
#[test]
fn a_file_that_silences_a_finding_is_not_left_out() {
    let cases: &[(&str, usize, &[File], &[File])] = &[
        (
            "another definition of the name",
            2,
            &RENAMED,
            &[first("lib/other.py", "N = 1\n", "N = 1\n\n\ndef foo():\n    return 2\n")],
        ),
        (
            "another module of that name",
            2,
            &KEYWORD,
            &[first("src/a.py", "N = 1\n", "N = 2\n")],
        ),
        (
            "a module put in place of another",
            2,
            &B_MOVED,
            &[first("boot.py", "import sys\n", "import sys\n\nsys.modules[\"q\"] = sys\n")],
        ),
        (
            "the method's name in a string",
            2,
            &MOVED_METHOD,
            &[first("lib/names.py", "N = 1\n", "from a import K\n\nN = (K, \"run\")\n")],
        ),
        (
            "code that may set any attribute",
            2,
            &MOVED_METHOD,
            &[first("lib/plugin.py", "N = 1\n", "N = 1\nexec(\"pass\")\n")],
        ),
        (
            "a file that can't be parsed",
            2,
            &RENAMED,
            &[first("lib/broken.py", "N = 1\n", "def (:\n    foo\n")],
        ),
        (
            "an async function that is returned from",
            1,
            &LOAD,
            &[first("lib/net.py", "N = 1\n", "async def fetch():\n    return 1\n")],
        ),
        (
            "a class with several bases, two levels down",
            2,
            &SUPER,
            &[
                first("lib/one.py", "", "from b import S\n\n\nclass A(S):\n    pass\n"),
                first("lib/two.py", "", "from lib.one import A\n\n\nclass X(A, dict):\n    pass\n"),
            ],
        ),
        // check_attrs_python.rs
        (
            "an attribute set from another file",
            2,
            &DROPPED_ATTRIBUTE,
            &[first("lib/set.py", "def f(a):\n    pass\n", "def f(a):\n    a.b = 1\n")],
        ),
        (
            "a revision that joins the two",
            2,
            &REVISIONS,
            &[first(
                "other/versions/d4.py",
                "",
                "revision = \"d4\"\ndown_revision = (\"b2\", \"c3\")\n",
            )],
        ),
    ];
    for (name, sides, files, by_main) in cases {
        assert_finds(name, files);
        let outputs = outputs(name, files, by_main);
        let silent = outputs.iter().filter(|o| !finds(o)).count();
        assert_eq!(silent, *sides, "{name}: {outputs:#?}");
    }
}

/// Files with no word of the pull request can still lead to its class.
#[test]
fn a_class_is_followed_through_files_only_main_changed() {
    let middle = "from base import I\n\n\nclass M(I):\n    def c(self):\n        return 1\n";
    let changed = "from base import I\n\n\nclass M(I):\n    def c(self):\n        return 2\n";
    let user = "from middle import M\n\n\nclass T(M):\n    def a(self):\n        return 1\n\n\nt = T()\n";
    let r = Repo::new();
    r.write("base.py", ABSTRACT);
    r.write("middle.py", middle);
    r.write("idle/quiet.py", "QUIET = 1\n");
    r.commit("base");
    r.git(&["branch", "pr"]);
    r.write("base.py", ABSTRACT_MORE);
    r.write("middle.py", changed);
    r.write("idle/quiet.py", "QUIET = 2\n");
    r.commit("main");
    r.git(&["checkout", "-q", "pr"]);
    r.write("t.py", user);
    r.commit("pr");
    let output = r.same_output("a class two files away");
    assert_eq!(output["findings"][0]["symbol"], "T", "{output:#}");
}

/// A decorator's module is read from the repository when main left it alone,
/// so one that main changed can't be left out.
#[test]
fn the_module_of_a_decorator_is_not_left_out() {
    let wrapper = "import functools\n\n\ndef logged(fn):\n    @functools.wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n    return w\n";
    let old = "from deco import logged\n\n\n@logged\ndef turn(x):\n    return x\n";
    let new = "from deco import logged\n\n\n@logged\ndef turn(x, y):\n    return x\n";
    let deco: &'static str = Box::leak(format!("N = 1\n{wrapper}").into_boxed_str());
    let files = [first("a.py", old, new), second("b.py", "", "from a import turn\n\nX = turn(1)\n")];
    for output in outputs("a decorator", &files, &[first("deco.py", wrapper, deco)]) {
        assert!(finds(&output), "{output:#}");
    }
}

#[test]
fn every_changed_file_is_counted() {
    let r = Repo::new();
    r.write("util.py", FOO);
    r.write("app.py", NO_USE);
    r.write("logo.py", b"\xff\xfe\x00one");
    r.commit("base");
    r.git(&["branch", "pr"]);
    r.write("util.py", BAR);
    r.write("logo.py", b"\xff\xfe\x00two");
    r.write("idle/quiet.py", "QUIET = 1\n");
    r.write("README.md", "hi\n");
    r.commit("main");
    r.git(&["checkout", "-q", "pr"]);
    r.write("app.py", USES_FOO);
    r.commit("pr");
    let output = r.same_output("counts");
    assert_eq!(output["files"], 4, "without the binary one: {output:#}");
    assert!(finds(&output), "{output:#}");
}

/// How many files main changes for the speed test.
const MANY: usize = 3000;

/// The Python file `i` of a large repository, whose names are its own but for
/// `setup`, `__init__` and those of a few shared modules.
fn component(i: usize, value: usize) -> String {
    let shared = i % 50;
    let mut text = format!(
        "\"\"\"Component {i}.\"\"\"\nimport logging\n\nfrom lib.helper_{shared} import helper_{shared}\n\n\
         LOG_{i} = logging.getLogger(__name__)\nLIMIT_{i} = {value}\n\n\n\
         def setup(hass, config):\n    hass.data[\"c{i}\"] = Device{i}(config, LIMIT_{i})\n    return True\n\n\n\
         class Device{i}:\n    def __init__(self, config, limit):\n        self.config = config\n        \
         self.limit = limit\n        self.items = []\n"
    );
    for step in 0..8 {
        let add = if step == 0 { value } else { step };
        write!(
            text,
            "\n    def step_{i}_{step}(self, value):\n        total = value + {add}\n        \
             for item in self.items:\n            total += item * {step}\n        \
             self.items.append(total)\n        return total\n"
        )
        .unwrap();
    }
    if value > 1 {
        write!(
            text,
            "\n\ndef added_{i}(value):\n    device = Device{i}(value, LIMIT_{i})\n    \
             return device.step_{i}_0(helper_{shared}(value))\n"
        )
        .unwrap();
    }
    text
}

/// `cargo test --release -p yonk --test suite check_far_behind -- --ignored
/// --nocapture`. Checking every file takes minutes without `--release`.
#[test]
#[ignore = "slow: checks thousands of files"]
fn far_behind_takes_at_most_a_quarter_of_the_time() {
    let r = Repo::new();
    let tool = |name: &str| {
        format!(
            "class Tool:\n    def __init__(self, config):\n        self.config = config\n\n    \
             def {name}(self, value):\n        return value\n\n\n\
             def setup(hass, config):\n    return Tool(config).{name}(1)\n"
        )
    };
    for i in 0..50 {
        let text = format!("def helper_{i}(value):\n    return value\n");
        r.write(&format!("lib/helper_{i}.py"), text);
    }
    let write_all = |value: usize| {
        for i in 0..MANY {
            r.write(&format!("comp/c{i}/mod_{i}.py"), component(i, value));
        }
    };
    write_all(1);
    r.write("app/tool.py", tool("tool_start"));
    r.commit("base");
    r.git(&["branch", "pr"]);
    write_all(2);
    r.write(
        "app/use.py",
        "from app.tool import Tool\n\n\ndef go():\n    return Tool(1).tool_start(2)\n",
    );
    r.commit("main");
    r.git(&["checkout", "-q", "pr"]);
    r.write("app/tool.py", tool("tool_begin"));
    r.commit("pr");

    let (few, short) = r.check(false);
    let (every, long) = r.check(true);
    eprintln!("{MANY} files: {short:?}, and {long:?} with every file");
    assert_eq!(few, every);
    assert!(finds(&few), "{few:#}");
    assert!(short * 4 <= long, "{short:?} against {long:?}");
}
