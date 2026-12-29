//! Both sides add Python imports at one place (bead yonk-cw5k9.38): the names
//! merge as a set, and every doubt about what they mean stays a conflict.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// Merge in both side orders, with the default diff and with the merge
/// driver's (histogram).
fn each_way([base, ours, theirs]: [&str; 3], mut check: impl FnMut(&str, MergeOutcome)) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (order, o, t) in [("as is", ours, theirs), ("swapped", theirs, ours)] {
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            let got =
                merge_files(Path::new("a.py"), base, o, t, &opts).expect("merge never errors");
            check(&format!("{order}, {diff:?}"), got);
        }
    }
}

fn assert_clean(name: &str, texts: [&str; 3], want: Option<&str>) {
    each_way(texts, |how, got| match got {
        MergeOutcome::Clean(text) => {
            if let Some(want) = want {
                assert_eq!(text, want, "{name} ({how})");
            }
        }
        MergeOutcome::Conflict { merged, .. } => panic!("{name} ({how}) conflicts:\n{merged}"),
    });
}

fn assert_conflict(name: &str, texts: [&str; 3]) {
    each_way(texts, |how, got| {
        if let MergeOutcome::Clean(text) = got {
            panic!("{name} ({how}) merges clean:\n{text}");
        }
    });
}

/// One version of a small module.
#[derive(Clone, Copy)]
struct Module {
    imports: &'static str,
    /// Code before and after `one`.
    first: &'static str,
    one: &'static str,
    last: &'static str,
}

impl Module {
    fn text(&self) -> String {
        let Self {
            imports,
            first,
            one,
            last,
        } = self;
        format!("{imports}\n\n{first}{one}{last}")
    }
}

const BASE: Module = Module {
    imports: "import abc\nimport zlib\n",
    first: "",
    one: "def one(a):\n    b = abc.ABC\n    return zlib.crc32(a), b\n",
    last: "",
};
const OURS: Module = Module {
    imports: "import abc\nfrom box import Lid\nimport zlib\n",
    first: "def lid():\n    return Lid(1)\n\n\n",
    ..BASE
};
const THEIRS: Module = Module {
    imports: "import abc\nfrom box import Tray\nimport zlib\n",
    last: "\n\ndef tray():\n    return Tray(2)\n",
    ..BASE
};

fn clean(name: &str, versions: [Module; 3], want: Option<&str>) {
    let [b, o, t] = versions.map(|v| v.text());
    assert_clean(name, [&b, &o, &t], want);
}

fn conflict(name: &str, versions: [Module; 3]) {
    let [b, o, t] = versions.map(|v| v.text());
    assert_conflict(name, [&b, &o, &t]);
}

/// `bad` conflicts for the reason `name` gives: `good`, without it, is clean.
fn only_bad_conflicts(name: &str, good: [Module; 3], bad: [Module; 3]) {
    clean(name, good, None);
    conflict(name, bad);
}

#[test]
fn names_from_one_module_become_one_import() {
    clean(
        "one module",
        [BASE, OURS, THEIRS],
        Some(
            "import abc\nfrom box import Lid, Tray\nimport zlib\n\n\ndef lid():\n    return Lid(1)\n\n\ndef one(a):\n    b = abc.ABC\n    return zlib.crc32(a), b\n\n\ndef tray():\n    return Tray(2)\n",
        ),
    );
}

const FIXTURES: [&str; 4] = [
    r#""""Fixtures for the kiln tests."""

from collections.abc import Generator
from time import time
from unittest.mock import MagicMock, patch

from kilnlib.parts.door import Door
import pytest

from kiln.auth import (
    DOMAIN as AUTH_DOMAIN,
    Credential,
    async_import,
)
from kiln.const import DOMAIN

from tests.common import Entry, load_list

CLIENT_ID = "1234"


@pytest.fixture
def credentials(app):
    """Register the credentials."""
    app.setup(AUTH_DOMAIN)
    async_import(app, DOMAIN, Credential(CLIENT_ID))


@pytest.fixture
def entry() -> Entry:
    """Return an entry."""
    return Entry(DOMAIN, expires=time() + 3600)


@pytest.fixture
def kiln() -> Generator[MagicMock]:
    """Mock the client."""
    with patch("kiln.Kiln", autospec=True) as cls:
        cls.doors = [Door(d) for d in load_list("doors.json")]
        yield cls
"#,
    r#""""Fixtures for the kiln tests."""

from collections.abc import AsyncGenerator, Generator
import time
from typing import Any
from unittest.mock import AsyncMock, MagicMock, patch

from kilnlib import Kiln
from kilnlib.errors import KilnError
from kilnlib.parts.door import Door
from kilnlib.parts.fan import FanBlade
import pytest

from kiln.auth import (
    Credential,
    async_import,
)
from kiln.const import DOMAIN

from tests.common import (
    Entry,
    load_list,
    load_object,
)

CLIENT_ID = "1234"


@pytest.fixture
def credentials(app):
    """Set up the credentials."""
    app.setup("auth")
    async_import(app, DOMAIN, Credential(CLIENT_ID))


@pytest.fixture
def entry() -> Entry:
    """Return an entry."""
    return Entry(DOMAIN, expires=time.time() + 3600)


def door_json(name: str) -> dict[str, Any]:
    """Return one door."""
    return {**load_object("door.json"), "name": name}


def kiln_error(status: int) -> KilnError:
    """Return an error."""
    return KilnError({"status": status})


@pytest.fixture
async def mixed_kiln() -> AsyncGenerator[MagicMock]:
    """Yield a client with a fan."""
    client = MagicMock(spec=Kiln)
    client.blades = AsyncMock(return_value=[FanBlade(1)])
    yield client


@pytest.fixture
def kiln() -> Generator[MagicMock]:
    """Mock the client."""
    with patch("kiln.Kiln", autospec=True) as cls:
        cls.doors = [Door(d) for d in load_list("doors.json")]
        yield cls
"#,
    r#""""Fixtures for the kiln tests."""

from collections.abc import Generator
from time import time
from unittest.mock import MagicMock, patch

from kilnlib.parts.door import Door
from kilnlib.parts.fan import FanSpeed
import pytest

from kiln.auth import (
    DOMAIN as AUTH_DOMAIN,
    Credential,
    async_import,
)
from kiln.const import DOMAIN

from tests.common import (
    Entry,
    load_list,
    load_object,
)

CLIENT_ID = "1234"

FAN_ID = "f1"


@pytest.fixture
def credentials(app):
    """Register the credentials."""
    app.setup(AUTH_DOMAIN)
    async_import(app, DOMAIN, Credential(CLIENT_ID))


@pytest.fixture
def entry() -> Entry:
    """Return an entry."""
    return Entry(DOMAIN, expires=time() + 3600)


@pytest.fixture
def kiln() -> Generator[MagicMock]:
    """Mock the client, with a real FanSpeed."""
    with patch("kiln.Kiln", autospec=True) as cls:
        cls.doors = [Door(d) for d in load_list("doors.json")]
        cls.speeds = {FAN_ID: FanSpeed(load_object("speed.json"))}
        yield cls
"#,
    r#""""Fixtures for the kiln tests."""

from collections.abc import AsyncGenerator, Generator
import time
from typing import Any
from unittest.mock import AsyncMock, MagicMock, patch

from kilnlib import Kiln
from kilnlib.errors import KilnError
from kilnlib.parts.door import Door
from kilnlib.parts.fan import FanBlade, FanSpeed
import pytest

from kiln.auth import (
    Credential,
    async_import,
)
from kiln.const import DOMAIN

from tests.common import (
    Entry,
    load_list,
    load_object,
)

CLIENT_ID = "1234"

FAN_ID = "f1"


@pytest.fixture
def credentials(app):
    """Set up the credentials."""
    app.setup("auth")
    async_import(app, DOMAIN, Credential(CLIENT_ID))


@pytest.fixture
def entry() -> Entry:
    """Return an entry."""
    return Entry(DOMAIN, expires=time.time() + 3600)


def door_json(name: str) -> dict[str, Any]:
    """Return one door."""
    return {**load_object("door.json"), "name": name}


def kiln_error(status: int) -> KilnError:
    """Return an error."""
    return KilnError({"status": status})


@pytest.fixture
async def mixed_kiln() -> AsyncGenerator[MagicMock]:
    """Yield a client with a fan."""
    client = MagicMock(spec=Kiln)
    client.blades = AsyncMock(return_value=[FanBlade(1)])
    yield client


@pytest.fixture
def kiln() -> Generator[MagicMock]:
    """Mock the client, with a real FanSpeed."""
    with patch("kiln.Kiln", autospec=True) as cls:
        cls.doors = [Door(d) for d in load_list("doors.json")]
        cls.speeds = {FAN_ID: FanSpeed(load_object("speed.json"))}
        yield cls
"#,
];

/// The shape of home-assistant's tests/components/lyric/conftest.py.
#[test]
fn fixtures_with_helpers_and_constants_from_both_sides_merge() {
    let [base, ours, theirs, want] = FIXTURES;
    assert_clean("fixtures", [base, ours, theirs], Some(want));
}

const SENSOR: [&str; 4] = [
    r#"from kiln.gauge.const import (
    ATTR_HEAT,
    ATTR_TREND,
)
from kiln.const import ATTR_ICON, GONE

from . import (
    READINGS,
    start,
    start_broken,
)


def test_error(app):
    """Test an error."""
    start_broken(app)
    assert app.get("gauge").state == GONE


def test_attributes(app):
    """Test the attributes."""
    start(app)
    attr = app.get("gauge").attributes
    assert attr[ATTR_HEAT] == READINGS[0].heat
    assert attr[ATTR_TREND] == READINGS[0].trend
    assert attr[ATTR_ICON] == "arrow"
"#,
    r#"from kiln.gauge.const import (
    ATTR_HEAT,
    ATTR_TREND,
)
from kiln.sensor import ATTR_CLASS, SensorClass
from kiln.const import ATTR_ICON, GONE

from . import (
    READINGS,
    start,
    start_broken,
)


def test_error(app):
    """Test an error."""
    start_broken(app)
    assert app.get("gauge").state == GONE


def test_attributes(app):
    """Test the attributes."""
    start(app)
    attr = app.get("gauge").attributes
    assert attr[ATTR_HEAT] == READINGS[0].heat
    assert attr[ATTR_TREND] == READINGS[0].trend
    assert attr[ATTR_ICON] == "arrow"
    assert attr[ATTR_CLASS] == SensorClass.MEASURED
"#,
    r#"from unittest.mock import patch

from freezer.api import Clock

from kiln.gauge.const import (
    ATTR_HEAT,
    ATTR_TREND,
)
from kiln.gauge.poll import INTERVAL
from kiln.const import ATTR_ICON, GONE

from . import READINGS, start


def test_error(app, clock: Clock):
    """Test an error and the recovery."""
    start(app)
    with patch("kiln.gauge.read", side_effect=OSError()):
        clock.tick(INTERVAL)
    assert app.get("gauge").state == GONE


def test_attributes(app):
    """Test the attributes."""
    start(app)
    attr = app.get("gauge").attributes
    assert attr[ATTR_HEAT] == READINGS[0].heat
    assert attr[ATTR_TREND] == READINGS[0].trend
    assert attr[ATTR_ICON] == "arrow"
"#,
    r#"from unittest.mock import patch

from freezer.api import Clock

from kiln.gauge.const import (
    ATTR_HEAT,
    ATTR_TREND,
)
from kiln.gauge.poll import INTERVAL
from kiln.sensor import ATTR_CLASS, SensorClass
from kiln.const import ATTR_ICON, GONE

from . import READINGS, start


def test_error(app, clock: Clock):
    """Test an error and the recovery."""
    start(app)
    with patch("kiln.gauge.read", side_effect=OSError()):
        clock.tick(INTERVAL)
    assert app.get("gauge").state == GONE


def test_attributes(app):
    """Test the attributes."""
    start(app)
    attr = app.get("gauge").attributes
    assert attr[ATTR_HEAT] == READINGS[0].heat
    assert attr[ATTR_TREND] == READINGS[0].trend
    assert attr[ATTR_ICON] == "arrow"
    assert attr[ATTR_CLASS] == SensorClass.MEASURED
"#,
];

/// The shape of home-assistant's tests/components/nightscout/test_sensor.py.
#[test]
fn an_import_and_an_assertion_beside_rewritten_tests_merge() {
    let [base, ours, theirs, want] = SENSOR;
    assert_clean("sensor", [base, ours, theirs], Some(want));
}

/// Both add names to one list, and one adds a group of imports after it.
#[test]
fn names_added_to_one_list_merge() {
    for (ours, theirs, want) in [
        ("Cup, Lid", "Cup, Tray", "from box import Cup, Lid, Tray\n"),
        (
            "Cup, Lid, make",
            "MAX, Cup",
            "from box import MAX, Cup, Lid, make\n",
        ),
        (
            "Cup, LidWithAVeryLongNameThatFillsHalf",
            "Cup, TrayWithAVeryLongNameThatFillsHalf",
            "from box import (\n    Cup,\n    LidWithAVeryLongNameThatFillsHalf,\n    TrayWithAVeryLongNameThatFillsHalf,\n)\n",
        ),
    ] {
        let uses = |names: &str| names.replace("Cup, ", "").replace(", Cup", "");
        let one = "def one():\n    return Cup, zlib\n";
        let first = format!("def a():\n    return {}\n\n\n", uses(ours));
        let last = format!("\n\ndef z(a: Ape):\n    return a, {}\n", uses(theirs));
        let group = "\nfrom zoo import Ape\n";
        let base = format!("from box import Cup\nimport zlib\n\n\n{one}");
        let o = format!("from box import {ours}\nimport zlib\n\n\n{first}{one}");
        let t = format!("from box import {theirs}\nimport zlib\n{group}\n\n{one}{last}");
        let want = format!("{want}import zlib\n{group}\n\n{first}{one}{last}");
        assert_clean(ours, [&base, &o, &t], Some(&want));
    }
}

#[test]
fn one_name_for_two_things_conflicts() {
    let theirs = |imports, last| Module {
        imports,
        last,
        ..THEIRS
    };
    let lid = "\n\ndef tray():\n    return Lid(2)\n";
    only_bad_conflicts(
        "from two modules",
        [
            BASE,
            OURS,
            theirs("import abc\nfrom can import Tray\nimport zlib\n", THEIRS.last),
        ],
        [
            BASE,
            OURS,
            theirs("import abc\nfrom can import Lid\nimport zlib\n", lid),
        ],
    );
    conflict(
        "as an alias",
        [
            BASE,
            OURS,
            theirs("import abc\nfrom box import Tray as Lid\nimport zlib\n", lid),
        ],
    );
    conflict(
        "defined by the other side",
        [
            BASE,
            OURS,
            Module {
                last: "\n\ndef Lid(a):\n    return Tray(a)\n",
                ..THEIRS
            },
        ],
    );
}

#[test]
fn one_thing_under_two_names_conflicts() {
    for (ours, theirs) in [
        ("from box import Cup as Lid", "from box import Cup as Tray"),
        ("import box as Lid", "import box as Tray"),
    ] {
        let [o, t] = [ours, theirs].map(|i| format!("import abc\n{i}\nimport zlib\n"));
        let base = BASE.text();
        let o = OURS.text().replace(OURS.imports, &o);
        let t = THEIRS.text().replace(THEIRS.imports, &t);
        assert_conflict(ours, [&base, &o, &t]);
    }
}

/// The shape of home-assistant's homeassistant/helpers/location.py: one side
/// drops an import that the other side's code still needs.
#[test]
fn a_dropped_import_the_other_side_uses_conflicts() {
    let dropped = Module {
        imports: "import abc\nfrom box import Lid\n",
        one: "def one(a):\n    b = abc.ABC\n    return a, b\n",
        ..OURS
    };
    let base = Module {
        imports: "import abc\nimport zlib\n",
        ..BASE
    };
    only_bad_conflicts(
        "in a new function",
        [base, dropped, THEIRS],
        [
            base,
            dropped,
            Module {
                last: "\n\ndef tray():\n    return Tray(zlib.crc32(b''))\n",
                ..THEIRS
            },
        ],
    );
    // Theirs edits another line of a function that still uses it.
    let two = "\n\ndef two(a):\n    c = 1\n    d = 2\n    e = 3\n    return zlib.crc32(a), c, d, e\n";
    let gone = "\n\ndef two(a):\n    c = 1\n    d = 2\n    e = 3\n    return a, c, d, e\n";
    let edited =
        "\n\ndef two(a):\n    c = Tray(1)\n    d = 2\n    e = 3\n    return zlib.crc32(a), c, d, e\n";
    conflict(
        "in an edited function",
        [
            Module { last: two, ..base },
            Module {
                last: gone,
                ..dropped
            },
            Module {
                last: edited,
                ..THEIRS
            },
        ],
    );
}

#[test]
fn a_rebound_import_the_other_side_uses_conflicts() {
    let base = Module {
        imports: "import abc\nfrom time import time\nimport zlib\n",
        one: "def one(a):\n    b = abc.ABC, zlib\n    return time(), b\n",
        ..BASE
    };
    let ours = Module {
        imports: "import abc\nfrom box import Lid\nimport time\nimport zlib\n",
        one: "def one(a):\n    b = abc.ABC, zlib\n    return time.time(), b\n",
        ..OURS
    };
    let theirs = Module {
        imports: "import abc\nfrom box import Tray\nfrom time import time\nimport zlib\n",
        one: base.one,
        ..THEIRS
    };
    only_bad_conflicts(
        "time",
        [base, ours, theirs],
        [
            base,
            ours,
            Module {
                last: "\n\ndef tray():\n    return Tray(time())\n",
                ..theirs
            },
        ],
    );
}

/// An import after a comment is no part of the block that is read.
#[test]
fn a_changed_import_outside_the_block_conflicts() {
    let with = |m: Module, line: &str| {
        m.text()
            .replacen("import abc\n", &format!("import abc\n{line}"), 1)
    };
    let (old, new) = (
        "from old import x  # noqa: F401\n",
        "from new import x  # noqa: F401\n",
    );
    let (b, o) = (with(BASE, old), with(OURS, old));
    assert_clean("the same", [&b, &o, &with(THEIRS, old)], None);
    assert_conflict("changed", [&b, &o, &with(THEIRS, new)]);
}

/// So does a name in a list over several lines, wherever the statement is.
#[test]
fn a_changed_name_in_a_list_outside_the_block_conflicts() {
    const LIST: &str = "from shop import (\n    Ape,\n    Cup,\n)\n";
    let indented = LIST.replace("    ", "        ").replace("\n)", "\n    )");
    for (name, before) in [
        ("a later block", format!("LIMIT = 3\n\n{LIST}")),
        ("if", format!("if abc.TYPE_CHECKING:\n    {indented}")),
        (
            "try",
            format!("LIMIT = 3\n\ntry:\n    {indented}except ImportError:\n    pass\n"),
        ),
        (
            "after a call",
            format!("sys.path.insert(0, \"lib\")\n{LIST}"),
        ),
        (
            "after a comment",
            format!("import shelf  # the big one\n{LIST}"),
        ),
        ("a function", format!("def zero():\n    {indented}    return Cup\n")),
    ] {
        let with = |m: Module, more: &str| {
            let imports = m.imports;
            m.text()
                .replacen(imports, &format!("{imports}\n{more}"), 1)
                .replace("Lid(1)", "Lid(Cup)")
        };
        let (b, o) = (with(BASE, &before), with(OURS, &before));
        assert_clean(name, [&b, &o, &with(THEIRS, &before)], None);
        for (old, new) in [
            (" Cup,", " Mug as Cup,"),
            (" Cup,", " Mug,"),
            (" Ape,", " Ape,\n        Lid,"),
            ("from shop", "from mall"),
        ] {
            let after = before.replacen(old, new, 1);
            assert_ne!(before, after);
            assert_conflict(
                &format!("{name}: {new}"),
                [&b, &o, &with(THEIRS, &after)],
            );
        }
    }
}

/// A new import in a block may bind a name the other side has just imported.
#[test]
fn a_new_import_in_a_block_conflicts() {
    for new in [
        "if abc.TYPE_CHECKING:\n    from can import Lid\n",
        "LIMIT = 3\n\ntry:\n    from can import Lid\nexcept ImportError:\n    pass\n",
    ] {
        let theirs = THEIRS
            .text()
            .replacen(THEIRS.imports, &format!("{}\n{new}", THEIRS.imports), 1);
        assert_conflict(new, [&BASE.text(), &OURS.text(), &theirs]);
    }
}

/// A side drops its own binding of a name but leaves a use of it in place,
/// and the other side imports that name: the use would read the import.
#[test]
fn a_name_a_side_stops_binding_conflicts() {
    const BODY: &str = "    b = 1\n    c = 2\n    d = 3\n    return Hat(a), b, c, d\n";
    let method = |params: &str| {
        let body = BODY.replace("    ", "        ");
        format!(
            "\n\nclass Shop:\n    size = 1\n\n    @staticmethod\n    def two({params}):\n{body}"
        )
    };
    let function = |params: &str, first: &str| format!("\n\ndef two({params}):\n{first}{BODY}");
    let module = |first: &str| format!("\n\n{first}LIMIT = 3\n\n\ndef two(a):\n{BODY}");
    let class = |first: &str| {
        format!("\n\nclass Shop:\n{first}    a = 1\n    b = 2\n    d = 4\n    c = Hat\n")
    };
    for (name, before, after) in [
        ("parameter", function("a, Hat", ""), function("a", "")),
        (
            "local",
            function("a", "    Hat = a.hat\n"),
            function("a", ""),
        ),
        ("module level", module("Hat = abc.ABC\n"), module("")),
        ("class attribute", class("    Hat = 3\n"), class("")),
        ("method", method("a, Hat"), method("a")),
    ] {
        let texts = |bound: &str| {
            [(BASE, &before), (OURS, &after), (THEIRS, &before)].map(|(m, more)| {
                let one = format!("{}{}", m.one, more.replace("Hat", bound));
                m.text().replacen(m.one, &one, 1)
            })
        };
        // No import binds `Hat`: the same edit is clean.
        let [b, o, t] = texts("Hat");
        assert_clean(name, [&b, &o, &t], None);
        let [b, o, t] = texts("Tray");
        assert_conflict(name, [&b, &o, &t]);
    }
}

/// A line in every version that makes the order or the names a guess.
#[test]
fn a_star_import_or_a_directive_conflicts() {
    for line in [
        "# fmt: off\nimport shelf\n# fmt: on",
        "from shelf import *",
        "from shelf import \\\n    *",
        "import shelf  # isort: skip",
    ] {
        let with = |m: Module| {
            m.text()
                .replacen("import abc\n", &format!("import abc\n{line}\n"), 1)
        };
        let [b, o, t] = [BASE, OURS, THEIRS].map(with);
        assert_conflict(line, [&b, &o, &t]);
    }
    let with = |m: Module| {
        m.text()
            .replacen("import abc\n", "import abc\nimport shelf\n", 1)
    };
    let [b, o, t] = [BASE, OURS, THEIRS].map(with);
    assert_clean("plain", [&b, &o, &t], None);
}

#[test]
fn imports_in_a_block_conflict() {
    for (name, open, close) in [
        ("try", "try:\n", "except ImportError:\n    box = None\n"),
        ("if", "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n", ""),
    ] {
        let inside = |m: Module| {
            let imports = m.imports.lines().map(|l| format!("    {l}\n"));
            let imports: String = imports.collect();
            m.text()
                .replacen(m.imports, &format!("{open}{imports}{close}"), 1)
        };
        let [b, o, t] = [BASE, OURS, THEIRS].map(inside);
        assert_conflict(name, [&b, &o, &t]);
    }
}

#[test]
fn a_comment_among_the_new_imports_conflicts() {
    for imports in [
        "import abc\n# The big one.\nfrom box import Tray\nimport zlib\n",
        "import abc\nfrom box import Tray  # the big one\nimport zlib\n",
        "import abc\nfrom box import (\n    # The big one.\n    Tray,\n)\nimport zlib\n",
    ] {
        conflict(imports, [BASE, OURS, Module { imports, ..THEIRS }]);
    }
}

#[test]
fn an_import_nothing_uses_conflicts() {
    for last in [
        "\n\ndef tray():\n    return 2\n",
        "\n\ndef tray():\n    return 2  # not a Tray\n",
        "\n\ndef tray(a):\n    return a.Tray(Tray=2)\n",
    ] {
        conflict(last, [BASE, OURS, Module { last, ..THEIRS }]);
    }
}

#[test]
fn imports_one_side_reordered_conflict() {
    let base = Module {
        imports: "import gzip\nimport bz2\nimport abc\nimport zlib\n",
        one: "def one(a):\n    b = abc.ABC, bz2, gzip\n    return zlib.crc32(a), b\n",
        ..BASE
    };
    let ours = Module {
        imports: "import gzip\nimport bz2\nimport abc\nfrom box import Lid\nimport zlib\n",
        one: base.one,
        ..OURS
    };
    let theirs = |imports| Module {
        imports,
        one: base.one,
        ..THEIRS
    };
    only_bad_conflicts(
        "order",
        [
            base,
            ours,
            theirs("import gzip\nimport bz2\nimport abc\nfrom box import Tray\nimport zlib\n"),
        ],
        [
            base,
            ours,
            theirs("import bz2\nimport gzip\nimport abc\nfrom box import Tray\nimport zlib\n"),
        ],
    );
}

/// Each side may have its own idea of what takes the old import's place.
#[test]
fn an_import_both_sides_replaced_conflicts() {
    let base = Module {
        imports: "import abc\nfrom attic import Cup\nimport zlib\n",
        ..BASE
    };
    let kept = Module {
        imports: "import abc\nfrom attic import Cup\nfrom box import Tray\nimport zlib\n",
        ..THEIRS
    };
    only_bad_conflicts("replaced", [base, OURS, kept], [base, OURS, THEIRS]);
}

/// The module one side left may be gone.
#[test]
fn a_module_the_other_side_left_conflicts() {
    let base = Module {
        imports: "import abc\nimport zlib\n\nfrom kiln.old import fire\n",
        one: "def one(a):\n    b = abc.ABC\n    return zlib.crc32(a), b, fire\n",
        ..BASE
    };
    let ours = Module {
        imports: "import abc\nfrom box import Lid\nimport zlib\n\nfrom oven.new import fire\n",
        one: base.one,
        ..OURS
    };
    let theirs = |imports, last| Module {
        imports,
        last,
        one: base.one,
        ..THEIRS
    };
    let good =
        "import abc\nfrom box import Tray\nimport zlib\n\nfrom kiln.old import fire\n";
    clean("left", [base, ours, theirs(good, THEIRS.last)], None);
    for (imports, last) in [
        (
            "import abc\nfrom box import Tray\nimport zlib\n\nfrom kiln.old import fire, heat\n",
            "\n\ndef tray():\n    return Tray(heat)\n",
        ),
        (
            "import abc\nfrom box import Tray\nimport zlib\n\nfrom kiln import old\nfrom kiln.old import fire\n",
            "\n\ndef tray():\n    return Tray(old)\n",
        ),
        (
            "import abc\nfrom box import Tray\nimport zlib\n\nfrom kiln.near import heat\nfrom kiln.old import fire\n",
            "\n\ndef tray():\n    return Tray(heat)\n",
        ),
        (good, "\n\ndef tray():\n    return Tray(patch(\"kiln.old.heat\"))\n"),
        (good, "\n\ndef tray():\n    return Tray(fire)\n"),
    ] {
        conflict(last, [base, ours, theirs(imports, last)]);
    }
}

#[test]
fn different_future_imports_conflict() {
    let future = |m: Module| format!("from __future__ import annotations\n\n{}", m.text());
    let [b, o, t] = [BASE, OURS, THEIRS].map(future);
    assert_clean("the same", [&b, &o, &t], None);
    assert_conflict("one side adds it", [&BASE.text(), &OURS.text(), &t]);
    assert_conflict("one side drops it", [&b, &o, &THEIRS.text()]);
}
