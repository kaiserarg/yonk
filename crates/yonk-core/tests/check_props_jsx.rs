//! A JSX element one side adds without a prop the other side made required,
//! or with one it removed (bead yonk-fm93b). Every case runs in both side
//! orders.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, base, the version of the side that changes the props
/// (`x`) and the version of the side that adds an element (`y`).
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

const BUTTON: &str = "type Props = { label: string };

export function Button({ label }: Props) {
  return <b>{label}</b>;
}
";
const SIZED: &str = "type Props = { label: string; size: number };

export function Button({ label, size }: Props) {
  return <b>{label}</b>;
}
";
const KIND: &str = "type Props = { label: string; kind: string };

export function Button({ label, kind }: Props) {
  return <b>{label}</b>;
}
";
const VARIANT: &str = "type Props = { label: string; variant: string };

export function Button({ label, variant }: Props) {
  return <b>{label}</b>;
}
";
const USE: &str = "import { Button } from \"./Button\";

export const B = () => <Button label=\"x\" />;
";
const USE_KIND: &str = "import { Button } from \"./Button\";

export const B = () => <Button label=\"x\" kind=\"y\" />;
";

const NEEDS_SIZE: &str =
    "X made `size` a required prop of `Button`, but Y added `<Button>` without it";
const LOST_KIND: &str = "X removed the prop `kind` of `Button`, but Y added `<Button>` with it";

/// The findings of this check, with `x` as ours and then as theirs.
fn both_orders(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let texts: Vec<[String; 4]> = files
            .iter()
            .map(|&(path, base, x, y)| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (x, y),
                    MergeSide::Theirs => (y, x),
                };
                let merged = merge_lines(base, ours, theirs, &Labels::default());
                assert!(merged.is_clean(), "{name}: {}", merged.text);
                let all = [base.into(), ours.into(), theirs.into(), merged.text];
                for text in &all {
                    let parsed = parse_entities(Language::Tsx, text);
                    assert!(parsed.is_ok(), "{name} {path}: {parsed:?}\n{text}");
                }
                all
            })
            .collect();
        let paths: Vec<&str> = files.iter().map(|f| f.0).collect();
        (side, run(&paths, &texts))
    })
}

fn run(paths: &[&str], texts: &[[String; 4]]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = paths
        .iter()
        .zip(texts)
        .map(|(path, [base, ours, theirs, merged])| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    let mut found = check_merge(&versions);
    // The advice to review an entity both sides edited is not a break.
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

/// Exactly one finding, on `path`, with `message` (X and Y are the sides).
fn assert_reported(name: &str, files: &[File], path: &str, message: &str) {
    for (side, found) in both_orders(name, files) {
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = message.replacen('X', x, 1).replacen('Y', y, 1);
        assert_eq!(found.len(), 1, "{name}: {found:?}");
        let f = &found[0];
        assert_eq!(f.message, want, "{name}");
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::MissingField, "{name}");
        assert_eq!(f.side, Some(side), "{name}");
        assert_eq!(f.path.as_deref(), Some(path), "{name}");
        assert_eq!(f.symbol, "Button", "{name}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for (_, found) in both_orders(name, files) {
        let found: Vec<_> = found
            .iter()
            .filter(|f| f.kind == FindingKind::MissingField)
            .collect();
        assert!(found.is_empty(), "{name}: {found:?}");
    }
}

/// `Button.tsx` changed by x, and `b.tsx` added by y.
fn added<'a>(base: &'a str, x: &'a str, element: &'a str) -> [File<'a>; 2] {
    [("Button.tsx", base, x, base), ("b.tsx", "", "", element)]
}

#[test]
fn the_beads_cases_are_reported_once() {
    assert_reported("required", &added(BUTTON, SIZED, USE), "b.tsx", NEEDS_SIZE);
    assert_reported(
        "renamed",
        &added(KIND, VARIANT, USE_KIND),
        "b.tsx",
        "X made `variant` a required prop of `Button` and removed `kind`, \
         but Y added `<Button>` without `variant` and with `kind`",
    );
}

#[test]
fn a_removed_prop_is_reported() {
    let files = added(KIND, BUTTON, USE_KIND);
    assert_reported("removed", &files, "b.tsx", LOST_KIND);
}

#[test]
fn several_props_are_listed() {
    let x = BUTTON.replace("label: string", "label: string; a: string; b: string; c: string");
    assert_reported(
        "three",
        &added(BUTTON, &x, USE),
        "b.tsx",
        "X made `a`, `b` and `c` required props of `Button`, but Y added `<Button>` without them",
    );
}

#[test]
fn component_forms() {
    let forms = [
        (
            "interface",
            "interface Props { label: string }\nexport function Button(props: Props) { return <b>{props.label}</b>; }\n",
        ),
        (
            "exported interface",
            "export interface Props { label: string }\nexport function Button(props: Props) { return <b>{props.label}</b>; }\n",
        ),
        (
            "inline type",
            "export function Button({ label }: { label: string }) {\n  return <b>{label}</b>;\n}\n",
        ),
        (
            "inline type of a named parameter",
            "export function Button(props: { label: string }) {\n  return <b>{props.label}</b>;\n}\n",
        ),
        (
            "arrow",
            "type Props = { label: string };\nexport const Button = ({ label }: Props) => <b>{label}</b>;\n",
        ),
        (
            "arrow with an inline type",
            "export const Button = ({ label }: { label: string }) => <b>{label}</b>;\n",
        ),
        (
            "function expression",
            "type Props = { label: string };\nexport const Button = function ({ label }: Props) { return <b>{label}</b>; };\n",
        ),
        (
            "export clause",
            "type Props = { label: string };\nfunction Button({ label }: Props) { return <b>{label}</b>; }\nexport { Button };\n",
        ),
        (
            "optional before",
            "type Props = { label: string; size?: number };\nexport function Button(p: Props) { return <b>{p.label}</b>; }\n",
        ),
    ];
    for (name, base) in forms {
        let x = if base.contains("size?") {
            base.replace("size?", "size")
        } else {
            base.replace("label: string", "label: string; size: number")
        };
        assert_reported(name, &added(base, &x, USE), "b.tsx", NEEDS_SIZE);
    }
}

#[test]
fn element_forms() {
    for (name, y) in [
        (
            "alias",
            "import { Button as B } from './Button';\nexport const C = () => <B label=\"x\" />;\n",
        ),
        (
            "body",
            "import { Button } from './Button';\nexport const C = () => <Button label=\"x\">text</Button>;\n",
        ),
        (
            "extension",
            "import { Button } from './Button.tsx';\nexport const C = () => <Button label=\"x\" />;\n",
        ),
        (
            "comment between the attributes",
            "import { Button } from './Button';\nexport const C = () => <Button label=\"x\" /* no size */ />;\n",
        ),
        (
            "one of two elements",
            "import { Button } from './Button';\nexport const C = () => <p><Button label=\"x\" size={1} /><Button label=\"y\" /></p>;\n",
        ),
        (
            "also handed on",
            "import { Button } from './Button';\nexport const all = [Button];\nexport const C = () => <Button label=\"x\" />;\n",
        ),
    ] {
        assert_reported(name, &added(BUTTON, SIZED, y), "b.tsx", NEEDS_SIZE);
    }
}

#[test]
fn an_element_in_the_declaring_file_is_reported() {
    let tail = "\nexport const one = 1;\n\nexport const two = 2;\n";
    let base = format!("{BUTTON}{tail}");
    let x = format!("{SIZED}{tail}");
    let y = format!("{base}\nexport const B = () => <Button label=\"x\" />;\n");
    let files = [("Button.tsx", &*base, &*x, &*y)];
    assert_reported("home", &files, "Button.tsx", NEEDS_SIZE);
}

#[test]
fn an_element_that_loses_its_spread_is_reported() {
    let base = USE.replace("label=\"x\"", "{...all}");
    let files = [
        ("Button.tsx", BUTTON, SIZED, BUTTON),
        ("b.tsx", &*base, &*base, USE),
    ];
    assert_reported("spread removed", &files, "b.tsx", NEEDS_SIZE);
}

/// An element that can't be judged, or that fits.
#[test]
fn silent_elements() {
    for (name, y) in [
        (
            "spread",
            "import { Button } from './Button';\nexport const C = (rest: any) => <Button label=\"x\" {...rest} />;\n",
        ),
        (
            "passes the new prop",
            "import { Button } from './Button';\nexport const C = () => <Button label=\"x\" size={1} />;\n",
        ),
        (
            "type arguments",
            "import { Button } from './Button';\nexport const C = () => <Button<string> label=\"x\" />;\n",
        ),
        (
            "shadowed by a parameter",
            "import { Button } from './Button';\nexport const C = ({ Button }: any) => <Button label=\"x\" />;\n",
        ),
        (
            "shadowed by a variable",
            "import { Button } from './Button';\nexport const C = () => { const Button = other; return <Button label=\"x\" />; };\n",
        ),
        (
            "shadowed by a class",
            "import { Button } from './Button';\nexport const C = () => { class Button extends Base {} return <Button label=\"x\" />; };\n",
        ),
        (
            "another module",
            "import { Button } from './other';\nexport const C = () => <Button label=\"x\" />;\n",
        ),
        (
            "a package",
            "import { Button } from 'ui';\nexport const C = () => <Button label=\"x\" />;\n",
        ),
        (
            "default import of a named export",
            "import Button from './Button';\nexport const C = () => <Button label=\"x\" />;\n",
        ),
        (
            "member of another object",
            "import { ui } from './ui';\nexport const C = () => <ui.Button label=\"x\" />;\n",
        ),
        (
            "default props set by the user",
            "import { Button } from './Button';\nButton.defaultProps = { size: 1 };\nexport const C = () => <Button label=\"x\" />;\n",
        ),
        (
            "expected error",
            "import { Button } from './Button';\n// @ts-expect-error\nexport const C = () => <Button label=\"x\" />;\n",
        ),
        (
            "unchecked file",
            "// @ts-nocheck\nimport { Button } from './Button';\nexport const C = () => <Button label=\"x\" />;\n",
        ),
    ] {
        assert_silent(name, &added(BUTTON, SIZED, y));
    }
}

/// Props that can't be read for certain, or that need not be passed. `@` is
/// where x adds something to the base text.
#[test]
fn silent_components() {
    for (name, text, add) in [
        (
            "optional",
            "type Props = { label: string@ };\nexport function Button(p: Props) { return <b />; }\n",
            "; size?: number",
        ),
        (
            "default",
            "type Props = { label: string@ };\nexport function Button({ label, size = 1 }: Props) { return <b />; }\n",
            "; size: number",
        ),
        (
            "default of a renamed prop",
            "type Props = { label: string@ };\nexport function Button({ label, size: s = 1 }: Props) { return <b />; }\n",
            "; size: number",
        ),
        (
            "extends",
            "interface Props extends Base { label: string@ }\nexport function Button(p: Props) { return <b />; }\n",
            "; size: number",
        ),
        (
            "intersection",
            "type Props = Base & { label: string@ };\nexport function Button(p: Props) { return <b />; }\n",
            "; size: number",
        ),
        (
            "union",
            "type Props = { label: string@ } | { other: string };\nexport function Button(p: Props) { return <b />; }\n",
            "; size: number",
        ),
        (
            "Partial",
            "type Props = { label: string@ };\nexport function Button(p: Partial<Props>) { return <b />; }\n",
            "; size: number",
        ),
        (
            "inline intersection",
            "export function Button(p: Base & { label: string@ }) { return <b />; }\n",
            "; size: number",
        ),
        (
            "imported type",
            "import { Props } from './props';\ntype Other = { label: string@ };\nexport function Button(p: Props) { return <b />; }\n",
            "; size: number",
        ),
        (
            "interface declared twice",
            "interface Props { label: string@ }\ninterface Props { more: string }\nexport function Button(p: Props) { return <b />; }\n",
            "; size: number",
        ),
        (
            "generic component",
            "type Props = { label: string@ };\nexport function Button<T>(p: Props) { return <b />; }\n",
            "; size: number",
        ),
        (
            "generic type",
            "type Props<T> = { label: T@ };\nexport function Button(p: Props<string>) { return <b />; }\n",
            "; size: number",
        ),
        (
            "index signature",
            "type Props = { label: string; [k: string]: unknown@ };\nexport function Button(p: Props) { return <b />; }\n",
            "; size: number",
        ),
        (
            "key, ref and children",
            "type Props = { label: string@ };\nexport function Button(p: Props) { return <b />; }\n",
            "; key: string; ref: Ref; children: Node",
        ),
        (
            "name with a dash",
            "type Props = { label: string@ };\nexport function Button(p: Props) { return <b />; }\n",
            "; 'data-id': string",
        ),
        (
            "forwardRef",
            "type Props = { label: string@ };\nexport const Button = forwardRef((p: Props, ref) => <b />);\n",
            "; size: number",
        ),
        (
            "memo",
            "type Props = { label: string@ };\nexport const Button = memo((p: Props) => <b />);\n",
            "; size: number",
        ),
        (
            "React.FC",
            "type Props = { label: string@ };\nexport const Button: React.FC<Props> = (p: Props) => <b />;\n",
            "; size: number",
        ),
        (
            "defaultProps",
            "type Props = { label: string@ };\nexport function Button(p: Props) { return <b />; }\nButton.defaultProps = { size: 1 };\n",
            "; size: number",
        ),
        (
            "overloads",
            "type Props = { label: string@ };\nexport function Button(p: Props): Node;\nexport function Button(p: Props) { return <b />; }\n",
            "; size: number",
        ),
        (
            "second parameter",
            "type Props = { label: string@ };\nexport function Button(p: Props, ref: Ref) { return <b />; }\n",
            "; size: number",
        ),
        (
            "exported under another name",
            "type Props = { label: string@ };\nfunction Button(p: Props) { return <b />; }\nexport { Button as Old, Other as Button };\n",
            "; size: number",
        ),
    ] {
        let (base, x) = (text.replace('@', ""), text.replace('@', add));
        assert_ne!(base, x, "{name}");
        assert_silent(name, &added(&base, &x, USE));
    }
}

#[test]
fn a_removed_prop_that_children_or_a_spread_may_be_is_silent() {
    let base = "type Props = { label: string; children: Node };\nexport function Button(p: Props) { return <b />; }\n";
    let x = base.replace("; children: Node", "");
    let y = USE.replace("label=\"x\"", "label=\"x\" children=\"y\"");
    assert_silent("children", &added(base, &x, &y));
    let y = USE_KIND.replace("kind=\"y\"", "kind=\"y\" {...all}");
    assert_silent("spread", &added(KIND, BUTTON, &y));
}

#[test]
fn a_break_the_merge_did_not_make_is_silent() {
    let twice = USE.replace("<Button label=\"x\" />", "<p><Button label=\"x\" /></p>");
    for (name, files) in [
        (
            "all on one side",
            [("Button.tsx", BUTTON, SIZED, BUTTON), ("b.tsx", "", USE, "")],
        ),
        (
            "all on the other side",
            [("Button.tsx", BUTTON, BUTTON, SIZED), ("b.tsx", "", "", USE)],
        ),
        (
            "both sides changed the props alike",
            [("Button.tsx", BUTTON, SIZED, SIZED), ("b.tsx", "", "", USE)],
        ),
        (
            "x left an element that breaks",
            [("Button.tsx", BUTTON, SIZED, BUTTON), ("b.tsx", USE, USE, &twice)],
        ),
        (
            "broken in base",
            [("Button.tsx", SIZED, SIZED, SIZED), ("b.tsx", USE, USE, &twice)],
        ),
    ] {
        assert_silent(name, &files);
    }
    // x has an element that breaks in a file of its own.
    let files = [
        ("Button.tsx", BUTTON, SIZED, BUTTON),
        ("a.tsx", "", USE, ""),
        ("b.tsx", "", "", USE),
    ];
    assert_silent("x broke it itself", &files);
}

#[test]
fn a_props_change_the_merge_dropped_is_silent() {
    let home = [BUTTON, SIZED, BUTTON, BUTTON].map(String::from);
    let user = ["", "", USE, USE].map(String::from);
    let found = run(&["Button.tsx", "b.tsx"], &[home, user]);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn texts_that_do_not_parse_give_no_finding() {
    let paths = ["Button.tsx", "b.tsx"];
    let home = [BUTTON, SIZED, BUTTON, SIZED];
    let user = ["", "", USE, USE];
    let found = run(&paths, &[home.map(String::from), user.map(String::from)]);
    assert_eq!(found.len(), 1, "{found:?}");
    for v in 0..4 {
        // Cut or break one version of the declaring file.
        for text in ["", "type Props = {", "export function Button({ label", "<<<"] {
            let mut broken = home.map(String::from);
            broken[v] = text.into();
            let found = run(&paths, &[broken, user.map(String::from)]);
            let own = found.iter().any(|f| f.kind == FindingKind::MissingField);
            assert!(!own, "home {v} {text:?}: {found:?}");
        }
    }
    // Every prefix of the merged element's file: no panic.
    let as_default = home.map(|text| text.replace("export", "export default"));
    for (home, user) in [(home.map(String::from), USE), (as_default, USE_DEFAULT)] {
        for end in 0..=user.len() {
            let texts = ["", "", user, &user[..end]].map(String::from);
            let found = run(&paths, &[home.clone(), texts]);
            let own = found.iter().any(|f| f.kind == FindingKind::MissingField);
            assert!(!own || end + 3 > user.len(), "{end}: {found:?}");
            assert!(own || end < user.len(), "{end}: {found:?}");
        }
    }
    // Every prefix of the merged declaring file, with a default export.
    let whole = SIZED.replace("export", "export default");
    for end in 0..whole.len() {
        let base = BUTTON.replace("export", "export default");
        let home = [&*base, &*whole, &*base, &whole[..end]].map(String::from);
        let user = ["", "", USE_DEFAULT, USE_DEFAULT].map(String::from);
        run(&paths, &[home, user]);
    }
}

const CARD: &str = "export default function Card(p: { a: number }) {
  return <b>{p.a}</b>;
}
";
const CARD_B: &str = "export default function Card(p: { a: number; b: number }) {
  return <b>{p.a + p.b}</b>;
}
";
const USE_CARD: &str = "import Card from './a';
export const u = <Card a={1} />;
";
const USE_DEFAULT: &str = "import Button from './Button';

export const B = () => <Button label=\"x\" />;
";

/// `Button` with `size` made required by x, and `tail` after it.
fn with_tail(tail: &str) -> (String, String) {
    let plain = |text: &str| text.replace("export ", "") + tail;
    (plain(BUTTON), plain(SIZED))
}

#[test]
fn a_default_import_is_reported() {
    let files = [
        ("a.tsx", CARD, CARD_B, CARD),
        (
            "u.tsx",
            "export const u = 0;\n",
            "export const u = 0;\n",
            USE_CARD,
        ),
    ];
    for (side, found) in both_orders("card", &files) {
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        assert_eq!(found.len(), 1, "{found:?}");
        let want =
            format!("{x} made `b` a required prop of `Card`, but {y} added `<Card>` without it");
        assert_eq!(found[0].message, want);
        assert_eq!(found[0].kind, FindingKind::MissingField);
        assert_eq!(found[0].side, Some(side));
        assert_eq!(found[0].path.as_deref(), Some("u.tsx"));
        assert_eq!(found[0].symbol, "Card");
    }
}

#[test]
fn default_export_forms() {
    let arrow = |props: &str| {
        format!("type Props = {{ {props} }};\nconst Button = (p: Props) => <b />;\nexport default Button;\n")
    };
    for (name, (base, x)) in [
        (
            "function",
            (
                BUTTON.replace("export", "export default"),
                SIZED.replace("export", "export default"),
            ),
        ),
        ("statement", with_tail("\nexport default Button;\n")),
        ("clause", with_tail("\nexport { Button as default };\n")),
        (
            "both ways",
            with_tail("\nexport { Button };\nexport default Button;\n"),
        ),
        (
            "const",
            (arrow("label: string"), arrow("label: string; size: number")),
        ),
    ] {
        assert_reported(name, &added(&base, &x, USE_DEFAULT), "b.tsx", NEEDS_SIZE);
    }
}

#[test]
fn default_import_forms() {
    let (base, x) = with_tail("\nexport const other = 1;\nexport default Button;\n");
    for (name, y) in [
        (
            "another local name",
            "import B from './Button';\nexport const C = () => <B label=\"x\" />;\n",
        ),
        (
            "default as",
            "import { default as B } from './Button';\nexport const C = () => <B label=\"x\" />;\n",
        ),
        (
            "beside a name",
            "import Button, { other } from './Button';\nexport const C = () => <Button label=\"x\" />;\n",
        ),
        (
            "exported again",
            "import Button from './Button';\nexport const C = () => <Button label=\"x\" />;\nexport default Button;\n",
        ),
    ] {
        assert_reported(name, &added(&base, &x, y), "b.tsx", NEEDS_SIZE);
        // The same component as the `index` of a directory.
        let files = [("Button/index.tsx", &*base, &*x, &*base), ("b.tsx", "", "", y)];
        assert_reported(name, &files, "b.tsx", NEEDS_SIZE);
    }
}

#[test]
fn a_removed_prop_passed_through_a_default_import_is_reported() {
    let [base, x] = [KIND, BUTTON].map(|text| text.replace("export", "export default"));
    let y = USE_KIND.replace("{ Button }", "Btn").replace("<Button", "<Btn");
    assert_reported("removed", &added(&base, &x, &y), "b.tsx", LOST_KIND);
}

#[test]
fn silent_default_imports() {
    let (base, x) = with_tail("\nexport default Button;\n");
    for (name, y) in [
        (
            "spread",
            "import B from './Button';\nexport const C = (rest: any) => <B label=\"x\" {...rest} />;\n",
        ),
        (
            "passes the new prop",
            "import B from './Button';\nexport const C = () => <B label=\"x\" size={1} />;\n",
        ),
        (
            "shadowed by a parameter",
            "import B from './Button';\nexport const C = ({ B }: any) => <B label=\"x\" />;\n",
        ),
        (
            "expected error",
            "import B from './Button';\n// @ts-expect-error\nexport const C = () => <B label=\"x\" />;\n",
        ),
        (
            "type import",
            "import type B from './Button';\nexport const C = () => <B label=\"x\" />;\n",
        ),
        (
            "type specifier",
            "import { type default as B } from './Button';\nexport const C = () => <B label=\"x\" />;\n",
        ),
        (
            "named import of a default export",
            "import { Button } from './Button';\nexport const C = () => <Button label=\"x\" />;\n",
        ),
        (
            "a package",
            "import Button from 'Button';\nexport const C = () => <Button label=\"x\" />;\n",
        ),
        (
            "a path alias",
            "import Button from '@/Button';\nexport const C = () => <Button label=\"x\" />;\n",
        ),
        (
            "another module",
            "import Button from './other';\nexport const C = () => <Button label=\"x\" />;\n",
        ),
        (
            "bound twice",
            "import Button from './Button';\nimport Button from './other';\nexport const C = () => <Button label=\"x\" />;\n",
        ),
        (
            "bound twice, once by name",
            "import Button from './Button';\nimport { Button } from './other';\nexport const C = () => <Button label=\"x\" />;\n",
        ),
    ] {
        assert_silent(name, &added(&base, &x, y));
    }
}

/// `<link>` is the native element even where `link` is imported.
#[test]
fn a_native_element_named_like_an_import_is_silent() {
    let base = "export default function Link(p: { a: number }) {\n  return <b>{p.a}</b>;\n}\nexport { Link };\n";
    let x = base.replace("a: number", "a: number; b: number");
    for (name, import) in [
        ("default import", "import link from './link';"),
        ("default as", "import { default as link } from './link';"),
        ("named alias", "import { Link as link } from './link';"),
    ] {
        for element in ["<link rel=\"icon\" />", "<link rel=\"icon\"></link>"] {
            let y = format!("{import}\nexport const parts = [link];\nexport const u = {element};\n");
            let files = [("link.tsx", base, &*x, base), ("u.tsx", "", "", &*y)];
            assert_silent(name, &files);
        }
    }
    // The component under a name of its own, beside the native element.
    let y = "import link, { Link } from './link';\nexport const parts = [link];\nexport const u = <p><link rel=\"icon\" /><Link a={1} /></p>;\n";
    let files = [("link.tsx", base, &*x, base), ("u.tsx", "", "", y)];
    for (_, found) in both_orders("both", &files) {
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].message.contains("added `<Link>` without it"));
    }
    // Setting its default props through the lowercase name still counts.
    let y = y.replace("export const parts = [link]", "link.defaultProps = { b: 1 }");
    let files = [("link.tsx", base, &*x, base), ("u.tsx", "", "", &*y)];
    assert_silent("default props", &files);
}

#[test]
fn silent_default_exports() {
    for (name, tail) in [
        ("memo", "\nexport default memo(Button);\n"),
        ("forwardRef", "\nexport default forwardRef(Button);\n"),
        ("cast", "\nexport default Button as any;\n"),
        ("another", "\nfunction Other() {}\nexport default Other;\n"),
        ("anonymous", "\nexport default () => <Button label=\"x\" size={1} />;\n"),
        ("another module's", "\nexport { default } from './x';\n"),
        ("another module's Button", "\nexport { Button as default } from './x';\n"),
        ("two", "\nexport default Button;\nexport { Other as default };\n"),
        ("type", "\nexport type { Button as default };\n"),
        ("none", ""),
    ] {
        let (base, x) = with_tail(tail);
        assert_silent(name, &added(&base, &x, USE_DEFAULT));
    }
    for (name, text, add) in [
        (
            "memo in place",
            "type Props = { label: string@ };\nexport default memo(function Button(p: Props) { return <b />; });\n",
            "; size: number",
        ),
        (
            "forwardRef in place",
            "type Props = { label: string@ };\nexport default forwardRef((p: Props, ref) => <b />);\n",
            "; size: number",
        ),
        (
            "optional",
            "type Props = { label: string@ };\nexport default function Button(p: Props) { return <b />; }\n",
            "; size?: number",
        ),
    ] {
        let (base, x) = (text.replace('@', ""), text.replace('@', add));
        assert_silent(name, &added(&base, &x, USE_DEFAULT));
    }
}

#[test]
fn a_default_import_of_an_ambiguous_path_is_silent() {
    let (base, x) = with_tail("\nexport default Button;\n");
    for twin in ["Button.ts", "Button/index.tsx"] {
        let files = [
            ("Button.tsx", &*base, &*x, &*base),
            (twin, "", "", "export default 1;\n"),
            ("b.tsx", "", "", USE_DEFAULT),
        ];
        assert_silent(twin, &files);
    }
}

#[test]
fn a_default_import_the_merge_did_not_break_is_silent() {
    let (base, x) = with_tail("\nexport default Button;\n");
    let (base, x, user) = (&*base, &*x, USE_DEFAULT);
    let twice = user.replace("<Button label=\"x\" />", "<p><Button label=\"x\" /></p>");
    for (name, files) in [
        ("all on x", [("Button.tsx", base, x, base), ("b.tsx", "", user, "")]),
        ("all on y", [("Button.tsx", base, base, x), ("b.tsx", "", "", user)]),
        ("in base", [("Button.tsx", x, x, x), ("b.tsx", user, user, &*twice)]),
        (
            "x left a broken element",
            [("Button.tsx", base, x, base), ("b.tsx", user, user, &*twice)],
        ),
    ] {
        assert_silent(name, &files);
    }
    let files = [
        ("Button.tsx", base, x, base),
        ("a.tsx", "", user, ""),
        ("b.tsx", "", "", user),
    ];
    assert_silent("x broke it itself", &files);
}
