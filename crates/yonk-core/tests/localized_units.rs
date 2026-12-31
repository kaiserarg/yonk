//! A conflict localized to the units both sides changed (`merge/localized.rs`,
//! bead yonk-ndxor): the text of a unit whose line merge is clean must not
//! hold two insertions in a guessed order (`merge/slid_insert.rs`), two Go map
//! keys that are one key (`merge/go_map_keys.rs`), one literal key twice
//! (`merge/object_keys.rs`), nor a list item one side moved and the other
//! removed or moved elsewhere (`merge/list_append.rs`; bead yonk-pmbwb).

use std::path::Path;
use yonk_core::line::{ConflictStyle, MergeOptions as LineOptions};
use yonk_core::merge::{merge_files_report, FallbackReason, MergeStrategy};
use yonk_core::MergeOptions;

const STYLES: [ConflictStyle; 3] = [
    ConflictStyle::Merge,
    ConflictStyle::Diff3,
    ConflictStyle::Zdiff3,
];

/// The text inside the conflict blocks, and the text outside them.
fn split(text: &str) -> (String, String) {
    let (mut inside, mut outside) = (String::new(), String::new());
    let mut open = false;
    for row in text.split_inclusive('\n') {
        open |= row.starts_with("<<<<<<<");
        if open { &mut inside } else { &mut outside }.push_str(row);
        open &= !row.starts_with(">>>>>>>");
    }
    (inside, outside)
}

/// `merged` with ours (or theirs) taken in every conflict block.
fn take(merged: &str, ours: bool) -> String {
    let mut keep = [true; 2];
    let mut out = String::new();
    for line in merged.split_inclusive('\n') {
        if line.starts_with("<<<<<<<") {
            keep = [true, false];
        } else if line.starts_with("|||||||") {
            keep = [false; 2];
        } else if line.starts_with("=======") {
            keep = [false, true];
        } else if line.starts_with(">>>>>>>") {
            keep = [true; 2];
        } else if keep[usize::from(!ours)] {
            out.push_str(line);
        }
    }
    out
}

/// A file around one unit: base, and two sides whose other edits make the
/// merge localize its conflict.
struct Frame {
    path: &'static str,
    /// The file with `unit` in it, for base and the two sides.
    files: fn(&str) -> [String; 3],
    /// An edit only one side makes: outside the markers once localized.
    one_sided: &'static str,
}

const GO: Frame = Frame {
    path: "x.go",
    files: go_files,
    one_sided: "return 10\n",
};

fn go_files(unit: &str) -> [String; 3] {
    let base = format!(
        "package p\n\nfunc one() int {{\n\treturn 1\n}}\n\n{unit}\nfunc mid() {{\n}}\n\n\
         type T int\n\nfunc (t T) M() int {{\n\treturn 7\n}}\n\nfunc last() {{\n}}\n\n\
         func init() {{\n\tsetup(1)\n}}\n\nfunc init() {{\n\tsetup(2)\n}}\n"
    );
    let dropped = base
        .replace("return 1\n", "return 10\n")
        .replace("type T int", "var x = 1")
        .replace("func (t T) M()", "func M()");
    let edited = base.replace("type T int", "type T int64") + "\nfunc init() {\n\tsetup(3)\n}\n";
    [base, dropped, edited]
}

const TS: Frame = Frame {
    path: "f.spec.ts",
    files: ts_files,
    one_sided: "expect(send).toHaveBeenCalled()",
};

/// As `flattened` in the unit tests of `merge/localized.rs`.
fn ts_files(unit: &str) -> [String; 3] {
    const FIRST: &str = "\
describe('first', () => {
  it('sends', () => {
    expect(send.called).to.be.true;
  });
});

";
    const NESTED: &str = "\
describe('status', () => {
  describe('when not POST', () => {
    it('returns 200', () => {
      expect(status(GET)).to.be.eql(200);
    });
  });
});

";
    const FLAT: &str = "\
describe('status', () => {
  it('returns 201 for POST', () => {
    expect(status(POST)).to.be.eql(201);
  });

  methods
    .filter(method => method !== POST)
    .forEach(method => {
      it(`returns 200 for ${method}`, () => {
        expect(status(method)).to.be.eql(200);
      });
    });
});

";
    const LAST: &str = "\
describe('last', () => {
  it('ends', () => {
    expect(end.called).to.be.true;
  });
});
";
    let last = |event: &str| {
        let case =
            format!("  it('closes on {event} close', () => {{\n    {event}.emit('close');\n  }});\n");
        LAST.replace("  });\n});", &format!("  }});\n{case}}});"))
    };
    [
        format!("{unit}\n{FIRST}{NESTED}{LAST}"),
        format!("{unit}\n{FIRST}{NESTED}{}", last("request"))
            .replace("send.called).to.be.true", "send).toHaveBeenCalled()")
            .replace("to.be.eql(200)", "toEqual(200)"),
        format!("{unit}\n{FIRST}{FLAT}{}", last("socket")),
    ]
}

/// Merge `units` (base and two edits of it) in `frame`, in both side orders,
/// with either edit on either side, in every style. `added` is a line of
/// each edit. The two are in conflict, or both merged outside the markers.
fn check(frame: &Frame, units: [&str; 3], added: [&str; 2], conflicts: bool) {
    check_in(frame, units, added, conflicts, true);
}

/// `check`, for a unit whose clash may also make the whole file conflict
/// unless `localized`: `merge.rs` refuses any result, localized or not, when a
/// unit's line merge holds one constant key twice.
fn check_in(
    frame: &Frame,
    units: [&str; 3],
    added: [&str; 2],
    conflicts: bool,
    localized: bool,
) {
    let [unit, x, y] = units;
    let base = &(frame.files)(unit)[0];
    let mut failed = Vec::new();
    for (dropper, editor) in [(x, y), (y, x)] {
        let d = &(frame.files)(dropper)[1];
        let e = &(frame.files)(editor)[2];
        for (ours, theirs, our_unit, their_unit) in [(d, e, dropper, editor), (e, d, editor, dropper)]
        {
            for style in STYLES {
                let opts = MergeOptions {
                    line: LineOptions {
                        style,
                        ..LineOptions::default()
                    },
                    ..MergeOptions::default()
                };
                let r = merge_files_report(Path::new(frame.path), base, ours, theirs, &opts)
                    .unwrap();
                let text = r.outcome.text();
                assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::Ambiguous));
                assert!(r.outcome.conflicts() > 0, "{text}");
                let (_, outside) = split(text);
                assert!(
                    !localized || outside.contains(frame.one_sided),
                    "the fixture is not localized:\n{text}"
                );
                if conflicts {
                    assert!(take(text, true).contains(our_unit), "{text}");
                    assert!(take(text, false).contains(their_unit), "{text}");
                }
                if added.iter().any(|line| outside.contains(line) == conflicts) {
                    failed.push(text.to_owned());
                }
            }
        }
    }
    assert!(
        failed.is_empty(),
        "{} of 12 merges are wrong, the first:\n{}",
        failed.len(),
        failed[0]
    );
}

fn go_func(body: &str) -> String {
    format!("func f(x0, x2 int) {{\n{body}}}\n")
}

fn go_block(call: &str) -> String {
    format!("\tif x2 > 0 {{\n\t\t{call}(x2)\n\t}}\n")
}

#[test]
fn slid_insertions_in_a_go_unit_conflict() {
    let base = go_block("do_b3");
    let units = [
        go_func(&base),
        go_func(&(go_block("do_o1") + &base)),
        go_func(&format!("\tx0 = do_t1(x0)\n{base}")),
    ];
    let units = units.each_ref().map(String::as_str);
    check(&GO, units, ["do_o1", "do_t1"], true);
}

#[test]
fn slid_insertions_in_a_typescript_unit_conflict() {
    let func = |body: &str| format!("function f(x0, x2) {{\n{body}}}\n");
    let block = |call: &str| format!("  if (x2) {{\n    {call}(x2);\n  }}\n");
    let base = block("do_b3");
    let units = [
        func(&base),
        func(&(block("do_o1") + &base)),
        func(&format!("  x0 = do_t1(x0);\n{base}")),
    ];
    let units = units.each_ref().map(String::as_str);
    check(&TS, units, ["do_o1", "do_t1"], true);
}

/// Edits at two plainly different places of a unit still merge.
#[test]
fn insertions_apart_in_a_unit_merge() {
    let base = go_block("do_b3");
    let units = [
        go_func(&base),
        go_func(&(go_block("do_o1") + &base)),
        go_func(&format!("{base}\tx0 = do_t1(x0)\n")),
    ];
    let units = units.each_ref().map(String::as_str);
    check(&GO, units, ["do_o1", "do_t1"], false);
}

/// A map literal, and one side's new key near its start or its end.
fn go_maps() -> [String; 3] {
    let base = "var m = map[string]int{\n\tZ1: 1,\n\tZ2: 2,\n\tZ3: 3,\n\tZ4: 4,\n}\n";
    [
        base.to_owned(),
        base.replace("\tZ1: 1,\n", "\tZ1: 1,\n\tA: 5,\n"),
        base.replace("\tZ4: 4,\n", "\tZ4: 4,\n\tB: 6,\n"),
    ]
}

#[test]
fn clashing_go_map_keys_in_a_unit_conflict() {
    let units = go_maps().map(|m| format!("var A, B = \"x\", \"x\"\n\n{m}"));
    let units = units.each_ref().map(String::as_str);
    check(&GO, units, ["A: 5", "B: 6"], true);
}

#[test]
fn different_go_map_keys_in_a_unit_merge() {
    let units = go_maps().map(|m| format!("var A, B = \"x\", \"y\"\n\n{m}"));
    let units = units.each_ref().map(String::as_str);
    check(&GO, units, ["A: 5", "B: 6"], false);
}

/// A top-level TypeScript literal with one entry per line.
fn ts_literal([open, close]: [&str; 2], entries: &[&str]) -> String {
    let rows: String = entries.iter().map(|e| format!("  {e},\n")).collect();
    format!("export const X = {open}\n{rows}{close};\n")
}

const LIST: [&str; 2] = ["[", "]"];
const OBJECT: [&str; 2] = ["{", "}"];

/// One side removes an item, the other moves it: by lines it comes back.
#[test]
fn a_revived_list_item_in_a_unit_conflicts() {
    let units = [
        ts_literal(LIST, &["'item_gone'", "'item_b'", "'item_c'"]),
        ts_literal(LIST, &["'item_b'", "'item_c'"]),
        ts_literal(LIST, &["'item_b'", "'item_c'", "'item_gone'"]),
    ];
    let units = units.each_ref().map(String::as_str);
    check(&TS, units, ["item_gone"; 2], true);
}

/// The sides move one item to different places: by lines it is there twice.
#[test]
fn a_doubled_list_item_in_a_unit_conflicts() {
    let [a, b, c, d, e] = ["'item_a'", "'item_b'", "'item_c'", "'item_d'", "'item_e'"];
    let units = [
        ts_literal(LIST, &[a, b, c, d, e]),
        ts_literal(LIST, &[b, c, a, d, e]),
        ts_literal(LIST, &[b, c, d, e, a]),
    ];
    let units = units.each_ref().map(String::as_str);
    check(&TS, units, ["item_a"; 2], true);
}

/// The same in a list that only `array_fields` reads, in a function.
#[test]
fn a_revived_item_of_a_local_list_conflicts_in_its_unit() {
    let list = |items: &[&str]| {
        let rows: String = items.iter().map(|i| format!("\t\t{i},\n")).collect();
        go_func(&format!("\tuse([]string{{}})\n\tx := []string{{\n{rows}\t}}\n\tuse(x)\n"))
    };
    let units = [
        list(&["\"item_gone\"", "\"item_b\"", "\"item_c\""]),
        list(&["\"item_b\"", "\"item_c\""]),
        list(&["\"item_b\"", "\"item_c\"", "\"item_gone\""]),
    ];
    let units = units.each_ref().map(String::as_str);
    check(&GO, units, ["item_gone"; 2], true);
}

#[test]
fn list_items_added_apart_in_a_unit_merge() {
    let [a, b, c, d, e] = ["'item_a'", "'item_b'", "'item_c'", "'item_d'", "'item_e'"];
    let units = [
        ts_literal(LIST, &[a, b, c, d, e]),
        ts_literal(LIST, &[a, "'item_new1'", b, c, d, e]),
        ts_literal(LIST, &[a, b, c, d, e, "'item_new2'"]),
    ];
    let units = units.each_ref().map(String::as_str);
    check(&TS, units, ["item_new1", "item_new2"], false);
}

/// The object form of a revived list item.
#[test]
fn a_revived_object_key_in_a_unit_conflicts() {
    let units = [
        ts_literal(OBJECT, &["key_gone: 1", "key_b: 2", "key_c: 3"]),
        ts_literal(OBJECT, &["key_b: 2", "key_c: 3"]),
        ts_literal(OBJECT, &["key_b: 2", "key_c: 3", "key_gone: 1"]),
    ];
    let units = units.each_ref().map(String::as_str);
    check(&TS, units, ["key_gone"; 2], true);
}

/// `go_maps` with other keys, names or literals, for `A` and `B`.
fn go_keys([a, b]: [&str; 2]) -> [String; 3] {
    go_maps().map(|m| m.replace("A:", &format!("{a}:")).replace("B:", &format!("{b}:")))
}

#[test]
fn one_go_map_name_key_twice_in_a_unit_conflicts() {
    let units = go_keys(["A"; 2]);
    let units = units.each_ref().map(String::as_str);
    check(&GO, units, ["A: 5", "A: 6"], true);
}

#[test]
fn one_go_literal_key_twice_in_a_unit_conflicts() {
    let units = go_keys(["\"n\""; 2]);
    let units = units.each_ref().map(String::as_str);
    check_in(&GO, units, ["\"n\": 5", "\"n\": 6"], true, false);
}

#[test]
fn one_object_key_twice_in_a_unit_conflicts() {
    let [a, b, c, d, e] = ["key_a: 1", "key_b: 2", "key_c: 3", "key_d: 4", "key_e: 5"];
    let units = [
        ts_literal(OBJECT, &[a, b, c, d, e]),
        ts_literal(OBJECT, &[a, "key_new: 5", b, c, d, e]),
        ts_literal(OBJECT, &[a, b, c, d, e, "key_new: 6"]),
    ];
    let units = units.each_ref().map(String::as_str);
    check_in(&TS, units, ["key_new: 5", "key_new: 6"], true, false);
}

#[test]
fn different_go_literal_keys_in_a_unit_merge() {
    let units = go_keys(["\"p\"", "\"q\""]);
    let units = units.each_ref().map(String::as_str);
    check(&GO, units, ["\"p\": 5", "\"q\": 6"], false);
}
