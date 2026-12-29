//! A private attribute one side renamed beside a statement the other side
//! added (bead yonk-cw5k9.43): what merges, and what must stay a conflict.

use std::path::Path;
use yonk_core::line::{merge_lines, DiffAlgorithm, Labels};
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// Merge in both side orders, with the default diff and with the merge
/// driver's (histogram). The line merge must conflict: else no rule is asked.
fn each_way([base, ours, theirs]: [&str; 3], mut check: impl FnMut(&str, MergeOutcome)) {
    assert!(
        merge_lines(base, ours, theirs, &Labels::default()).conflicts > 0,
        "the line merge is clean, so this tests nothing"
    );
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (order, [o, t]) in [("as is", [ours, theirs]), ("swapped", [theirs, ours])] {
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            let got = merge_files(Path::new("a.py"), base, o, t, &opts).expect("never errors");
            check(&format!("{order}, {diff:?}"), got);
        }
    }
}

fn assert_clean(texts: [&str; 3], want: &str) {
    each_way(texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{how}"),
        MergeOutcome::Conflict { merged, .. } => panic!("{how} conflicts:\n{merged}"),
    });
}

/// `text` with each `from` made `to`; `from` must be there.
fn edit(text: &str, edits: &[(&str, &str)]) -> String {
    edits.iter().fold(text.to_owned(), |text, (from, to)| {
        assert!(text.contains(from), "no {from:?} in:\n{text}");
        text.replace(from, to)
    })
}

const BASE: &str = "\
class Poller:
    \"\"\"Poll one device.\"\"\"

    def __init__(self, link):
        \"\"\"Keep what polling needs.\"\"\"
        self._link = link

    def poll(self):
        \"\"\"Read once.\"\"\"
        return self._link.read()

    def close(self):
        \"\"\"Poll no more.\"\"\"
        self.done = True
";
const RENAME: (&str, &str) = ("self._link", "self.link");
const SIGNATURE: (&str, &str) = ("self, link)", "self, link, limit)");
const SET: &str = "        self._link = link\n";
const AFTER: (&str, &str) = (SET, "        self._link = link\n        self.limit = limit\n");
const BEFORE: (&str, &str) = (SET, "        self.limit = limit\n        self._link = link\n");

/// `base`, where ours makes the edits `ours` and theirs the edits `theirs`.
fn sides(base: &str, ours: &[(&str, &str)], theirs: &[(&str, &str)]) -> [String; 3] {
    [base.to_owned(), edit(base, ours), edit(base, theirs)]
}

/// The result must be theirs with the new name.
fn clean(texts: [String; 3]) {
    let want = edit(&texts[2], &[RENAME]);
    assert_clean(texts.each_ref().map(String::as_str), &want);
}

fn conflict(texts: [String; 3]) {
    each_way(texts.each_ref().map(String::as_str), |how, got| {
        if let MergeOutcome::Clean(text) = got {
            panic!("{how} merges clean:\n{text}");
        }
    });
}

/// A conflict when `extra` is at the end of all three files, though the same
/// merge without it is clean.
fn conflict_beside(extra: &str) {
    clean(sides(BASE, &[RENAME], &[SIGNATURE, AFTER]));
    let base = [BASE, extra].concat();
    conflict(sides(&base, &[("self._link", "self.link")], &[SIGNATURE, AFTER]));
}

/// A conflict when theirs puts `added` after the renamed statement.
fn conflict_added(added: &str) {
    let after = [SET, added].concat();
    conflict(sides(BASE, &[RENAME], &[SIGNATURE, (SET, &after)]));
}

/// Theirs also adds `method` at the end of the class.
fn with_method(method: &str) -> [String; 3] {
    let mut texts = sides(BASE, &[RENAME], &[SIGNATURE, AFTER]);
    texts[2].push_str(method);
    texts
}

#[test]
fn a_statement_added_after_the_renamed_one_merges() {
    clean(sides(BASE, &[RENAME], &[SIGNATURE, AFTER]));
}

#[test]
fn a_statement_added_before_the_renamed_one_merges() {
    clean(sides(BASE, &[RENAME], &[SIGNATURE, BEFORE]));
}

#[test]
fn several_plain_statements_merge() {
    let after = [
        SET,
        "        self.limit = limit\n        self.seen = []\n        self.lock = Lock(name=\"poll\")\n",
    ]
    .concat();
    clean(sides(BASE, &[RENAME], &[SIGNATURE, (SET, &after)]));
}

#[test]
fn the_method_that_uses_the_attribute_split_in_two_merges() {
    let split = (
        "        \"\"\"Read once.\"\"\"\n",
        "        \"\"\"Read once.\"\"\"\n        with self.limit:\n            return self._poll()\n\n    def _poll(self):\n",
    );
    // Without a line between them, the two edits of `poll` would touch too.
    let doc = split.0;
    let base = edit(BASE, &[(doc, &[doc, "        # The device answers at once.\n"].concat())]);
    clean(sides(&base, &[RENAME], &[SIGNATURE, AFTER, split]));
}

const OTHER_CLASS: &str = "

class Writer:
    \"\"\"Write to one device.\"\"\"

    def __init__(self, link):
        self.link = link
";

#[test]
fn a_new_class_with_its_own_attribute_of_that_name_merges() {
    let mut texts = sides(BASE, &[RENAME], &[SIGNATURE, AFTER]);
    texts[2].push_str(OTHER_CLASS);
    clean(texts);
}

/// Conflicts when theirs adds `extra` at the end of the file and makes `edits`.
fn conflict_with(edits: &[(&str, &str)], extra: &str) {
    let edits = [&[SIGNATURE, AFTER], edits].concat();
    let mut texts = sides(BASE, &[RENAME], &edits);
    // Without `extra` the edits are no trouble.
    clean(texts.clone());
    texts[2].push_str(extra);
    conflict(texts);
}

const CLOSE: &str = "    def close(self):\n        \"\"\"Poll no more.\"\"\"\n";

/// The `self` of the wrapper is the `Poller`.
#[test]
fn a_decorator_class_that_sets_the_new_name_conflicts() {
    let decorated = ["    @counted()\n", CLOSE].concat();
    conflict_with(
        &[(CLOSE, &decorated)],
        "\n\nclass counted:\n    def __call__(self, method):\n        def wrapper(self, *args):\n            self.link = len(args)\n            return method(self, *args)\n        return wrapper\n",
    );
    conflict_with(
        &[(CLOSE, &decorated)],
        "\n\nclass counted:\n    def __call__(self, method):\n        return lambda self: method(self, self.link)\n",
    );
}

#[test]
fn a_static_method_that_sets_the_new_name_conflicts() {
    let put = [CLOSE, "        TAG.put(self)\n"].concat();
    for body in [
        "    @staticmethod\n    def put(self):\n        self.link = 1\n",
        "    def set(self):\n        self.link = 1\n\n    put = staticmethod(set)\n",
        "    def set(self):\n        self.link = 1\n\n    def put(self, item, set=set):\n        set(item)\n",
        "    def __set(self):\n        self.link = 1\n\n    put = staticmethod(_Tag__set)\n",
        "    @keep\n    def put(self):\n        self.link = 1\n",
        "    def put(other, self):\n        self.link = 1\n",
        "    def put(self, item):\n        self = item\n        self.link = 1\n",
        "    def put(self, items):\n        for self in items:\n            self.link = 1\n",
    ] {
        conflict_with(&[(CLOSE, &put)], &["\n\nclass Tag:\n", body].concat());
    }
}

/// `Writer`, or a class that extends it, as a value: `Writer.run(self)` sets
/// the `link` of the `Poller`.
#[test]
fn a_method_called_on_another_object_conflicts() {
    let run = "\n    def run(self):\n        self.link = 1\n";
    let writer = [OTHER_CLASS, run].concat();
    for (body, extra) in [
        ("Writer.run(self)", ""),
        ("WRITER.run(self)", "\n\nWRITER = Writer\n"),
        ("Fast.run(self)", "\n\nclass Fast(Writer):\n    pass\n"),
        (
            "Faster.run(self)",
            "\n\nclass Faster(Fast):\n    pass\n\n\nclass Fast(Writer):\n    pass\n",
        ),
        ("KEPT[0].run(self)", "\n\n@keep\nclass Fast(Writer):\n    pass\n"),
        ("WRITER.run.__func__(self)", "\n\nWRITER = Writer(1)\n"),
        (
            "WRITER.run(self)",
            "\n\ndef f(x: Writer):\n    pass\n\n\nWRITER = signature(f).parameters[\"x\"].annotation\n",
        ),
    ] {
        let call = [CLOSE, "        ", body, "\n"].concat();
        let mut texts = sides(BASE, &[RENAME], &[SIGNATURE, AFTER, (CLOSE, &call)]);
        texts[2].push_str(&writer);
        texts[2].push_str(extra);
        conflict(texts);
    }
}

#[test]
fn a_method_borrowed_from_another_class_conflicts() {
    let run = "\n    def run(self):\n        self.link = 1\n";
    let mut texts = with_method("\n    run = Writer.run\n");
    for text in &mut texts {
        *text = [OTHER_CLASS.trim_start(), run, "\n\n", text].concat();
    }
    conflict(texts);
}

/// The other way round: a method of `Poller` in base sets the `link` of the
/// `Writer` theirs adds.
#[test]
fn a_method_of_the_renamed_class_lent_to_another_conflicts() {
    let texts = |method: &str| {
        let base = [BASE, method].concat();
        let mut texts = sides(&base, &[RENAME], &[SIGNATURE, AFTER]);
        texts[2].push_str(OTHER_CLASS);
        texts[2].push_str("\n    def pass_to(self, poller):\n        poller.put(self)\n");
        texts
    };
    clean(texts("\n    def put(self, item):\n        self._link = item\n        return True\n"));
    conflict(texts(
        "\n    @staticmethod\n    def put(self):\n        self._link = 1\n        return True\n",
    ));
}

/// `Writer` is made or extended and named in annotations, and its method has
/// the `@override` of `typing`.
#[test]
fn a_class_with_the_new_name_that_lends_nothing_merges() {
    let run = "\n    @override\n    def run(self):\n        return self.link\n";
    let own = |import: &str, extra: &str| {
        let mut texts = sides(BASE, &[RENAME], &[SIGNATURE, AFTER]);
        texts[2].push_str(&[OTHER_CLASS, run, extra].concat());
        texts.map(|t| [import, "\n\n\n", &t].concat())
    };
    let typing = "from typing import Any, override";
    let make = "\n\ndef make(link) -> Writer:\n    \"\"\"Make a Writer.\"\"\"\n    return Writer(link)\n";
    let extend = "\n\nclass Fast(Writer):\n    pass\n\n\ndef first(all: list[Writer]) -> Fast:\n    return all[0]\n";
    for extra in ["", make, extend] {
        clean(own(typing, extra));
    }
    // Any other decorator may keep the function.
    conflict(own("from hooks import override", ""));
    conflict(own("from typing import override\n\noverride = keep", ""));
}

#[test]
fn files_without_a_final_newline_merge() {
    let texts = sides(BASE, &[RENAME], &[SIGNATURE, AFTER]);
    clean(texts.map(|t| t.trim_end().to_owned()));
}

#[test]
fn a_rename_that_misses_a_use_conflicts() {
    conflict(sides(
        BASE,
        &[("self._link = link", "self.link = link")],
        &[SIGNATURE, AFTER],
    ));
}

#[test]
fn new_code_with_the_old_name_beside_the_rename_conflicts() {
    conflict_added("        self.limit = self._link.limit\n");
}

#[test]
fn new_code_with_the_old_name_in_a_new_method_conflicts() {
    clean(with_method("\n    def slow(self):\n        return self.limit\n"));
    conflict(with_method("\n    def slow(self):\n        return self._link.slow()\n"));
}

#[test]
fn an_old_name_defined_at_class_level_conflicts() {
    let doc = "    \"\"\"Poll one device.\"\"\"\n";
    let base = edit(BASE, &[(doc, &[doc, "\n    _link = None\n"].concat())]);
    conflict(sides(&base, &[RENAME], &[SIGNATURE, AFTER]));
    // Also when the rename reaches it.
    conflict(sides(&base, &[("_link", "link")], &[SIGNATURE, AFTER]));
}

#[test]
fn an_old_name_in_another_class_conflicts() {
    conflict_beside(&OTHER_CLASS.replace("self.link", "self._link"));
}

#[test]
fn an_old_name_in_a_string_or_a_comment_conflicts() {
    conflict_beside("\n\nFIELDS = [\"_link\"]\n");
    conflict_beside("\n\n# Tests replace _link.\nFIELDS = []\n");
}

#[test]
fn a_statement_that_changes_what_the_renamed_one_reads_conflicts() {
    let before = ["        link = limit.wrap()\n", SET].concat();
    conflict(sides(BASE, &[RENAME], &[SIGNATURE, (SET, &before)]));
    let before = ["        state = link.open()\n", SET].concat();
    conflict(sides(BASE, &[RENAME], &[SIGNATURE, (SET, &before)]));
}

#[test]
fn a_new_name_the_class_already_has_conflicts() {
    for member in [
        "\n    def link(self):\n        return 1\n",
        "\n    @property\n    def link(self):\n        return 1\n",
        "\n    def reset(self):\n        self.link = None\n",
        "\n    link = None\n",
    ] {
        conflict_beside(member);
    }
}

#[test]
fn a_new_name_the_adding_side_gives_the_class_conflicts() {
    conflict(with_method("\n    def link(self):\n        return 1\n"));
    conflict(with_method("\n    def reset(self):\n        self.link = None\n"));
}

#[test]
fn a_subclass_in_the_file_conflicts() {
    conflict_beside("\n\nclass Fast(Poller):\n    \"\"\"Poll often.\"\"\"\n");
}

/// Subclasses of `P` that use the new name for something of their own.
const ALIASED: [&str; 2] = [
    "\n\nclass Fast(P):\n    def link(self):\n        return \"fast\"\n",
    "\n\nclass Fast(P):\n    def tune(self):\n        self.link = \"fast\"\n",
];

/// Conflicts whether `extra` is in base or theirs adds it.
fn conflict_in_base_or_added(extra: &str) {
    conflict_beside(extra);
    conflict(with_method(extra));
}

#[test]
fn a_subclass_through_an_alias_conflicts() {
    for alias in [
        "P = Poller",
        "P: type = Poller",
        "P, Q = Poller, None",
        "Q = P = Poller",
        "P = Poller if FAST else None",
        "print(P := Poller)",
        "x: (P := Poller) = None",
        "for P in [Poller]:\n    pass",
        "P = type(make())",
        "P = globals()[\"Poller\"]",
        "def f(x: Poller):\n    pass\n\n\nP = f.__annotations__[\"x\"]",
        "def f(x: Poller):\n    pass\n\n\nP = get_type_hints(f)[\"x\"]",
        "def f(x: Poller):\n    pass\n\n\nP = get_annotations(f)[\"x\"]",
        // No name of this one is on a list: only the check of bases refuses it.
        "def f(x: Poller):\n    pass\n\n\nP = signature(f).parameters[\"x\"].annotation",
    ] {
        for subclass in ALIASED {
            let alias = ["\n\n", alias, "\n"].concat();
            conflict_in_base_or_added(&[&alias, subclass].concat());
            // The alias is in base and theirs adds only the subclass.
            let base = [BASE, &alias].concat();
            let mut texts = sides(&base, &[RENAME], &[SIGNATURE, AFTER]);
            texts[2].push_str(subclass);
            conflict(texts);
        }
    }
}

#[test]
fn a_class_passed_on_conflicts() {
    conflict_in_base_or_added(
        "\n\ndef fast(base):\n    class Fast(base):\n        def link(self):\n            return 1\n\n    return Fast\n\n\nFast = fast(Poller)\n",
    );
    conflict_in_base_or_added(
        "\n\nFast = type(\"Fast\", (Poller,), {\"link\": 1})\n",
    );
    conflict_in_base_or_added(
        "\n    @classmethod\n    def fast(cls):\n        class Fast(cls):\n            def link(self):\n                return 1\n\n        return Fast\n",
    );
}

#[test]
fn a_class_named_in_annotations_and_text_merges() {
    let extra = "\n\ndef first(all: list[Poller], other: Poller | None = None) -> Poller:\n    \"\"\"The first Poller.\"\"\"\n    # A Poller.\n    found: Poller = all[0]\n    return found\n";
    clean(with_method(extra));
    let base = [BASE, extra].concat();
    clean(sides(&base, &[RENAME], &[SIGNATURE, AFTER]));
}

#[test]
fn a_base_class_in_the_file_conflicts() {
    let own = |text: String| {
        let text = edit(&text, &[("class Poller:", "class Poller(Device):")]);
        ["class Device:\n    \"\"\"Any device.\"\"\"\n\n\n", &text].concat()
    };
    conflict(sides(BASE, &[RENAME], &[SIGNATURE, AFTER]).map(own));
    // One from another file is fine.
    let own = |text: String| {
        let text = edit(&text, &[("class Poller:", "class Poller(Device):")]);
        ["from devices import Device\n\n\n", &text].concat()
    };
    clean(sides(BASE, &[RENAME], &[SIGNATURE, AFTER]).map(own));
}

#[test]
fn a_base_class_in_the_file_under_another_name_conflicts() {
    let device = "class Device:\n    \"\"\"Any device.\"\"\"\n\n    def link(self):\n        return 1\n\n\nD = Device\n\n\n";
    let own = |text: String| [device, &edit(&text, &[("class Poller:", "class Poller(D):")])].concat();
    conflict(sides(BASE, &[RENAME], &[SIGNATURE, AFTER]).map(own));
}

#[test]
fn a_base_that_is_no_plain_name_conflicts() {
    for bases in [
        "devices.Device",
        "make()",
        "*DEVICES",
        "Device, metaclass=Meta",
        "devices.Device[dict]",
    ] {
        let own = |text: String| {
            let class = ["class Poller(", bases, "):"].concat();
            let text = edit(&text, &[("class Poller:", &class)]);
            ["from devices import Device\n\n\n", &text].concat()
        };
        conflict(sides(BASE, &[RENAME], &[SIGNATURE, AFTER]).map(own));
        conflict_in_base_or_added(&["\n\nclass Other(", bases, "):\n    pass\n"].concat());
    }
}

#[test]
fn an_imported_base_that_two_classes_share_merges() {
    let own = |text: String| {
        let text = edit(&text, &[("class Poller:", "class Poller(Device[dict]):")]);
        ["from devices import Device\n\n\n", &text].concat()
    };
    let mut texts = sides(BASE, &[RENAME], &[SIGNATURE, AFTER]).map(own);
    texts[2].push_str(&OTHER_CLASS.replace("class Writer:", "class Settings(Device[dict]):"));
    clean(texts);
}

/// Python reads a full-width letter in a name as the ASCII one.
#[test]
fn an_old_name_in_other_letters_conflicts() {
    for value in ["self._\u{ff4c}ink.slow()", "f\"{self._\u{ff4c}ink}\""] {
        let method = ["\n    def slow(self):\n        return ", value, "\n"].concat();
        conflict(with_method(&method));
    }
}

#[test]
fn a_new_name_taken_in_other_letters_conflicts() {
    conflict_in_base_or_added("\n    def \u{ff4c}ink(self):\n        return 1\n");
    conflict_in_base_or_added("\n    def reset(self):\n        self.\u{ff4c}ink = None\n");
}

/// In `class Poller`, Python reads `self.__link` as `self._Poller__link`.
#[test]
fn a_new_name_that_is_a_mangled_one_conflicts() {
    let method = "\n    def reset(self):\n        self.__link = None\n";
    // With another new name the method is no trouble.
    clean(with_method(method));
    for new in ["self._Poller__link", "self._Device__link", "self.link__"] {
        let rename = ("self._link", new);
        let mut texts = sides(BASE, &[rename], &[SIGNATURE, AFTER]);
        texts[2].push_str(method);
        conflict(texts);
        let base = [BASE, method].concat();
        conflict(sides(&base, &[rename], &[SIGNATURE, AFTER]));
    }
}

#[test]
fn an_old_name_that_is_a_mangled_one_conflicts() {
    let method = "\n    def slow(self):\n        return self.__x.slow()\n";
    clean(with_method(method));
    let mut texts = sides(BASE, &[RENAME], &[SIGNATURE, AFTER])
        .map(|t| t.replace("self._link", "self._Poller__x"));
    texts[2].push_str(method);
    conflict(texts);
}

#[test]
fn a_subclass_named_in_other_letters_conflicts() {
    conflict_in_base_or_added(
        "\n\nclass Fast(\u{ff30}oller):\n    def link(self):\n        return 1\n",
    );
}

#[test]
fn other_letters_in_text_merge() {
    clean(with_method(
        "\n    def unit(self):\n        # Always °C.\n        return \"über\"\n",
    ));
}

#[test]
fn attributes_looked_up_by_name_conflict() {
    conflict_beside("\n\ndef read(poller, name):\n    return getattr(poller, name)\n");
    conflict_beside("\n\nFIELDS = [\"link\"]\n");
}

/// `case Any(link=found)` reads the attribute without writing `item.link`.
#[test]
fn a_class_pattern_with_the_new_name_conflicts() {
    for pattern in ["object(link=found)", "[object(limit=_, link=found)]"] {
        let body = [
            "match item:\n            case ",
            pattern,
            ":\n                return found\n",
        ]
        .concat();
        let inside = ["\n    def find(self, item):\n        ", &body].concat();
        let outside = ["\n\ndef find(item):\n    if item:\n        ", &body].concat();
        conflict_in_base_or_added(&inside);
        conflict_in_base_or_added(&outside);
        // Another attribute is fine.
        clean(with_method(&outside.replace("link=", "size=")));
    }
}

/// `case item.link:` reads the attribute, though the syntax tree has no
/// attribute there.
#[test]
fn a_value_pattern_with_the_new_name_conflicts() {
    for pattern in [
        "NAME.link",
        "(NAME.link, _)",
        "[_, NAME.link]",
        "NAME.link | None",
        "{NAME.link: _}",
        "{\"state\": NAME.link}",
        "object(state=NAME.link)",
        "NAME.link()",
        "NAME.link.up",
        "NAME.link as found",
    ] {
        let code = |head: &str, name: &str, indent: &str| {
            let pattern = pattern.replace("NAME", name);
            [
                head,
                indent,
                "match state:\n",
                indent,
                "    case ",
                &pattern,
                ":\n",
                indent,
                "        return True\n",
            ]
            .concat()
        };
        let inside = code("\n    def is_up(self, state):\n", "self", "        ");
        let outside = code("\n\ndef is_up(item, state):\n", "item", "    ");
        for extra in [inside, outside] {
            conflict_in_base_or_added(&extra);
            // The old name in new code of the other side.
            conflict(with_method(&extra.replace(".link", "._link")));
            // Another attribute is fine.
            clean(with_method(&extra.replace(".link", ".size")));
        }
    }
}

/// A variable, a parameter or an import of the new name is no attribute.
#[test]
fn a_variable_with_the_new_name_merges() {
    for body in [
        "link = 1\nlink += 1\nreturn -link + 1, not link, link < 2 or link",
        "for link in state:\n    print(link, link[0], state[link], state[link:], f\"{link:{link}}\")",
        "with state as link:\n    link.read()",
        "return [link for link in state if link], {link: link}, {link}, (link,)",
        "first, link = state\n[first, link] = state\ndel link",
        "return lambda link, *rest: (yield link) if link else state(*link, **link)",
        "import link\nfrom state import link\nimport state as link",
        "def read(link: int = 1, *, other=link) -> None:\n    raise link from link\nreturn read",
        "if link := state:\n    assert link\nwhile link:\n    return link",
        "try:\n    state()\nexcept ValueError as link:\n    return state(link=link)",
    ] {
        let code = |head: &str, indent: &str| {
            let lines = body.lines().map(|l| [indent, l, "\n"].concat());
            [head.to_owned(), lines.collect()].concat()
        };
        clean(with_method(&code("\n    def use(self, state):\n", "        ")));
        clean(with_method(&code("\n\ndef use(state):\n", "    ")));
    }
}

/// `isinstance(item, HasLink)` asks whether `item` has the new name.
#[test]
fn a_protocol_with_the_new_name_conflicts() {
    for head in [
        "@runtime_checkable\nclass HasLink(Protocol):\n",
        "@runtime_checkable\nclass HasLink(Sized, Protocol[T]):\n",
        // The old name of `runtime_checkable` in typing_extensions.
        "@runtime\nclass HasLink(Protocol):\n",
        // The base may be a protocol of another file.
        "@runtime_checkable\nclass HasLink(Linked):\n",
    ] {
        for member in ["link: object", "def link(self): ..."] {
            let class = ["\n\n", head, "    ", member, "\n"].concat();
            let ask = "\n\ndef has(item):\n    return isinstance(item, HasLink)\n";
            conflict_in_base_or_added(&[&class, ask].concat());
        }
    }
}

/// These list or save the attributes by name, or look one up.
#[test]
fn attributes_listed_by_name_conflict() {
    for value in [
        "dir(item)",
        "inspect.getmembers(item)",
        "inspect.getmembers_static(item)",
        "inspect.getattr_static(item, name)",
        "item.__dir__()",
        "item.__getstate__()",
        "item.__setstate__(name)",
        "item.__reduce__()",
        "item.__reduce_ex__(2)",
        "methodcaller(name)(item)",
    ] {
        conflict_in_base_or_added(
            &["\n\ndef dump(item, name):\n    return ", value, "\n"].concat(),
        );
    }
}

/// The base class of another file probably keeps what it gets as `self.link`.
#[test]
fn a_new_name_passed_to_the_base_class_conflicts() {
    let own = |text: String| {
        let text = edit(&text, &[("class Poller:", "class Poller(Device):")]);
        ["from devices import Device\n\n\n", &text].concat()
    };
    let method = |call: &str| {
        let code = ["\n    def restart(self, limit):\n        ", call, "\n"].concat();
        with_method(&code).map(own)
    };
    for call in [
        "super().__init__(link=limit)",
        "super().prepare(1, link=limit)",
    ] {
        conflict(method(call));
        // Another name, or another call, is fine.
        clean(method(&call.replace("link=", "size=")));
    }
    clean(method("limit.restart(link=limit)"));
}

#[test]
fn a_public_old_name_conflicts() {
    let public = |text: String| text.replace("self._link", "self.wire");
    conflict(sides(BASE, &[RENAME], &[SIGNATURE, AFTER]).map(public));
}

#[test]
fn a_renamer_that_changes_something_else_conflicts() {
    conflict(sides(
        BASE,
        &[RENAME, ("self.link = link", "self.link = link.copy()")],
        &[SIGNATURE, AFTER],
    ));
}

#[test]
fn an_added_statement_that_is_no_plain_assignment_conflicts() {
    for added in [
        "        if limit:\n            self.limit = limit\n",
        "        # How often to poll.\n        self.limit = limit\n",
        "        self.limit = limit  # how often\n",
        "        self.limit: int = limit\n",
        "        self.limit = limit.of(self)\n",
        "        self.limit = super().limit()\n",
        "        self.limit = lambda: limit\n",
        "        self.limit = f\"{limit}\"\n",
        "        limit.start()\n",
        "        return\n",
    ] {
        conflict_added(added);
    }
    let awaits = |text: String| text.replace("def __init__", "async def start");
    clean(sides(BASE, &[RENAME], &[SIGNATURE, AFTER]).map(awaits));
    let after = [SET, "        self.limit = await limit.get()\n"].concat();
    conflict(sides(BASE, &[RENAME], &[SIGNATURE, (SET, &after)]).map(awaits));
}
