//! A Python import that one side adds of a name or module that the other side
//! moved elsewhere (bead yonk-1lp83.24.2). Git merges these clean.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

/// A file: its path, and its text in the base, in the side that moves
/// something, in the side that adds the import, and in the merge.
type File = (&'static str, [&'static str; 4]);

/// A file only the moving side changes.
const fn moving(path: &'static str, base: &'static str, new: &'static str) -> File {
    (path, [base, new, base, new])
}

/// A file only the importing side changes.
const fn importing(path: &'static str, base: &'static str, new: &'static str) -> File {
    (path, [base, base, new, new])
}

/// The findings but the review warnings, with the moving side as `side`.
fn check(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|&(path, [base, x, y, merged])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (x, y),
                MergeSide::Theirs => (y, x),
            };
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    let mut found = check_merge(&versions);
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

fn is_ours(f: &Finding) -> bool {
    f.message.contains("added an import of it")
}

struct Positive {
    name: &'static str,
    files: Vec<File>,
    path: &'static str,
    symbol: &'static str,
    /// With `{x}` for the moving side and `{y}` for the other.
    message: &'static str,
}

const HOME: &str = "vllm/utils/torch_utils.py";
const USER: &str = "vllm/worker/runner.py";
const HOME_OLD: &str = "def pad():\n    return 1\n\n\ndef is_quantized_kv_cache(d):\n    return d\n";
const HOME_NEW: &str = "def pad():\n    return 1\n";
const MOVED: &str = "def is_quantized_kv_cache(d):\n    return d\n";
const NEW_FILE: File = moving("vllm/kv/quant.py", "", MOVED);
const RUN: &str = "def run():\n    return 1\n";
const IMPORT: &str = "from vllm.utils.torch_utils import is_quantized_kv_cache\n\n\ndef run():\n    return is_quantized_kv_cache(1)\n";
const NAME_MESSAGE: &str = "{x} moved `is_quantized_kv_cache` out of `vllm.utils.torch_utils`, but {y} added an import of it from there";

const RAY_OLD: &str = "python/ray/tests/authentication_test_utils.py";
const RAY_NEW: &str = "python/ray/_private/authentication_test_utils.py";
const RAY_TEXT: &str =
    "def set_auth_token(t):\n    return t\n\n\ndef clear_auth_token():\n    return 1\n";

/// `a/b.py` moves to `c/b.py`.
const B_GONE: File = moving("a/b.py", "def f():\n    return 1\n", "");
const B_NEW: File = moving("c/b.py", "", "def f():\n    return 1\n");

/// The vllm pair: the home becomes `new`, and the importer `import`.
fn vllm(new: &'static str, import: &'static str) -> Vec<File> {
    vec![
        moving(HOME, HOME_OLD, new),
        NEW_FILE,
        importing(USER, RUN, import),
    ]
}

fn module(import: &'static str) -> Vec<File> {
    vec![B_GONE, B_NEW, importing("a/user.py", RUN, import)]
}

fn positives() -> Vec<Positive> {
    let name = |name, files| Positive {
        name,
        files,
        path: USER,
        symbol: "is_quantized_kv_cache",
        message: NAME_MESSAGE,
    };
    let b = |name, import, message| Positive {
        name,
        files: module(import),
        path: "a/user.py",
        symbol: "b",
        message,
    };
    const B: &str = "{x} moved `b` out of `a`, but {y} added an import of it from there";
    const DOT_B: &str = "{x} moved `b` out of `.`, but {y} added an import of it from there";
    vec![
        name("vllm: a name moved to a new file", vllm(HOME_NEW, IMPORT)),
        Positive {
            name: "ray: a module moved to another directory",
            files: vec![
                moving(RAY_OLD, RAY_TEXT, ""),
                moving(RAY_NEW, "", RAY_TEXT),
                importing(
                    "python/ray/dashboard/tests/test_auth.py",
                    RUN,
                    "from ray.tests.authentication_test_utils import set_auth_token\n\n\ndef run():\n    return set_auth_token(1)\n",
                ),
            ],
            path: "python/ray/dashboard/tests/test_auth.py",
            symbol: "authentication_test_utils",
            message: "{x} moved `authentication_test_utils` out of `ray.tests`, but {y} added an import of it from there",
        },
        Positive {
            name: "vllm: the importer is a new file",
            files: vec![
                moving(HOME, HOME_OLD, HOME_NEW),
                NEW_FILE,
                importing("vllm/models/step5/nvidia/sparse_attention.py", "", IMPORT),
            ],
            path: "vllm/models/step5/nvidia/sparse_attention.py",
            symbol: "is_quantized_kv_cache",
            message: NAME_MESSAGE,
        },
        Positive {
            name: "ray: the importer is a new file",
            files: vec![
                moving(RAY_OLD, RAY_TEXT, ""),
                moving(RAY_NEW, "", RAY_TEXT),
                importing(
                    "python/ray/tests/test_grpc_authentication_server_interceptor.py",
                    "",
                    "from ray.tests.authentication_test_utils import set_auth_token\n\n\ndef test_run():\n    return set_auth_token(1)\n",
                ),
            ],
            path: "python/ray/tests/test_grpc_authentication_server_interceptor.py",
            symbol: "authentication_test_utils",
            message: "{x} moved `authentication_test_utils` out of `ray.tests`, but {y} added an import of it from there",
        },
        name(
            "a name that stayed beside the one that moved, with an alias",
            vec![
                moving(HOME, HOME_OLD, HOME_NEW),
                NEW_FILE,
                importing(
                    USER,
                    RUN,
                    "from vllm.utils.torch_utils import is_quantized_kv_cache as q, pad\n\n\ndef run():\n    return q(pad())\n",
                ),
            ],
        ),
        name(
            "a dropped re-export",
            vec![
                moving(
                    HOME,
                    "from vllm.kv import is_quantized_kv_cache\n\n\ndef pad():\n    return 1\n",
                    HOME_NEW,
                ),
                importing(USER, RUN, IMPORT),
            ],
        ),
        name(
            "the home uses __name__ and has the name in a docstring",
            vllm(
                "\"\"\"Once had is_quantized_kv_cache.\"\"\"\nimport logging\n\nlogger = logging.getLogger(__name__)\n\n\ndef pad():\n    return pad.__name__\n\n\nif __name__ == \"__main__\":\n    pad()\n",
                IMPORT,
            ),
        ),
        Positive {
            name: "the package has a logger and a docstring",
            files: with(
                module(FROM_A),
                moving("a/__init__.py", "X = 1\n", "\"\"\"Not b.\"\"\"\nimport logging\n\nlog = logging.getLogger(__name__)\n"),
            ),
            path: "a/user.py",
            symbol: "b",
            message: B,
        },
        name(
            "an import inside a function",
            vllm(
                HOME_NEW,
                "def run():\n    from vllm.utils.torch_utils import is_quantized_kv_cache\n\n    return is_quantized_kv_cache(1)\n",
            ),
        ),
        name(
            "an import under TYPE_CHECKING of a name that is gone in full",
            vllm(
                HOME_NEW,
                "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from vllm.utils.torch_utils import is_quantized_kv_cache\n\n\ndef run():\n    return 1\n",
            ),
        ),
        name(
            "a try without except",
            vllm(
                HOME_NEW,
                "def run():\n    try:\n        from vllm.utils.torch_utils import is_quantized_kv_cache\n    finally:\n        print(1)\n",
            ),
        ),
        name(
            "the home has the name only under TYPE_CHECKING",
            vec![
                moving(
                    HOME,
                    "from vllm.kv import is_quantized_kv_cache\n\n\ndef pad(a: is_quantized_kv_cache):\n    return 1\n",
                    "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from vllm.kv import is_quantized_kv_cache\n\n\ndef pad(a: is_quantized_kv_cache):\n    return 1\n",
                ),
                importing(USER, RUN, IMPORT),
            ],
        ),
        Positive {
            name: "a name of an __init__.py",
            files: vec![
                moving("a/__init__.py", "def f():\n    return 1\n\n\nX = 1\n", "X = 1\n"),
                moving("a/impl.py", "", "def f():\n    return 1\n"),
                importing("t.py", RUN, "from a import f\n\n\ndef run():\n    return f()\n"),
            ],
            path: "t.py",
            symbol: "f",
            message: "{x} moved `f` out of `a`, but {y} added an import of it from there",
        },
        b("from a import b", "from a import b\n\n\ndef run():\n    return b.f()\n", B),
        b("import a.b", "import a.b\n\n\ndef run():\n    return a.b.f()\n", B),
        b("import a.b as c", "import a.b as c\n\n\ndef run():\n    return c.f()\n", B),
        b(
            "two names of a moved module",
            "from a.b import f\nfrom a.b import f as g\n\n\ndef run():\n    return f() + g()\n",
            B,
        ),
        b("from .b import f", "from .b import f\n\n\ndef run():\n    return f()\n", DOT_B),
        b("from . import b", "from . import b\n\n\ndef run():\n    return b.f()\n", DOT_B),
        Positive {
            name: "a module renamed in its directory",
            files: vec![
                moving("a/b.py", RAY_TEXT, ""),
                moving("a/tokens.py", "", RAY_TEXT),
                importing("a/user.py", RUN, "from a.b import set_auth_token, clear_auth_token\n\n\ndef run():\n    return set_auth_token(clear_auth_token())\n"),
            ],
            path: "a/user.py",
            symbol: "b",
            message: B,
        },
    ]
}

#[test]
fn reports_an_import_from_the_old_place() {
    for case in positives() {
        for (side, x, y) in [
            (MergeSide::Ours, "ours", "theirs"),
            (MergeSide::Theirs, "theirs", "ours"),
        ] {
            let found = check(&case.files, side);
            let want = Finding {
                path: Some(case.path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: case.symbol.to_string(),
                side: Some(side),
                message: case.message.replace("{x}", x).replace("{y}", y),
            };
            assert_eq!(found, [want], "{}, moved by {x}", case.name);
        }
    }
}

/// With the other side unchanged, or both sides the same, nothing broke in the
/// merge.
#[test]
fn silent_when_one_side_did_everything() {
    for case in positives() {
        let one_sided = |pick: fn([&'static str; 4]) -> [&'static str; 4]| -> Vec<File> {
            case.files.iter().map(|&(p, v)| (p, pick(v))).collect()
        };
        for files in [
            one_sided(|[b, x, _, _]| [b, x, b, x]),
            one_sided(|[b, _, y, _]| [b, b, y, y]),
            one_sided(|[b, _, _, m]| [b, m, b, m]),
            one_sided(|[b, _, _, m]| [b, m, m, m]),
        ] {
            for side in [MergeSide::Ours, MergeSide::Theirs] {
                let found = check(&files, side);
                assert!(!found.iter().any(is_ours), "{}: {found:?}", case.name);
            }
        }
    }
}

fn assert_silent(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let found = check(&files, side);
            assert!(!found.iter().any(is_ours), "{name}, {side:?}: {found:?}");
        }
    }
}

fn with(mut files: Vec<File>, more: File) -> Vec<File> {
    files.push(more);
    files
}

const FROM_A: &str = "from a import b\n\n\ndef run():\n    return b.f()\n";

#[test]
fn silent_when_the_old_place_passes_the_name_on() {
    let home = |new| vllm(new, IMPORT);
    let init = |new| {
        vec![
            moving("a/__init__.py", "def f():\n    return 1\n", new),
            moving("a/impl.py", "", "def f():\n    return 1\n"),
            importing("t.py", RUN, "from a import f\n\n\ndef run():\n    return f()\n"),
        ]
    };
    assert_silent(vec![
        ("an import in the old module", home("from vllm.kv.quant import is_quantized_kv_cache\n")),
        ("an alias in the old module", home("from vllm.kv import quant\n\nis_quantized_kv_cache = quant.q\n")),
        ("an import in a try", home("try:\n    from vllm.kv.quant import is_quantized_kv_cache\nexcept ImportError:\n    pass\n")),
        ("a star import", home("from vllm.kv.quant import *\n")),
        ("a module __getattr__", home("def __getattr__(name):\n    return load(name)\n")),
        ("globals()", home("globals().update(load())\n")),
        ("sys.modules", home("import sys\n\nsys.modules[__name__] = load()\n")),
        ("an import in __init__.py", init("from .impl import f\n")),
        ("a star import in __init__.py", init("from .impl import *\n")),
        ("a __getattr__ in __init__.py", init("def __getattr__(name):\n    return load(name)\n")),
        ("__init__.py binds the moved module", with(module(FROM_A), moving("a/__init__.py", "X = 1\n", "from c import b\n"))),
        ("__init__.py may bind the moved module", with(module(FROM_A), moving("a/__init__.py", "X = 1\n", "from c import *\n"))),
        ("the module became a package", with(module(FROM_A), moving("a/b/__init__.py", "", "from .f import f\n"))),
        ("the module became a namespace package", with(module(FROM_A), moving("a/b/impl.py", "", "def f():\n    return 1\n"))),
        ("the module is put in sys.modules", with(module(FROM_A), moving("a/compat.py", "", "import sys\n\nsys.modules['a.b'] = load()\n"))),
    ]);
}

/// Airflow's way to move things: a helper, which the merge doesn't change and
/// so doesn't show, installs a `__getattr__` or a module.
#[test]
fn silent_when_a_helper_may_pass_the_name_on() {
    const NOTIFIER: &str = "class BaseNotifier:\n    pass\n";
    const GET_FS: &str = "def get_fs(s):\n    return s\n";
    let home = |new| vllm(new, IMPORT);
    // `airflow/notifications/basenotifier.py` moved away.
    let notifier = |path, init, import| {
        vec![
            moving("airflow/notifications/basenotifier.py", NOTIFIER, ""),
            moving("airflow/sdk/notifier.py", "", NOTIFIER),
            moving(path, "X = 1\n", init),
            importing("airflow/user.py", RUN, import),
        ]
    };
    const INIT: &str = "airflow/notifications/__init__.py";
    const FROM_MODULE: &str = "from airflow.notifications.basenotifier import BaseNotifier\n";
    const CLASSES: &str = "from airflow.utils.deprecation_tools import add_deprecated_classes\n\nadd_deprecated_classes({\"basenotifier\": {\"BaseNotifier\": \"airflow.sdk.notifier.BaseNotifier\"}}, package=__name__)\n";
    // Without the helper, each of these is reported.
    let get_fs = |init| {
        vec![
            moving("airflow/io/__init__.py", GET_FS, init),
            moving("airflow/sdk/fs.py", "", GET_FS),
            importing("airflow/user.py", RUN, "from airflow.io import get_fs\n"),
        ]
    };
    for files in [
        get_fs("X = 1\n"),
        notifier(INIT, "X = 2\n", FROM_MODULE),
        notifier(INIT, "X = 2\n", "import airflow.notifications.basenotifier\n"),
        notifier(INIT, "X = 2\n", "from airflow.notifications import basenotifier\n"),
        notifier("airflow/__init__.py", "X = 2\n", FROM_MODULE),
    ] {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let found = check(&files, side);
            assert_eq!(found.iter().filter(|f| is_ours(f)).count(), 1, "{found:?}");
        }
    }
    const ELSEWHERE: &str = "from airflow.compat import MOVED, install\n\ninstall(MOVED, __name__)\n";
    assert_silent(vec![
        ("airflow: a moved name", get_fs("from airflow.utils.deprecation_tools import add_deprecated_classes\n\nadd_deprecated_classes({__name__: {\"get_fs\": \"airflow.sdk.fs.get_fs\"}}, package=__name__)\n")),
        ("airflow: a moved module", notifier(INIT, CLASSES, FROM_MODULE)),
        ("import a.b", notifier(INIT, CLASSES, "import airflow.notifications.basenotifier\n")),
        ("import a.b as c", notifier(INIT, CLASSES, "import airflow.notifications.basenotifier as c\n")),
        ("from a import b", notifier(INIT, CLASSES, "from airflow.notifications import basenotifier\n")),
        ("from .a import b", notifier(INIT, CLASSES, "from .notifications import basenotifier\n")),
        ("the names are elsewhere", notifier(INIT, ELSEWHERE, FROM_MODULE)),
        ("the top package names the module", notifier(
            "airflow/__init__.py",
            "from airflow.compat import install\n\ninstall('airflow.notifications.basenotifier')\n",
            FROM_MODULE,
        )),
        ("the top package names the package", notifier(
            "airflow/__init__.py",
            "from airflow.compat import install\n\ninstall(notifications='airflow.sdk')\n",
            FROM_MODULE,
        )),
        ("a name, with __name__ only", home("from vllm.compat import MOVED, install\n\ninstall(__name__, MOVED)\n")),
        ("a name, with __name__ in a variable", home("from vllm.compat import MOVED, install\n\nme = __name__\ninstall(me, MOVED)\n")),
        ("a name, with the module in a string", home("from vllm.compat import MOVED, install\n\ninstall('vllm.utils.torch_utils', MOVED)\n")),
        ("a name in a string", home("from vllm.compat import install\n\ninstall('is_quantized_kv_cache')\n")),
        ("a name as a keyword", home("from vllm.compat import install\n\ninstall(is_quantized_kv_cache='vllm.kv.quant')\n")),
        ("the package replaces the home of a name", with(home(HOME_NEW), moving(
            "vllm/utils/__init__.py",
            "X = 1\n",
            "from vllm.compat import install\n\ninstall({'torch_utils': 'vllm.kv.quant'})\n",
        ))),
    ]);
}

#[test]
fn silent_when_the_path_is_not_one_file_of_the_merge() {
    assert_silent(vec![
        ("two files", with(vllm(HOME_NEW, IMPORT), moving("src/vllm/utils/torch_utils.py", "X = 1\n", "X = 2\n"))),
        ("a stub beside the moved module", with(module(FROM_A), moving("a/b.pyi", "def f() -> int: ...\n", "def f() -> str: ...\n"))),
        ("a new root", with(module(FROM_A), moving("lib/a/b.py", "", "def f():\n    return 1\n"))),
        ("no file", vllm(HOME_NEW, "from other.torch_utils import is_quantized_kv_cache\n\n\ndef run():\n    return 1\n")),
        ("a root that is not above the importer", vec![
            moving("lib/a/b.py", "def f():\n    return 1\n", ""),
            B_NEW,
            importing("app/user.py", RUN, FROM_A),
        ]),
        ("a relative import above the top", module("from ...b import f\n\n\ndef run():\n    return f()\n")),
        ("a module that just went away", vec![B_GONE, importing("a/user.py", RUN, FROM_A)]),
        ("a submodule with the name", vec![
            moving("a/__init__.py", "from .f import f\n", "X = 1\n"),
            importing("t.py", RUN, "from a import f\n\n\ndef run():\n    return f\n"),
        ]),
        ("a submodule of the merge with the name", vec![
            moving("a/__init__.py", "f = 1\n", "X = 1\n"),
            moving("a/f.py", "", "f = 1\n"),
            importing("t.py", RUN, "from a import f\n\n\ndef run():\n    return f\n"),
        ]),
    ]);
}

/// A file that hid an installed or standard library is often renamed for that
/// reason, and then the import means the library.
#[test]
fn silent_when_the_import_may_mean_a_library() {
    const LOG: &str = "def get_logger(n):\n    return n\n";
    const REDIS: &str = "class Redis:\n    pass\n";
    const QUEUE: &str = "class Queue:\n    pass\n\n\nX = 1\n";
    const LOGGING: &str = "import logging\n\n\ndef run():\n    return logging.getLogger()\n";
    const FROM_REDIS: &str =
        "from redis import Redis\n\n\ndef run():\n    return Redis()\n";
    const FROM_QUEUE: &str =
        "from queue import Queue\n\n\ndef run():\n    return Queue()\n";
    let renamed = |old, new, text, user, import| {
        vec![
            moving(old, text, ""),
            moving(new, "", text),
            importing(user, RUN, import),
        ]
    };
    assert_silent(vec![
        ("src, beside it", renamed("src/logging.py", "src/log_utils.py", LOG, "src/app.py", LOGGING)),
        ("src, from the tests", renamed("src/logging.py", "src/log_utils.py", LOG, "tests/test_app.py", LOGGING)),
        ("the top", renamed("logging.py", "log_utils.py", LOG, "pkg/app.py", LOGGING)),
        ("an installed module", renamed("redis.py", "redis_client.py", REDIS, "app.py", "import redis\n\n\ndef run():\n    return redis.Redis()\n")),
        ("a name of a module", renamed("queue.py", "job_queue.py", QUEUE, "app.py", FROM_QUEUE)),
        ("a name of a module that stays", vec![
            moving("queue.py", QUEUE, "X = 1\n"),
            moving("job_queue.py", "", QUEUE),
            importing("app.py", RUN, FROM_QUEUE),
        ]),
        ("any module at the top", renamed("b.py", "tokens.py", RAY_TEXT, "user.py", "import b\n\n\ndef run():\n    return b.clear_auth_token()\n")),
        ("a package", renamed("redis/__init__.py", "redis_client/__init__.py", REDIS, "app.py", FROM_REDIS)),
        ("a package of which files stay", with(
            renamed("redis/__init__.py", "redis_client/__init__.py", REDIS, "app.py", FROM_REDIS),
            moving("redis/util.py", "X = 1\n", "X = 2\n"),
        )),
        ("a module of a package", renamed("redis/client.py", "redis_client/client.py", REDIS, "app.py", "from redis.client import Redis\n\n\ndef run():\n    return Redis()\n")),
        ("a module of a package in src", renamed("src/redis/client.py", "src/redis_client/client.py", REDIS, "src/app.py", "import redis.client\n\n\ndef run():\n    return redis.client.Redis()\n")),
    ]);
}

#[test]
fn silent_for_what_every_module_has() {
    let doc = |import| {
        vec![
            moving("a/b.py", "__doc__ = 'b'\n__name__ = 'b'\n__file__ = 'b'\nX = 1\n", "X = 1\n"),
            moving("a/c.py", "", "__doc__ = 'b'\n__name__ = 'b'\n__file__ = 'b'\n"),
            importing("a/user.py", RUN, import),
        ]
    };
    assert_silent(vec![
        ("__doc__", doc("from a.b import __doc__\n")),
        ("__name__", doc("from a.b import __name__ as n\n")),
        ("__file__", doc("from .b import __file__\n")),
    ]);
}

#[test]
fn silent_when_the_import_is_not_new_or_was_broken() {
    let user = |versions| vec![moving(HOME, HOME_OLD, HOME_NEW), NEW_FILE, (USER, versions)];
    const EDITED: &str = "from vllm.utils.torch_utils import is_quantized_kv_cache\n\n\ndef run():\n    return is_quantized_kv_cache(2)\n";
    assert_silent(vec![
        ("the base has it", user([IMPORT, IMPORT, EDITED, EDITED])),
        ("the moving side has it", user([RUN, IMPORT, EDITED, EDITED])),
        ("the merge dropped it", user([RUN, RUN, IMPORT, RUN])),
        ("the home never had the name", vllm(HOME_NEW, "from vllm.utils.torch_utils import other\n\n\ndef run():\n    return other\n")),
        ("the moved module never had the name", module("from a.b import g\n\n\ndef run():\n    return g()\n")),
        ("the importing side dropped it too", vec![
            (HOME, [HOME_OLD, HOME_NEW, HOME_NEW, HOME_NEW]),
            NEW_FILE,
            importing(USER, RUN, IMPORT),
        ]),
        ("the merge kept the old module", vec![
            ("a/b.py", ["def f():\n    return 1\n", "", "def f():\n    return 1\n", "def f():\n    return 1\n"]),
            B_NEW,
            importing("a/user.py", RUN, FROM_A),
        ]),
    ]);
}

#[test]
fn silent_when_the_import_may_fail_or_not_run() {
    let user = |import| vllm(HOME_NEW, import);
    assert_silent(vec![
        ("in a try", user("try:\n    from vllm.utils.torch_utils import is_quantized_kv_cache\nexcept ImportError:\n    is_quantized_kv_cache = None\n")),
        ("in an except", user("try:\n    import fast\nexcept ImportError:\n    from vllm.utils.torch_utils import is_quantized_kv_cache\n")),
        ("in suppress", user("from contextlib import suppress\n\nwith suppress(ImportError):\n    from vllm.utils.torch_utils import is_quantized_kv_cache\n")),
        ("in raises", user("def test_a():\n    with pytest.raises(ImportError):\n        from vllm.utils.torch_utils import is_quantized_kv_cache\n")),
        ("under a condition", user("if fast():\n    from vllm.utils.torch_utils import is_quantized_kv_cache\n")),
        ("TYPE_CHECKING with else", user("from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from vllm.utils.torch_utils import is_quantized_kv_cache\nelse:\n    is_quantized_kv_cache = None\n")),
        ("not TYPE_CHECKING", user("from typing import TYPE_CHECKING\n\nif not TYPE_CHECKING:\n    from vllm.utils.torch_utils import is_quantized_kv_cache\n")),
        ("importorskip", user("import pytest\n\npytest.importorskip('vllm.kv')\nfrom vllm.utils.torch_utils import is_quantized_kv_cache\n")),
        ("a star import", user("from vllm.utils.torch_utils import *\n")),
        ("a syntax error in the importer", user("from vllm.utils.torch_utils import is_quantized_kv_cache\n\ndef run(:\n")),
        ("a syntax error in the home", vllm("def pad(:\n    return 1\n", IMPORT)),
        ("both under TYPE_CHECKING", vec![
            moving(
                HOME,
                "from vllm.kv import is_quantized_kv_cache\n",
                "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from vllm.kv import is_quantized_kv_cache\n",
            ),
            importing(USER, RUN, "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from vllm.utils.torch_utils import is_quantized_kv_cache\n"),
        ]),
    ]);
}
