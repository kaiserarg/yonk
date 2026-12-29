//! A Python read of a key that the other side removed from a dict literal inside
//! a module-level dict, `CFG["d"]["x"]` (bead yonk-1lp83.374). Git merges these
//! clean. The helpers are those of `check_dict_keys_python.rs`.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};

/// One file: its path, and its text in base, on the side that removes the key,
/// and on the side that adds the read.
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

const CFG: &str = r#"CFG = {
    "d": {
        "y": 1,
        "x": 2,
    },
    "e": {"n": 3},
}
"#;
const REMOVED: &str = r#"CFG = {
    "d": {
        "y": 1,
    },
    "e": {"n": 3},
}
"#;
const READ: &str = "from a import CFG\n\nX = CFG[\"d\"][\"x\"]\n";
const HOME: File = ("a.py", CFG, REMOVED, CFG);

/// A file that only the reading side has.
fn new<'a>(path: &'a str, text: &'a str) -> File<'a> {
    (path, "", "", text)
}

/// A file neither side changes.
fn same<'a>(path: &'a str, text: &'a str) -> File<'a> {
    (path, text, text, text)
}

/// Every finding but `BothEdited`, a review note that fails nothing, for files
/// each given as base, ours, theirs and merged.
fn check_texts(files: &[(&str, [&str; 4])]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|&(path, [base, ours, theirs, merged])| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    let mut found = check_merge(&versions);
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

/// The findings on the merge in both side orders, each with the removing side.
fn findings(name: &str, files: &[File]) -> Vec<(MergeSide, Vec<Finding>)> {
    [MergeSide::Ours, MergeSide::Theirs]
        .into_iter()
        .map(|remover| {
            let sides: Vec<_> = files
                .iter()
                .map(|&(path, base, removed, read)| {
                    let (ours, theirs) = match remover {
                        MergeSide::Ours => (removed, read),
                        MergeSide::Theirs => (read, removed),
                    };
                    let merged = merge_lines(base, ours, theirs, &Labels::default());
                    assert!(merged.is_clean(), "{name}: {path}\n{}", merged.text);
                    (path, [base, ours, theirs], merged.text)
                })
                .collect();
            let texts: Vec<(&str, [&str; 4])> = sides
                .iter()
                .map(|(path, [base, ours, theirs], merged)| {
                    (*path, [*base, *ours, *theirs, merged.as_str()])
                })
                .collect();
            (remover, check_texts(&texts))
        })
        .collect()
}

/// One finding, in the file `path`, on `key` of the dict spelled `dict`.
fn assert_finds_key(name: &str, files: &[File], path: &str, dict: &str, key: &str) {
    for (remover, found) in findings(name, files) {
        let (x, y) = match remover {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: key.to_string(),
            side: Some(remover),
            message: format!(
                "{x} removed `\"{key}\"` from `{dict}`, but {y} added `{dict}[\"{key}\"]`."
            ),
        };
        assert_eq!(found, [want], "{name}, removed by {remover:?}");
    }
}

/// One finding on `CFG["d"]["x"]`, in the file `path`.
fn assert_finds(name: &str, files: &[File], path: &str) {
    assert_finds_key(name, files, path, "CFG[\"d\"]", "x");
}

fn assert_silent(name: &str, files: &[File]) {
    for (remover, found) in findings(name, files) {
        assert_eq!(found, [], "{name}, removed by {remover:?}");
    }
}

/// Run `assert` on the merge with `code` after the dict in the home, in a third
/// file that imports the dict, and after the import in the reader.
fn with_code_anywhere(code: &str, assert: impl Fn(&str, &[File])) {
    let [base, removed] = [CFG, REMOVED].map(|t| format!("{t}\n{code}"));
    let home = ("a.py", base.as_str(), removed.as_str(), base.as_str());
    assert(&format!("home: {code}"), &[home, new("u.py", READ)]);
    let third = format!("from a import CFG\n\n{code}");
    assert(
        &format!("third file: {code}"),
        &[HOME, new("u.py", READ), same("c.py", &third)],
    );
    let reader = format!("from a import CFG\n\n{code}\nX = CFG[\"d\"][\"x\"]\n");
    assert(&format!("reader: {code}"), &[HOME, new("u.py", &reader)]);
}

/// The home and the reader when the dict is `base` and one side makes it
/// `removed`.
fn dicts<'a>(base: &'a str, removed: &'a str) -> [File<'a>; 2] {
    [("a.py", base, removed, base), new("u.py", READ)]
}

// Any kind of finding but `BothEdited` makes `yonk check` exit 2, and
// `assert_finds` wants a `BrokenReference`.
#[test]
fn reports_the_beads_case() {
    let base = "CFG = {\"d\": {\"x\": 1}}\n";
    let read = "from a import CFG\n\n\ndef f():\n    return CFG[\"d\"][\"x\"]\n";
    let reader = ("u.py", "Z = 0\n", "Z = 0\n", read);
    for removed in ["CFG = {\"d\": {\"y\": 1}}\n", "CFG = {\"d\": {}}\n"] {
        let home = ("a.py", base, removed, base);
        assert_finds(removed, &[home, reader], "u.py");
    }
}

#[test]
fn reports_other_forms_of_the_dict() {
    assert_finds("many lines", &dicts(CFG, REMOVED), "u.py");
    for (from, to) in [("CFG =", "CFG: dict ="), ("\"", "'"), ("\"e\"", "1")] {
        let [base, removed] = [CFG, REMOVED].map(|t| t.replace(from, to));
        assert_finds(to, &dicts(&base, &removed), "u.py");
    }
    // Only the inner dict that is read has to be readable.
    for other in ["{**z}", "{k: 1}", "z", "f()"] {
        let [base, removed] = [CFG, REMOVED].map(|t| t.replace("{\"n\": 3}", other));
        assert_finds(other, &dicts(&base, &removed), "u.py");
    }
}

#[test]
fn reports_other_forms_of_the_read() {
    for text in [
        "from a import CFG\n\nX = CFG['d']['x']\n",
        "from a import CFG\n\nX = f\"{CFG['d']['x']}\"\n",
        "from a import CFG\n\nX = g(CFG[\"d\"][\"x\"] + 1)\n",
        "import a\n\nX = a.CFG[\"d\"][\"x\"]\n",
        "import a as m\n\nX = m.CFG[\"d\"][\"x\"]\n",
    ] {
        assert_finds(text, &[HOME, new("u.py", text)], "u.py");
    }
}

#[test]
fn reports_a_read_in_the_home() {
    let pad = "\nA = 1\nB = 2\nC = 3\n\n";
    let [base, removed] = [CFG, REMOVED].map(|t| format!("{t}{pad}"));
    let read = format!("{base}X = CFG[\"d\"][\"x\"]\n");
    assert_finds("home", &[("a.py", &base, &removed, &read)], "a.py");
}

#[test]
fn reports_beside_code_that_only_reads_the_dict() {
    for code in [
        "Y = CFG[\"d\"][\"y\"]\n",
        "Y = CFG[\"d\"].get(\"y\")\n",
        "Y = CFG[\"e\"]\n",
        "Y = CFG.get(\"e\")\n",
        "Y = len(CFG[\"d\"])\n",
        "Y = len(CFG)\n",
        "for k in CFG[\"d\"]:\n    print(k)\n",
        "for k, v in CFG[\"d\"].items():\n    print(k, v)\n",
        "for k in CFG:\n    print(k)\n",
        "for k in CFG.keys():\n    print(k)\n",
    ] {
        with_code_anywhere(code, |name, files| assert_finds(name, files, "u.py"));
    }
}

#[test]
fn reports_one_finding_for_one_read() {
    let base = "CFG = {\"d\": {\"x\": 1}, \"e\": {\"x\": 2}}\n";
    let removed = "CFG = {\"d\": {}, \"e\": {}}\n";
    assert_finds("lost from two dicts", &dicts(base, removed), "u.py");

    let base = "CFG = {\"x\": 0, \"d\": {\"x\": 1}}\n";
    let removed = "CFG = {\"d\": {}}\n";
    assert_finds("lost from both levels", &dicts(base, removed), "u.py");

    let removed = "CFG = {\n    \"e\": {\"n\": 3},\n}\n";
    let files = dicts(CFG, removed);
    assert_finds_key("the inner dict removed", &files, "u.py", "CFG", "d");
}

#[test]
fn silent_when_the_inner_dict_is_handed_out_or_written() {
    for code in [
        "d = CFG[\"d\"]\n",
        "f(CFG[\"d\"])\n",
        "def f():\n    return CFG[\"d\"]\n",
        "Y = CFG[k]\n",
        "Y = CFG[\"\\x64\"]\n",
        "Y = CFG.get(\"d\")\n",
        "Y = CFG.get(k)\n",
        "for v in CFG.values():\n    print(v)\n",
        "for k, v in CFG.items():\n    print(k, v)\n",
        "Y = CFG\n",
        "CFG[\"d\"][\"x\"] = 1\n",
        "CFG[\"d\"][\"n\"] += 1\n",
        "del CFG[\"d\"][\"n\"]\n",
        "CFG[\"d\"].update(z)\n",
        "CFG[\"d\"].setdefault(\"x\", 1)\n",
        "CFG[\"d\"] |= z\n",
        "CFG[\"d\"] = {}\n",
        "del CFG[\"d\"]\n",
        "CFG.update(z)\n",
    ] {
        with_code_anywhere(code, assert_silent);
    }
}

#[test]
fn silent_on_a_read_that_expects_no_key() {
    for code in [
        "Y = CFG[\"d\"].get(\"x\")\n",
        "Y = CFG[\"d\"].get(k)\n",
        "Y = \"x\" in CFG[\"d\"]\n",
        "Y = \"d\" in CFG\n",
    ] {
        with_code_anywhere(code, assert_silent);
    }
    for text in [
        "from a import CFG\n\nX = CFG[\"d\"].get(\"x\")\n",
        "from a import CFG\n\nX = CFG[\"d\"].get(\"x\", 1)\n",
        "from a import CFG\n\ntry:\n    X = CFG[\"d\"][\"x\"]\nexcept KeyError:\n    X = 1\n",
    ] {
        assert_silent(text, &[HOME, new("u.py", text)]);
    }
}

#[test]
fn silent_when_a_dict_can_not_be_read() {
    let y = "\"y\": 1,";
    let e = "\"e\": {\"n\": 3},";
    for (from, to) in [
        (y, "**z,"),
        (y, "k: 1,"),
        (y, "\"a\" + b: 1,"),
        (y, "\"\\x78\": 1,"),
        (y, "b\"y\": 1,"),
        (e, "**z,"),
        (e, "k: 1,"),
        (e, "\"d\": {\"n\": 3},"),
    ] {
        let [base, removed] = [CFG, REMOVED].map(|t| t.replace(from, to));
        assert_ne!(base, CFG, "{to}");
        assert_silent(to, &dicts(&base, &removed));
    }
    let base = "CFG = {\"d\": {\"x\": 1}}\n";
    for value in ["z", "f()", "dict(y=1)", "{**z}", "{k: 1 for k in z}"] {
        let removed = format!("CFG = {{\"d\": {value}}}\n");
        assert_silent(&removed, &dicts(base, &removed));
    }
    for (base, removed) in [
        ("CFG = {\"d\": f({\"x\": 1})}\n", "CFG = {\"d\": f({})}\n"),
        ("CFG = {\"d\": [{\"x\": 1}]}\n", "CFG = {\"d\": [{}]}\n"),
    ] {
        assert_silent(base, &dicts(base, removed));
    }
}

#[test]
fn silent_when_the_merge_did_not_break_it() {
    let one_side = [HOME, ("u.py", "", READ, "")];
    assert_silent("the removal and the read on one side", &one_side);

    let both = [HOME, ("u.py", "", READ, READ)];
    assert_silent("both sides added the read", &both);

    let more = format!("{READ}Y = 1\n");
    let had = [HOME, ("u.py", READ, READ, more.as_str())];
    assert_silent("a read in base", &had);

    let broken = [same("a.py", REMOVED), new("u.py", READ)];
    assert_silent("no key in base", &broken);

    let elsewhere = [HOME, new("u.py", READ), ("c.py", "", READ, "")];
    assert_silent("the removing side reads it in another file", &elsewhere);
}

#[test]
fn silent_when_the_key_is_still_there() {
    for (what, from, to) in [
        ("moved", "\"y\": 1,\n        \"x\": 2,", "\"x\": 2,\n        \"y\": 1,"),
        ("requoted", "\"x\"", "'x'"),
        ("a new value", "\"x\": 2", "\"x\": 3"),
    ] {
        let changed = CFG.replace(from, to);
        assert_ne!(changed, CFG, "{what}");
        assert_silent(what, &dicts(CFG, &changed));
    }
}

/// Not reported yet, see the module's limits.
#[test]
fn silent_on_what_is_not_followed() {
    let base = "CFG = {\"d\": {\"x\": 1}, \"e\": {\"x\": 2}}\n";
    let removed = "CFG = {\"d\": {}, \"e\": {\"x\": 2}}\n";
    assert_silent("still a key of another dict", &dicts(base, removed));

    let base = "CFG = {\"d\": {\"b\": {\"x\": 1}}}\n";
    let removed = "CFG = {\"d\": {\"b\": {}}}\n";
    let read = "from a import CFG\n\nX = CFG[\"d\"][\"b\"][\"x\"]\n";
    let files = [("a.py", base, removed, base), new("u.py", read)];
    assert_silent("a dict two levels down", &files);
}
