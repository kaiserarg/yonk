//! Each side adds something with a name of its own at one place in a method
//! (bead yonk-cw5k9.36): two options of a call are both kept, and so are a
//! renamed listener method's call and the call of a new one beside it.
//! Everything in doubt stays a conflict.

use std::path::Path;
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

fn merge([b, o, t]: [&str; 3]) -> MergeOutcome {
    merge_files(Path::new("panel.ts"), b, o, t, &MergeOptions::default()).expect("merge")
}

fn assert_lines_conflict(why: &str, [b, o, t]: [&str; 3]) {
    assert!(
        !merge_lines(b, o, t, &Labels::default()).is_clean(),
        "{why}: the line merge is clean, so this case tests nothing"
    );
}

/// Merges clean both ways: `want[0]` with `x` as ours, `want[1]` with `y`.
fn clean(why: &str, [b, x, y]: [&str; 3], want: [&str; 2]) {
    assert_lines_conflict(why, [b, x, y]);
    for ([o, t], want) in [[x, y], [y, x]].into_iter().zip(want) {
        assert_eq!(merge([b, o, t]), MergeOutcome::Clean(want.to_owned()), "{why}");
    }
}

/// Stays a conflict both ways.
fn conflicts(why: &str, [b, x, y]: [&str; 3]) {
    assert_lines_conflict(why, [b, x, y]);
    for [o, t] in [[x, y], [y, x]] {
        let got = merge([b, o, t]);
        assert!(matches!(got, MergeOutcome::Conflict { .. }), "{why}: {got:?}");
    }
}

// ------------------------------------------------------------------ options

/// A method that opens a panel with `options`, each a line without its comma.
fn panel(options: &[&str]) -> String {
    let options: String = options.iter().map(|o| format!("      {o},\n")).collect();
    format!(
        "export class Panels {{\n  private current?: Panel;\n\n  open(): void {{\n    const at = this.place();\n    const panel = this.host.create({{\n{options}    }});\n    this.current = panel;\n  }}\n}}\n"
    )
}

/// `x` and `y` added between the options `above` and `below`.
fn options(above: &[&str], x: &str, y: &str, below: &[&str]) -> [String; 3] {
    [vec![], vec![x], vec![y]].map(|new| panel(&[above, &new, below].concat()))
}

fn strs(texts: &[String; 3]) -> [&str; 3] {
    texts.each_ref().map(String::as_str)
}

const ABOVE: &[&str] = &["at", "frame: false"];
const BELOW: &[&str] = &["color: '#000'"];

#[test]
fn keeps_two_different_options() {
    for (why, x, y) in [
        ("flags", "resizable: false", "dockable: true"),
        ("other literals", "title: 'Größe → ß'", "depth: 3"),
        ("null", "parent: null", "keepAlive: true"),
        ("two on one side", "resizable: false,\n      depth: 2", "dockable: true"),
        ("one word in common", "zoomLevel: 2", "zoomStep: 1"),
    ] {
        let texts = options(ABOVE, x, y, BELOW);
        let want = [[x, y], [y, x]].map(|new| panel(&[ABOVE, &new, BELOW].concat()));
        clean(why, strs(&texts), [&want[0], &want[1]]);

        let crlf = |s: &String| s.replace('\n', "\r\n");
        let (texts, want) = (texts.each_ref().map(crlf), want.each_ref().map(crlf));
        clean(&format!("{why}, CRLF"), strs(&texts), [&want[0], &want[1]]);

        let cut = |s: &String| s.trim_end().to_owned();
        let (texts, want) = (texts.each_ref().map(cut), want.each_ref().map(cut));
        clean(&format!("{why}, no final newline"), strs(&texts), [&want[0], &want[1]]);
    }
}

#[test]
fn another_method_may_have_the_same_options() {
    let (x, y) = ("resizable: false", "dockable: true");
    let other = "\nexport function openMenu(host: Host) {\n  return host.create({\n      resizable: false,\n      dockable: true,\n  });\n}\n";
    let file = |new: &[&str]| panel(&[ABOVE, new, BELOW].concat()) + other;
    let want = [file(&[x, y]), file(&[y, x])];
    clean("elsewhere in the file", [&file(&[]), &file(&[x]), &file(&[y])], [&want[0], &want[1]]);

    // Twice in the merged method, it isn't clear which call is meant.
    let twice = options(ABOVE, x, y, BELOW)
        .map(|s| s.replace("    this.current = panel;\n", "    this.host.create({\n      resizable: false,\n    });\n"));
    conflicts("twice in the method", strs(&twice));
}

#[test]
fn the_same_option_stays_a_conflict() {
    let same = options(ABOVE, "depth: 1", "depth: 2", BELOW);
    conflicts("different values", strs(&same));
    let more = options(ABOVE, "depth: 1", "dockable: true,\n      depth: 2", BELOW);
    conflicts("among others", strs(&more));

    // Theirs also has ours' key at the end of the object.
    let [b, x, y] = options(ABOVE, "depth: 1", "dockable: true", BELOW);
    let y = y.replace("'#000',\n", "'#000',\n      depth: 2,\n");
    conflicts("elsewhere in the object", [&b, &x, &y]);
}

#[test]
fn doubtful_objects_stay_conflicts() {
    let (x, y) = ("resizable: false", "dockable: true");
    for (why, entry) in [
        ("spread", "...this.defaults"),
        ("computed key", "[KEY]: true"),
        ("method", "close() {}"),
        ("getter", "get size() { return 1; }"),
        ("comment", "// Looks.\n      theme: 'dark'"),
        ("prototype", "__proto__: base"),
    ] {
        let before = options(&[entry, "frame: false"], x, y, BELOW);
        conflicts(&format!("{why} before"), strs(&before));
        let after = options(ABOVE, x, y, &["color: '#000'", entry]);
        conflicts(&format!("{why} after"), strs(&after));
        let between = options(ABOVE, &format!("{entry},\n      {x}"), y, BELOW);
        conflicts(&format!("{why} between"), strs(&between));
    }
    let twice = options(&["frame: false", "frame: true"], x, y, BELOW);
    conflicts("a key is there twice", strs(&twice));
}

#[test]
fn doubtful_values_stay_conflicts() {
    let y = "dockable: true";
    for (why, x) in [
        ("call", "size: this.measure()"),
        ("name", "size: at"),
        ("shorthand", "size"),
        ("template", "title: `a${at}`"),
        ("function", "onClose: () => {}"),
        ("object", "size: { w: 1 }"),
        ("string key", "'resizable': false"),
        ("comment", "resizable: false, // fixed"),
    ] {
        conflicts(why, strs(&options(ABOVE, x, y, BELOW)));
    }
}

#[test]
fn other_objects_and_calls_stay_conflicts() {
    let texts = options(ABOVE, "resizable: false", "dockable: true", BELOW);
    for (why, from, to) in [
        ("not an argument", "this.host.create({", "({"),
        ("nested", "this.host.create({", "this.host.create({ look: {"),
        ("constructor", "this.host.create({", "new Panel({"),
    ] {
        let texts = texts.each_ref().map(|s| {
            let s = s.replace(from, to);
            if why == "nested" { s.replace("    });\n", "    } });\n") } else { s }
        });
        conflicts(why, strs(&texts));
    }

    let [b, x, y] = &texts;
    let other = y.replace("host.create(", "host.attach(");
    conflicts("another function", [b, x, &other]);
    let moved = y.replace("create({", "create(at, {");
    conflicts("another argument", [b, x, &moved]);
}

#[test]
fn an_option_the_other_side_did_away_with_stays_a_conflict() {
    let texts = options(ABOVE, "resizable: false", "dockable: true", BELOW);
    let [b, x, y] = texts.map(|s| format!("{s}\nexport interface Look {{\n  resizable?: boolean;\n}}\n"));
    let y = y.replace("  resizable?: boolean;\n", "  fixed?: boolean;\n");
    conflicts("removed from the type", [&b, &x, &y]);
}

#[test]
fn opposite_options_stay_conflicts() {
    for (x, y) in [
        ("enableZoom: true", "zoomEnabled: false"),
        ("zoomDisabled: true", "zoomEnabled: true"),
        ("unresizable: true", "resizable: true"),
        ("notResizable: true", "resizable: true"),
        ("nonModal: true", "isModal: true"),
        ("showTitleBar: true", "titleBarHidden: true"),
        ("allowHTMLPaste: true", "preventHtmlPaste: true"),
        ("enabled: true", "disabled: true"),
        ("readOnly: true", "readonly: false"),
    ] {
        conflicts(&format!("{x}, {y}"), strs(&options(ABOVE, x, y, BELOW)));
    }
    // Also when one of the two is on a line that merges clean.
    let [b, x, y] = options(ABOVE, "enableZoom: true", "dockable: true", BELOW);
    let y = y.replace("'#000',\n", "'#000',\n      zoomDisabled: true,\n");
    conflicts("elsewhere in the object", [&b, &x, &y]);
}

/// Of two options that set one thing, the later one wins.
#[test]
fn options_that_override_each_other_stay_conflicts() {
    for (x, y) in [
        ("marginTop: 4", "margin: 0"),
        ("borderTop: 'none'", "border: '1px solid'"),
        ("fontSize: 12", "font: 'inherit'"),
        ("overflowX: 'auto'", "overflow: 'hidden'"),
        ("transitionDuration: '1s'", "transition: 'none'"),
        ("backgroundImage: 'none'", "background: 'red'"),
        // Under unlike names.
        ("top: 4", "inset: 0"),
        ("lineHeight: 2", "font: 'inherit'"),
        ("borderTop: 'none'", "borderColor: 'red'"),
        ("rowGap: 4", "gap: 0"),
        ("alignItems: 'center'", "placeItems: 'start'"),
        ("flexWrap: 'wrap'", "flexFlow: 'row'"),
        ("width: 4", "inlineSize: 5"),
        ("opacity: 1", "all: 'unset'"),
        ("WebkitMaskSize: 'cover'", "mask: 'none'"),
        ("mt: 4", "m: 0"),
        ("paddingLeft: 4", "px: 0"),
        ("innerHTML: 'a'", "textContent: 'b'"),
        ("value: 50", "max: 10"),
        // Not only in styles.
        ("retry: false", "retryDelay: 3"),
    ] {
        conflicts(&format!("{x}, {y}"), strs(&options(ABOVE, x, y, BELOW)));
    }
    // Among others, and on a line that merges clean.
    let more = options(ABOVE, "depth: 1,\n      marginTop: 4", "dockable: true,\n      margin: 0", BELOW);
    conflicts("among others", strs(&more));
    for (x, late) in [("marginTop: 4", "margin: 0"), ("inset: 0", "top: 4")] {
        let [b, x, y] = options(ABOVE, x, "dockable: true", BELOW);
        let y = y.replace("'#000',\n", &format!("'#000',\n      {late},\n"));
        conflicts("elsewhere in the object", [&b, &x, &y]);
    }
}

/// Any two options, given to a call that may go through them in order.
#[test]
fn calls_that_read_options_in_order_stay_conflicts() {
    let texts = options(ABOVE, "resizable: false", "dockable: true", BELOW);
    for callee in [
        "Object.assign(this.box, {",
        "Object.entries({",
        "css({",
        "styled.div({",
        "styled(Box)({",
        "$(this.box).attr({",
        "this.box.setAttributes({",
        "document.createElement('div', {",
        "JSON.stringify({",
        "this.items.find().sort({",
        "this.items.createIndex({",
        "cn({",
        "cx({",
        "clsx({",
        "classNames({",
        "classnames({",
        "cva({",
        "tv({",
        "twMerge({",
        "styles.cx({",
    ] {
        let texts = texts.each_ref().map(|s| {
            assert!(s.contains("this.host.create({"));
            s.replace("this.host.create({", callee)
        });
        conflicts(callee, strs(&texts));
    }
}

/// `twMerge`, which `cn` is often built on, keeps the last of two classes that
/// set one property, here `display`.
#[test]
fn class_lists_stay_a_conflict() {
    let file = |new: &str| {
        format!("export function boxClass(open: boolean) {{\n  return cn({{\n    box: true,\n{new}    wide: false,\n  }});\n}}\n")
    };
    let texts = ["", "    hidden: true,\n", "    flex: true,\n"].map(file);
    conflicts("hidden and flex", strs(&texts));
}

/// The same in a component's file and in a plain function.
#[test]
fn styles_in_a_component_stay_a_conflict() {
    let file = |new: &str| {
        format!("export function Card() {{\n  const look = css({{\n    color: 'red',\n{new}    zIndex: 3,\n  }});\n  return <div className={{look}} />;\n}}\n")
    };
    for (x, y) in [("marginTop: 4", "margin: 0"), ("top: 4", "inset: 0")] {
        let [b, x, y] = [String::new(), format!("    {x},\n"), format!("    {y},\n")].map(|n| file(&n));
        for [o, t] in [[&x, &y], [&y, &x]] {
            let got = merge_files(Path::new("card.tsx"), &b, o, t, &MergeOptions::default());
            assert!(matches!(got, Ok(MergeOutcome::Conflict { .. })), "{got:?}");
        }
    }
}

// ---------------------------------------------------------------- listeners

const OPEN: &str = "    this._register(this.tree.onDidOpen(e => {\n      this.last = e.item;\n    }));\n";
const FOCUS: &str =
    "    // Größe → ß\n    this._register(this.tree.onDidFocus(e => this.select(e.item)));\n";
const STATE: &str = "    this.box.addEventListener('change', () => {\n      this.toggle();\n    });\n";

fn method(name: &str, body: &str) -> String {
    format!("  {name}() {{\n{body}  }}\n\n")
}

/// A class whose constructor makes the `calls` and that has the `methods`.
fn view(calls: &[&str], methods: &[String]) -> String {
    let calls: String = calls.iter().map(|c| format!("    this.{c}();\n")).collect();
    let methods = methods.concat();
    format!(
        "export class View extends Disposable {{\n  constructor(private readonly tree: Tree) {{\n    super();\n    this.count = 0;\n{calls}  }}\n\n  get size() {{\n    return this.count;\n  }}\n\n{methods}  select(item: Item) {{\n    this.tree.select(item);\n  }}\n}}\n"
    )
}

/// Base, the side that renamed `watchOpen` to `watchState`, and the one that
/// added `watchFocus`, with these bodies.
fn listeners(renamed: &str, added: &str) -> [String; 3] {
    let old = method("watchOpen", OPEN);
    [
        view(&["watchOpen"], std::slice::from_ref(&old)),
        view(&["watchState"], &[method("watchState", renamed)]),
        view(&["watchOpen", "watchFocus"], &[old, method("watchFocus", added)]),
    ]
}

/// [`listeners`] that merge.
fn good() -> [String; 3] {
    listeners(&[OPEN, STATE].concat(), FOCUS)
}

#[test]
fn keeps_a_renamed_listener_beside_a_new_one() {
    let texts = good();
    let methods = [
        method("watchState", &[OPEN, STATE].concat()),
        method("watchFocus", FOCUS),
    ];
    let want = view(&["watchState", "watchFocus"], &methods);
    clean("after", strs(&texts), [&want, &want]);

    let crlf = |s: &String| s.replace('\n', "\r\n");
    clean("CRLF", strs(&texts.each_ref().map(crlf)), [&crlf(&want); 2].map(|s| s.as_str()));

    let [b, x, _] = &texts;
    let y = view(
        &["watchFocus", "watchOpen"],
        &[method("watchOpen", OPEN), method("watchFocus", FOCUS)],
    );
    let want = view(&["watchFocus", "watchState"], &methods);
    clean("before", [b, x, &y], [&want, &want]);
}

#[test]
fn names_that_meet_stay_conflicts() {
    let [b, x, y] = &good();
    conflicts("the same new name", [b, x, &y.replace("watchFocus", "watchState")]);
    let renamed = b.replace("watchOpen", "watchItems");
    conflicts("both renamed", [b, x, &renamed]);
    let renamed = y.replace("watchOpen", "watchItems");
    conflicts("both renamed, one added", [b, x, &renamed]);

    let tail = "  select(item: Item) {\n";
    let with = |s: &str, line: &str| s.replace(tail, &format!("{tail}{line}"));
    let still = x.replace(tail, &format!("{}{tail}", method("watchOpen", OPEN)));
    conflicts("old one still defined", [b, &still, y]);
    conflicts("old one in a string", [b, &with(x, "    log('watchOpen');\n"), y]);
    conflicts("old one in a comment", [b, &with(x, "    // See watchOpen.\n"), y]);
    conflicts("old one in a new place", [b, x, &with(y, "    this.watchOpen();\n")]);
    conflicts("the new name is taken", [b, x, &with(y, "    log('watchState');\n")]);
    conflicts("the added name is taken", [b, &with(x, "    this.watchFocus();\n"), y]);
}

#[test]
fn a_member_the_other_side_renamed_stays_a_conflict() {
    let [b, x, y] = &good();
    // The new listener calls `this.select`.
    conflicts("used by the new method", [b, &x.replace("select(item: Item)", "pick(item: Item)").replace("tree.select(", "tree.show("), y]);
}

#[test]
fn listeners_of_one_event_stay_a_conflict() {
    let again = "    this._register(this.tree.onDidOpen(e => this.select(e.item)));\n";
    conflicts("same event", strs(&listeners(OPEN, again)));
    let field = again.replace("this.tree", "this._tree");
    conflicts("by the field's name", strs(&listeners(OPEN, &field)));
    let state = "    this.box.addEventListener('change', () => this.select(1));\n";
    conflicts("same DOM event", strs(&listeners(&[OPEN, STATE].concat(), state)));
}

#[test]
fn methods_that_do_more_stay_conflicts() {
    let [assign, lone] = ["    this.count = 1;\n", "    this.refresh();\n"];
    for (why, renamed, added) in [
        ("renamed one writes", [OPEN, assign].concat(), FOCUS.to_owned()),
        ("added one writes", OPEN.to_owned(), [FOCUS, assign].concat()),
        ("renamed one calls", [OPEN, lone].concat(), FOCUS.to_owned()),
        ("added one calls", OPEN.to_owned(), [FOCUS, lone].concat()),
        ("a call in the object", OPEN.to_owned(), FOCUS.replace("this.tree.", "this.find().")),
        ("not a function", OPEN.to_owned(), "    this.tree.onDidFocus(this.pick());\n".into()),
        ("not an event", OPEN.to_owned(), "    this.tree.once(() => this.size);\n".into()),
        ("empty body", OPEN.to_owned(), String::new()),
        ("not a rename", STATE.to_owned(), FOCUS.to_owned()),
    ] {
        conflicts(why, strs(&listeners(&renamed, &added)));
    }
}

#[test]
fn other_methods_and_calls_stay_conflicts() {
    let [b, x, y] = &good();
    for (why, from, to) in [
        ("async", "  watchFocus() {", "  async watchFocus() {"),
        ("static", "  watchFocus() {", "  static watchFocus() {"),
        ("parameter", "  watchFocus() {", "  watchFocus(now = true) {"),
        ("decorator", "  watchFocus() {", "  @once\n  watchFocus() {"),
        ("argument", "this.watchFocus();", "this.watchFocus(true);"),
        ("result", "this.watchFocus();", "this.off = this.watchFocus();"),
        ("two calls", "this.watchFocus();", "this.watchFocus();\n    this.watchFocus();"),
        ("not defined", "  watchFocus() {", "  watchHover() {"),
    ] {
        assert!(y.contains(from), "{why}");
        conflicts(why, [b, x, &y.replace(from, to)]);
    }
    let all = |f: &dyn Fn(&str) -> String| [b, x, y].map(|s| f(s));
    let nested = all(&|s| {
        s.replace("    this.count = 0;\n", "    this.count = 0;\n    if (tree) {\n")
            .replace("  }\n\n  get size", "    }\n  }\n\n  get size")
    });
    conflicts("in a block", strs(&nested));

    // Other methods: a deletion and a new statement, whose order is a guess.
    let lock = "  lock() {\n    this.count += 1;\n  }\n\n  unlock() {\n    this.count -= 1;\n  }\n\n";
    let call = |calls: &[&str]| view(calls, &[lock.to_owned(), method("watchFocus", FOCUS)]);
    let texts = [call(&["lock"]), call(&["unlock"]), call(&["lock", "watchFocus"])];
    conflicts("different calls", strs(&texts));
}

#[test]
fn odd_code_never_panics() {
    let [b, x, y] = &good();
    let [p, q, r] = &options(ABOVE, "resizable: false", "dockable: true", BELOW);
    for [b, x, y] in [[b, x, y], [p, q, r]] {
        for cut in (0..b.len()).step_by(23) {
            // Unclosed code, mostly.
            let [b, x, y] = [b, x, y].map(|s| {
                let end = (cut..=s.len()).find(|&i| s.is_char_boundary(i)).unwrap_or(0);
                &s[..end]
            });
            merge([b, x, y]);
            merge([b, y, x]);
        }
    }
    let empty = [
        view(&["watchOpen"], &[]),
        view(&["watchState"], &[]),
        view(&["watchOpen", "watchFocus"], &[]),
    ];
    conflicts("no methods", strs(&empty));
    conflicts("empty bodies", strs(&listeners("", "")));
    let bare = [panel(&[]), panel(&["a: 1"]), panel(&["b: 2"])];
    merge(strs(&bare));
}
