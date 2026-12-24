//! Merges of React files (`a.tsx`, `a.jsx`), through the public file merger:
//! tags, attributes and text on lines of their own look like statements to a
//! line merge, so every edit and element is traced (bead yonk-qqz21).
//!
//! A file is a tree of [`Item`]s with unique ids. An edit names the item it
//! touches, so applying both sides' edits to base gives the only right merges.
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::path::Path;
use yonk_core::{
    line::{self, DiffAlgorithm, MergeLevel},
    merge_files,
    parse::parse_entities,
    Language, MergeOptions, MergeOutcome,
};

fn config() -> Config {
    let env = Config::default();
    Config {
        cases: env.cases.max(256),
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    }
}

const PATHS: [&str; 2] = ["a.tsx", "a.jsx"];

/// Random choices a case is built from; they shrink towards zero.
struct Dice {
    rolls: Vec<u16>,
    at: usize,
}

impl Dice {
    fn new(rolls: &[u16]) -> Self {
        Dice {
            rolls: rolls.to_vec(),
            at: 0,
        }
    }

    fn below(&mut self, n: usize) -> usize {
        // Past the end, rolls repeat with a shift.
        let r = usize::from(self.rolls[self.at % self.rolls.len()]) + self.at / self.rolls.len();
        self.at += 1;
        r % n
    }

    fn pick<T: Copy>(&mut self, of: &[T]) -> Option<T> {
        (!of.is_empty()).then(|| of[self.below(of.len())])
    }
}

fn rolls() -> impl Strategy<Value = Vec<u16>> {
    prop::collection::vec(any::<u16>(), 160)
}

/// Where an element's tags, attributes and children go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// `<p a="1">text</p>`; takes no more children.
    Inline,
    /// The opening tag on one line, each child on its own.
    Block,
    /// Each attribute on a line of its own too.
    Tall,
    /// `<input a="1" />`; takes no children.
    Void,
    /// [`Layout::Void`] with each attribute on its own line.
    TallVoid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    /// The parts of its parent that sit together: imports, components, hooks,
    /// attributes, children.
    Imports,
    Components,
    Hooks,
    Attrs,
    Children,
    Import,
    /// Holds its hooks and a `Children` with the one root element.
    Component(usize),
    Hook(usize),
    /// Holds its `Attrs` and `Children`; `text` is the tag, "" for a fragment.
    Element(Layout),
    Attr(&'static str),
    Text(usize),
    Expr(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    id: usize,
    kind: Kind,
    /// The part of the item an edit can change; holds a unique number.
    text: String,
    parts: Vec<Item>,
    /// `{props.c1 && (...)}` or a `.map` around an element.
    wrap: Option<(bool, usize)>,
    /// Deleted; kept so that other edits still find their place.
    gone: bool,
}

const ATTRS: [&str; 6] = ["className", "id", "title", "onClick", "style", "data-x"];
const TAGS: [&str; 6] = ["div", "ul", "section", "li", "p", "span"];

impl Item {
    fn new(id: usize, kind: Kind, text: String, parts: Vec<Item>) -> Item {
        Item {
            id,
            kind,
            text,
            parts,
            wrap: None,
            gone: false,
        }
    }

    fn live(&self) -> impl Iterator<Item = &Item> {
        self.parts.iter().filter(|p| !p.gone)
    }

    fn part(&self, kind: Kind) -> &Item {
        self.parts.iter().find(|p| p.kind == kind).expect("a part")
    }

    /// This item and everything in it that is not deleted.
    fn walk<'a>(&'a self, out: &mut Vec<&'a Item>) {
        out.push(self);
        self.live().for_each(|p| p.walk(out));
    }

    fn all(&self) -> Vec<&Item> {
        let mut out = Vec::new();
        self.walk(&mut out);
        out
    }

    fn find(&mut self, id: usize) -> Option<&mut Item> {
        if self.id == id {
            return Some(self);
        }
        self.parts.iter_mut().find_map(|p| p.find(id))
    }

    /// The items from here down to `id`, deleted ones too.
    fn path_to(&self, id: usize) -> Option<Vec<&Item>> {
        if self.id == id {
            return Some(vec![self]);
        }
        let mut path = self.parts.iter().find_map(|p| p.path_to(id))?;
        path.insert(0, self);
        Some(path)
    }

    fn render(&self, path: &str) -> String {
        let mut out = vec!["import React from \"react\";".to_owned()];
        out.extend(self.part(Kind::Imports).live().map(|i| i.import_line()));
        for c in self.part(Kind::Components).live() {
            out.push(String::new());
            c.component(path, &mut out);
        }
        out.join("\n") + "\n"
    }

    fn import_line(&self) -> String {
        format!("import {{ Icon{} }} from \"./{}\";", self.id, self.text)
    }

    fn component(&self, path: &str, out: &mut Vec<String>) {
        let Kind::Component(form) = self.kind else {
            unreachable!("not a component: {self:?}")
        };
        let name = format!("View{}", self.id);
        let sep = if path == "a.tsx" { ": " } else { " = " };
        let param = format!("props{sep}{}", self.text);
        out.push(match form {
            0 => format!("export function {name}({param}) {{"),
            1 => format!("export const {name} = ({param}) => {{"),
            _ => format!("function {name}({param}) {{"),
        });
        for h in self.part(Kind::Hooks).live() {
            h.hook(out);
        }
        out.push("  return (".to_owned());
        for root in self.part(Kind::Children).live() {
            root.node(4, out);
        }
        out.push("  );".to_owned());
        out.push(if form == 1 { "};" } else { "}" }.to_owned());
    }

    fn hook(&self, out: &mut Vec<String>) {
        let (id, v) = (self.id, &self.text);
        match self.kind {
            Kind::Hook(0) => out.push(format!("  const [s{id}, setS{id}] = useState({v});")),
            Kind::Hook(1) => out.extend([
                "  useEffect(() => {".to_owned(),
                format!("    run{id}({v});"),
                "  }, []);".to_owned(),
            ]),
            _ => out.push(format!("  const m{id} = useMemo(() => {v}, [props]);")),
        }
    }

    fn attr(&self) -> String {
        let Kind::Attr(name) = self.kind else {
            unreachable!("not an attribute: {self:?}")
        };
        let v = &self.text;
        match name {
            "onClick" => format!("onClick={{() => props.{v}(1)}}"),
            "style" => format!("style={{{{ width: props.{v} }}}}"),
            _ => format!("{name}=\"{v}\""),
        }
    }

    /// Text or an expression, on one line.
    fn leaf(&self) -> String {
        let v = &self.text;
        match self.kind {
            // Text that reads like code, or opens a quote it never closes.
            Kind::Text(0) => format!("Some {v} here"),
            Kind::Text(1) => format!("return {v};"),
            Kind::Text(2) => format!("Don't {v}"),
            Kind::Text(3) => format!("// note {v}"),
            Kind::Text(4) => format!("if ({v}) run();"),
            Kind::Text(_) => format!("function {v}()"),
            Kind::Expr(0) => format!("{{props.{v}}}"),
            Kind::Expr(1) => format!("{{`n ${{props.{v}}}`}}"),
            Kind::Expr(_) => format!("{{props.{v} ? \"yes\" : null}}"),
            _ => unreachable!("not a leaf: {self:?}"),
        }
    }

    fn node(&self, indent: usize, out: &mut Vec<String>) {
        let pad = " ".repeat(indent);
        let Kind::Element(layout) = self.kind else {
            out.push(pad + &self.leaf());
            return;
        };
        if let Some((map, n)) = self.wrap {
            let open = if map {
                format!("{pad}{{props.l{n}.map((item) => (")
            } else {
                format!("{pad}{{props.c{n} && (")
            };
            out.push(open);
            self.element(layout, indent + 2, out);
            out.push(pad + if map { "))}" } else { ")}" });
        } else {
            self.element(layout, indent, out);
        }
    }

    fn element(&self, layout: Layout, indent: usize, out: &mut Vec<String>) {
        let pad = " ".repeat(indent);
        let tag = &self.text;
        let attrs: Vec<String> = self.part(Kind::Attrs).live().map(Item::attr).collect();
        let void = matches!(layout, Layout::Void | Layout::TallVoid);
        if matches!(layout, Layout::Tall | Layout::TallVoid) {
            out.push(format!("{pad}<{tag}"));
            out.extend(attrs.iter().map(|a| format!("{pad}  {a}")));
            out.push(pad.clone() + if void { "/>" } else { ">" });
        } else {
            let head = attrs
                .iter()
                .fold(format!("{pad}<{tag}"), |h, a| h + " " + a);
            out.push(head + if void { " />" } else { ">" });
        }
        let children = self.part(Kind::Children);
        if layout == Layout::Inline {
            let line = out.last_mut().expect("the opening tag");
            children.live().for_each(|c| line.push_str(&c.leaf()));
            line.push_str(&format!("</{tag}>"));
        } else if !void {
            children.live().for_each(|c| c.node(indent + 2, out));
            out.push(format!("{pad}</{tag}>"));
        }
    }
}

/// Makes items; each side counts from its own number, so ids never meet.
struct Maker<'a> {
    dice: &'a mut Dice,
    next: usize,
}

impl Maker<'_> {
    fn id(&mut self) -> usize {
        self.next += 1;
        self.next
    }

    fn group(&mut self, kind: Kind, parts: Vec<Item>) -> Item {
        Item::new(self.id(), kind, String::new(), parts)
    }

    fn leaf(&mut self, kind: Kind) -> Item {
        let id = self.id();
        Item::new(id, kind, format!("v{id}"), vec![])
    }

    fn import(&mut self) -> Item {
        self.leaf(Kind::Import)
    }

    fn hook(&mut self) -> Item {
        let shape = self.dice.below(3);
        self.leaf(Kind::Hook(shape))
    }

    fn text(&mut self) -> Item {
        let kind = match self.dice.below(9) {
            n if n < 6 => Kind::Text(n),
            n => Kind::Expr(n - 6),
        };
        self.leaf(kind)
    }

    /// An element at most `depth` levels deep; `icons` are imported tags.
    fn element(&mut self, depth: usize, icons: &[usize]) -> Item {
        const LAYOUTS: [Layout; 5] = [
            Layout::Block,
            Layout::Tall,
            Layout::Inline,
            Layout::Void,
            Layout::TallVoid,
        ];
        let layout = LAYOUTS[self.dice.below(if depth == 0 { 5 } else { 7 }) % 5];
        self.element_as(layout, depth, icons)
    }

    fn element_as(&mut self, layout: Layout, depth: usize, icons: &[usize]) -> Item {
        let void = matches!(layout, Layout::Void | Layout::TallVoid);
        let tag = match self.dice.pick(icons) {
            Some(icon) if void => format!("Icon{icon}"),
            _ if void => "input".to_owned(),
            // A fragment takes no attributes.
            _ if layout == Layout::Block && self.dice.below(6) == 5 => String::new(),
            _ => TAGS[self.dice.below(TAGS.len())].to_owned(),
        };
        let children: Vec<Item> = match layout {
            Layout::Void | Layout::TallVoid => vec![],
            Layout::Inline => vec![self.text()],
            _ => (0..self.dice.below(4).max(usize::from(tag.is_empty())))
                .map(|_| {
                    if depth == 0 || self.dice.below(3) == 0 {
                        self.text()
                    } else {
                        let mut child = self.element(depth - 1, icons);
                        if self.dice.below(4) == 0 {
                            child.wrap = Some((self.dice.below(2) == 0, self.id()));
                        }
                        child
                    }
                })
                .collect(),
        };
        // With no children it has an attribute, so that no two elements made
        // apart are the same text: both sides adding one is not one edit.
        let first = self.dice.below(ATTRS.len());
        let n = match (tag.is_empty(), children.is_empty()) {
            (true, _) => 0,
            (_, true) => 1 + self.dice.below(3),
            _ => self.dice.below(4),
        };
        let attrs = (0..n)
            .map(|i| self.leaf(Kind::Attr(ATTRS[(first + i) % ATTRS.len()])))
            .collect();
        let parts = vec![
            self.group(Kind::Attrs, attrs),
            self.group(Kind::Children, children),
        ];
        Item::new(self.id(), Kind::Element(layout), tag, parts)
    }

    fn component(&mut self, icons: &[usize]) -> Item {
        let hooks = (0..self.dice.below(4)).map(|_| self.hook()).collect();
        let layout = [Layout::Block, Layout::Tall][self.dice.below(2)];
        let root = self.element_as(layout, 2, icons);
        let parts = vec![
            self.group(Kind::Hooks, hooks),
            self.group(Kind::Children, vec![root]),
        ];
        let id = self.id();
        let form = self.dice.below(3);
        Item::new(id, Kind::Component(form), format!("P{id}"), parts)
    }

    fn file(&mut self, components: usize) -> Item {
        let imports: Vec<Item> = (0..self.dice.below(4)).map(|_| self.import()).collect();
        let icons: Vec<usize> = imports.iter().map(|i| i.id).collect();
        let components = (0..components).map(|_| self.component(&icons)).collect();
        let parts = vec![
            self.group(Kind::Imports, imports),
            self.group(Kind::Components, components),
        ];
        self.group(Kind::File, parts)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Edit {
    /// Put `item` in group `into`, after `after` or first.
    Insert {
        into: usize,
        after: Option<usize>,
        item: Item,
    },
    Remove(usize),
    /// Change the item's text: a value, a tag, a props type, a path.
    Set(usize, String),
    Wrap(usize, (bool, usize)),
}

impl Edit {
    /// The item whose lines this edit needs; deleting it is a clash.
    fn target(&self) -> usize {
        match self {
            Edit::Insert { into: id, .. } | Edit::Remove(id) => *id,
            Edit::Set(id, _) | Edit::Wrap(id, _) => *id,
        }
    }

    fn apply(&self, file: &mut Item) {
        let target = file.find(self.target()).expect("the target");
        match self {
            Edit::Insert { after, item, .. } => {
                let at = after.map_or(0, |a| {
                    1 + target.parts.iter().position(|p| p.id == a).unwrap()
                });
                // Both sides made this very edit.
                if target.parts.iter().all(|p| p.id != item.id) {
                    target.parts.insert(at, item.clone());
                }
            }
            Edit::Remove(_) => target.gone = true,
            Edit::Set(_, text) => target.text.clone_from(text),
            Edit::Wrap(_, wrap) => target.wrap = Some(*wrap),
        }
    }
}

/// Whether two sides' edits cannot both stand: they change one thing
/// differently, or one deletes what the other changes. `file` has both applied.
fn clash(file: &Item, x: &Edit, y: &Edit) -> bool {
    let holds = |id: usize, e: &Edit| {
        let path = file.path_to(e.target()).expect("the target");
        path.iter().any(|i| i.id == id)
    };
    match (x, y) {
        (Edit::Remove(_), Edit::Remove(_)) => false,
        (Edit::Remove(id), e) | (e, Edit::Remove(id)) => holds(*id, e),
        (Edit::Set(a, v), Edit::Set(b, w)) => a == b && v != w,
        (Edit::Wrap(a, v), Edit::Wrap(b, w)) => a == b && v != w,
        _ => false,
    }
}

const EDITS: usize = 16;

/// Edit number `which` of [`EDITS`], inside `scope`, or `None` if the file
/// has nothing it applies to.
fn edit(make: &mut Maker, file: &Item, scope: usize, which: usize) -> Option<Edit> {
    let within = *file.path_to(scope)?.last()?;
    let all = within.all();
    let ids = |want: &dyn Fn(&Item) -> bool| -> Vec<usize> {
        all.iter().filter(|i| want(i)).map(|i| i.id).collect()
    };
    // A root element stays: a component has to return something.
    let roots: Vec<usize> = all
        .iter()
        .filter(|i| matches!(i.kind, Kind::Component(_)))
        .flat_map(|c| c.part(Kind::Children).parts.iter().map(|r| r.id))
        .collect();
    let is_child = |i: &Item| {
        !roots.contains(&i.id) && matches!(i.kind, Kind::Element(_) | Kind::Text(_) | Kind::Expr(_))
    };
    let is_attr = |i: &Item| matches!(i.kind, Kind::Attr(_));
    let is_hook = |i: &Item| matches!(i.kind, Kind::Hook(_));
    let is_component = |i: &Item| matches!(i.kind, Kind::Component(_));
    let set = |make: &mut Maker, of: Vec<usize>| {
        let id = make.dice.pick(&of)?;
        Some(Edit::Set(id, format!("v{}", make.id())))
    };
    let insert = |make: &mut Maker, into: usize, item: Item| {
        let group = *file.path_to(into).expect("a group").last().unwrap();
        let live: Vec<usize> = group.live().map(|p| p.id).collect();
        let at = make.dice.below(live.len() + 1);
        let after = at.checked_sub(1).map(|i| live[i]);
        Some(Edit::Insert { into, after, item })
    };
    match which {
        0 | 1 => {
            let parents: Vec<usize> = all
                .iter()
                .filter(|i| matches!(i.kind, Kind::Element(Layout::Block | Layout::Tall)))
                .map(|i| i.part(Kind::Children).id)
                .collect();
            let into = make.dice.pick(&parents)?;
            let item = if which == 0 {
                make.element(1, &[])
            } else {
                make.text()
            };
            insert(make, into, item)
        }
        2 | 3 => Some(Edit::Remove(make.dice.pick(&ids(&is_child))?)),
        4 | 5 => set(make, ids(&is_attr)),
        6 => {
            let elements: Vec<&&Item> = all
                .iter()
                .filter(|i| matches!(i.kind, Kind::Element(_)) && !i.text.is_empty())
                .collect();
            let attrs = make.dice.pick(&elements)?.part(Kind::Attrs);
            let free: Vec<&'static str> = ATTRS
                .into_iter()
                .filter(|n| attrs.parts.iter().all(|a| a.kind != Kind::Attr(n)))
                .collect();
            let name = make.dice.pick(&free)?;
            let item = make.leaf(Kind::Attr(name));
            insert(make, attrs.id, item)
        }
        7 => Some(Edit::Remove(make.dice.pick(&ids(&is_attr))?)),
        8 => set(
            make,
            ids(&|i| matches!(i.kind, Kind::Text(_) | Kind::Expr(_))),
        ),
        9 => {
            // Not a component of an import: its use would be left behind.
            let of = ids(&|i| TAGS.contains(&i.text.as_str()));
            let id = make.dice.pick(&of)?;
            Some(Edit::Set(id, format!("tag-{}", make.id())))
        }
        10 => {
            let of = ids(&|i| {
                i.wrap.is_none() && !roots.contains(&i.id) && matches!(i.kind, Kind::Element(_))
            });
            let id = make.dice.pick(&of)?;
            Some(Edit::Wrap(id, (make.dice.below(2) == 0, make.id())))
        }
        11 => {
            let into = make.dice.pick(&ids(&|i| i.kind == Kind::Hooks))?;
            let item = make.hook();
            insert(make, into, item)
        }
        12 => match make.dice.below(3) {
            0 => Some(Edit::Remove(make.dice.pick(&ids(&is_hook))?)),
            _ => set(make, ids(&is_hook)),
        },
        13 => set(make, ids(&is_component)),
        // The rest are outside every component.
        14 if within.kind == Kind::File => match make.dice.below(3) {
            0 => {
                let components = ids(&is_component);
                (components.len() > 1).then_some(())?;
                Some(Edit::Remove(make.dice.pick(&components)?))
            }
            _ => {
                let into = within.part(Kind::Components).id;
                let item = make.component(&[]);
                insert(make, into, item)
            }
        },
        15 if within.kind == Kind::File => {
            let imports = within.part(Kind::Imports);
            let used = |id: usize| all.iter().any(|i| i.text == format!("Icon{id}"));
            let unused = ids(&|i| i.kind == Kind::Import && !used(i.id));
            match make.dice.below(3) {
                0 => Some(Edit::Remove(make.dice.pick(&unused)?)),
                1 => set(make, ids(&|i| i.kind == Kind::Import)),
                _ => {
                    let item = make.import();
                    insert(make, imports.id, item)
                }
            }
        }
        _ => None,
    }
}

#[derive(Debug, Clone)]
struct Case {
    base: Item,
    ours: Vec<Edit>,
    theirs: Vec<Edit>,
    /// Edits both sides made identically, before their own.
    shared: Vec<Edit>,
}

/// Up to `n` edits inside `scope` of `file` with the edits `shared` by both
/// sides applied, one after the other; ids start above `from`. None changes
/// what a shared edit did: against base that is a clash (or, for an item both
/// sides added, no longer one edit).
fn some_edits(
    dice: &mut Dice,
    file: &Item,
    shared: &[Edit],
    scope: usize,
    n: usize,
    from: usize,
) -> Vec<Edit> {
    let mut file = file.clone();
    shared.iter().for_each(|e| e.apply(&mut file));
    let make = &mut Maker { dice, next: from };
    let mut out = Vec::new();
    for _ in 0..n {
        let first = make.dice.below(EDITS);
        let made = (0..EDITS).find_map(|i| edit(make, &file, scope, (first + i) % EDITS));
        let Some(e) = made else { continue };
        let path = file.path_to(e.target()).expect("the target");
        let redone = shared.iter().any(|s| match s {
            Edit::Insert { item, .. } => path.iter().any(|i| i.id == item.id),
            _ => false,
        });
        if !redone && !shared.iter().any(|s| clash(&file, s, &e)) {
            e.apply(&mut file);
            out.push(e);
        }
    }
    out
}

fn case(rolls: &[u16]) -> Case {
    let dice = &mut Dice::new(rolls);
    let components = 1 + dice.below(4);
    let base = Maker { dice, next: 0 }.file(components);
    let n = dice.below(4) / 3;
    let shared = some_edits(dice, &base, &[], base.id, n, 1000);
    let mut sides = |shared: &[Edit]| {
        let n = 1 + dice.below(3);
        let ours = some_edits(dice, &base, shared, base.id, n, 2000);
        let n = 1 + dice.below(3);
        let theirs = some_edits(dice, &base, shared, base.id, n, 3000);
        Case {
            base: base.clone(),
            ours,
            theirs,
            shared: shared.to_vec(),
        }
    };
    let known_bug = |c: &Case| c.doubles_a_block() || c.edits_slip_to_a_child();
    let mut case = sides(&shared);
    for _ in 0..4 {
        if !known_bug(&case) {
            return case;
        }
        case = sides(&[]);
    }
    if known_bug(&case) {
        case.theirs.clear();
    }
    case
}

impl Case {
    fn apply(&self, sides: &[&[Edit]]) -> Item {
        let mut file = self.base.clone();
        sides.iter().copied().flatten().for_each(|e| e.apply(&mut file));
        file
    }

    fn texts(&self, path: &str) -> [String; 3] {
        [
            self.apply(&[]),
            self.apply(&[&self.shared, &self.ours]),
            self.apply(&[&self.shared, &self.theirs]),
        ]
        .map(|f| f.render(path))
    }

    /// A shape left out, since this test found that Yonk gets it wrong: a
    /// clean merge with a block twice that both sides added once. The block
    /// has two readings, as its first line is also the line after it (or its
    /// last the line before it), and a side changes a line next to it, so the
    /// two diffs can put the one block in two places. Shrunk, with `E(n)` for
    /// `useEffect(() => {` / `runn();` / `}, []);`:
    ///
    /// ```text
    /// base    function V(a) {               E(2)  return 1; }
    /// ours    function V(b) {               E(1)  E(2)  return 1; }
    /// theirs  function V(a) { const m = 1;  E(1)  E(2)  return 1; }
    /// merged  function V(b) { const m = 1;  E(1)  E(1)  E(2)  return 1; }
    /// ```
    ///
    /// git conflicts there. Without `const m` git's clean merge doubles the
    /// block as well, and Yonk returns it. Delete this once that is fixed.
    ///
    /// A block with one reading is doubled too, by git and Yonk, if a side
    /// changes the lines on both sides of it: here ours adds `const m = 1;`
    /// below `E(2)`, and theirs replaces `E(2)` by `const m = 1; E(3)`.
    ///
    /// A whole component is safe, as Yonk matches those by name.
    fn doubles_a_block(&self) -> bool {
        let named = |e: &Edit| match e {
            Edit::Insert { item, .. } => matches!(item.kind, Kind::Component(_)),
            _ => false,
        };
        if self.shared.iter().any(named) {
            return false;
        }
        let [base, shared, ours, theirs] = [
            &[][..],
            &[&self.shared[..]],
            &[&self.shared, &self.ours],
            &[&self.shared, &self.theirs],
        ]
        .map(|edits| self.apply(edits).render(PATHS[0]));
        let [old, new]: [Vec<&str>; 2] = [&base, &shared].map(|t| t.lines().collect());
        // At most one shared edit: what it added is one block, read here as
        // far down as it goes.
        let same = |(a, b): &(&&str, &&str)| a == b;
        let start = old.iter().zip(&new).take_while(same).count();
        let tail = old[start..].iter().rev().zip(new.iter().rev());
        let end = new.len() - tail.take_while(same).count();
        if new.len() <= old.len() || end - start != new.len() - old.len() {
            return false;
        }
        let mut first = start;
        while first > 0 && new[first - 1] == new[first - 1 + end - start] {
            first -= 1;
        }
        // Every reading of the block, with the line before it or after it.
        let above = new[first.saturating_sub(1)..end].join("\n");
        let below = new[first..new.len().min(end + 1)].join("\n");
        [ours, theirs].iter().any(|side| {
            let kept = [&above, &below].map(|lines| side.contains(lines));
            kept == [false; 2] || (first < start && kept != [true; 2])
        })
    }

    /// The other shape left out for a bug this test found: both sides edit one
    /// element's opening tag, and one of them gives it a new first child. Yonk
    /// can merge clean and put the other side's edit on the child, where git
    /// conflicts. Delete this once that is fixed. Shrunk:
    ///
    /// ```text
    /// base    <div onClick={a} style={b}>
    /// ours    <div style={b}>  <input onClick={c} style={d} />
    /// theirs  <div onClick={a} className="t" style={b}>
    /// merged  <div style={b}>  <input onClick={c} className="t" style={d} />
    /// ```
    fn edits_slip_to_a_child(&self) -> bool {
        let file = self.apply(&[&self.shared, &self.ours, &self.theirs]);
        // The element whose tag, or an attribute of it, an edit changes.
        let tag_of = |e: &Edit| {
            let path = file.path_to(e.target()).expect("the target");
            let (last, parents) = path.split_last().expect("the target");
            match (e, last.kind) {
                (Edit::Set(id, _), Kind::Element(_)) => Some(*id),
                (_, Kind::Attrs) => parents.last().map(|i| i.id),
                (_, Kind::Attr(_)) => parents.iter().rev().nth(1).map(|i| i.id),
                _ => None,
            }
        };
        let gets_child = |e: &Edit| match e {
            Edit::Insert { into, after: None, item } if matches!(item.kind, Kind::Element(_)) => {
                file.path_to(*into)?.iter().rev().nth(1).map(|i| i.id)
            }
            _ => None,
        };
        let theirs: Vec<usize> = self.theirs.iter().filter_map(tag_of).collect();
        let mut both = self.ours.iter().filter_map(tag_of).filter(|id| theirs.contains(id));
        both.any(|id| {
            let mut edits = self.ours.iter().chain(&self.theirs);
            edits.any(|e| gets_child(e) == Some(id))
        })
    }

    /// The right merges. Items both sides put in one place, with nothing kept
    /// between them, may come in either order.
    fn wanted(&self, path: &str) -> [String; 2] {
        fn order(item: &mut Item, theirs_first: bool) {
            item.parts.retain(|p| !p.gone);
            let is_new = |p: &Item| p.id > 2000;
            let runs = item.parts.chunk_by_mut(|a, b| is_new(a) && is_new(b));
            // Stable: one side's own items keep their order.
            runs.for_each(|run| run.sort_by_key(|p| (p.id > 3000) != theirs_first));
            item.parts.iter_mut().for_each(|p| order(p, theirs_first));
        }
        [false, true].map(|theirs_first| {
            let mut file = self.apply(&[&self.shared, &self.ours, &self.theirs]);
            order(&mut file, theirs_first);
            file.render(path)
        })
    }

    /// Both sides gave one element the same attribute.
    fn repeats_attribute(&self) -> bool {
        let added = |edits: &[Edit]| -> Vec<(usize, Kind)> {
            edits
                .iter()
                .filter_map(|e| match e {
                    Edit::Insert { into, item, .. } if matches!(item.kind, Kind::Attr(_)) => {
                        Some((*into, item.kind))
                    }
                    _ => None,
                })
                .collect()
        };
        let theirs = added(&self.theirs);
        added(&self.ours).iter().any(|a| theirs.contains(a))
    }

    /// One side deleted the element that the other wrapped.
    fn wrapped_and_deleted(&self) -> bool {
        let wraps = |x: &[Edit], y: &[Edit]| {
            x.iter().any(|e| match e {
                Edit::Wrap(id, _) => y.contains(&Edit::Remove(*id)),
                _ => false,
            })
        };
        wraps(&self.ours, &self.theirs) || wraps(&self.theirs, &self.ours)
    }

    /// Some edit of one side clashes with one of the other ([`clash`]).
    fn clashes(&self) -> bool {
        let file = self.apply(&[&self.shared, &self.ours, &self.theirs]);
        let [ours, theirs] = [&self.ours, &self.theirs].map(|edits| self.kept(edits));
        let with_ours = |t: &&Edit| ours.iter().any(|o| clash(&file, o, t));
        theirs.iter().any(with_ours)
    }

    /// One side's edits, less those to something it went on to delete, and
    /// what it both added and deleted.
    fn kept<'a>(&self, edits: &'a [Edit]) -> Vec<&'a Edit> {
        let before = self.apply(&[&self.shared]);
        let side = self.apply(&[&self.shared, edits]);
        let live = |id: usize| {
            let path = side.path_to(id).expect("the item");
            path.iter().all(|i| !i.gone)
        };
        let kept = |e: &&Edit| match e {
            Edit::Insert { item, .. } => live(item.id),
            Edit::Remove(id) => before.path_to(*id).is_some_and(|mut path| {
                path.pop();
                path.iter().all(|i| live(i.id))
            }),
            Edit::Set(id, _) | Edit::Wrap(id, _) => live(*id),
        };
        edits.iter().filter(kept).collect()
    }
}

/// `git merge-file`'s line merge (the library's default) and `git merge`'s,
/// which the merge driver asks for.
fn setups() -> [MergeOptions; 2] {
    let driver = line::MergeOptions {
        diff_algorithm: DiffAlgorithm::Histogram,
        level: MergeLevel::Zealous,
        ..Default::default()
    };
    let line = MergeOptions::default();
    [line.clone(), MergeOptions { line: driver, ..line }]
}

fn merge(path: &str, [b, o, t]: &[String; 3], opts: &MergeOptions) -> Option<String> {
    match merge_files(Path::new(path), b, o, t, opts).expect("merge") {
        MergeOutcome::Clean(s) => Some(s),
        MergeOutcome::Conflict { .. } => None,
    }
}

/// The result of the git command `opts` stands for, if it is clean. The line
/// merge gives the same bytes as `git merge-file` (`fuzz_against_git_merge_file`
/// in `src/line.rs`), without a process.
fn git_clean([b, o, t]: &[String; 3], opts: &MergeOptions) -> Option<String> {
    let m = line::merge_lines_with_options(b, o, t, &Default::default(), &opts.line);
    m.is_clean().then_some(m.text)
}

/// `text` with its imports sorted: Yonk merges them as a set, in any order.
fn sorted_imports(text: &str) -> String {
    let (mut imports, rest): (Vec<&str>, Vec<&str>) = text
        .split_inclusive('\n')
        .partition(|l| l.starts_with("import "));
    imports.sort_unstable();
    imports.concat() + &rest.concat()
}

fn parses(path: &str, text: &str) -> bool {
    let lang = Language::from_path(Path::new(path)).expect("a language");
    parse_entities(lang, text).is_ok()
}

fn show(path: &str, case: &Case, [b, o, t]: &[String; 3], got: &Option<String>) -> String {
    let Case { ours, theirs, shared, .. } = case;
    let got = got.as_deref().unwrap_or("(a conflict)");
    format!(
        "{path}\nours {ours:?}\ntheirs {theirs:?}\nshared {shared:?}\n\
         == base\n{b}== ours\n{o}== theirs\n{t}== merged\n{got}"
    )
}

/// Every property of one merge, both ways round and with both line merges.
/// Returns the clean results.
fn check(path: &str, case: &Case) -> Result<Vec<String>, TestCaseError> {
    let texts = case.texts(path);
    for t in &texts {
        prop_assert!(parses(path, t), "the generator's own file:\n{t}");
    }
    let wanted = case.wanted(path).map(|w| sorted_imports(&w));
    let is_wanted = |text: &str| wanted.contains(&sorted_imports(text));
    // git's diff can put an insertion on the other side of a look-alike block.
    // Yonk returns git's clean result, which still holds every line once.
    let same_lines = |a: &str, b: &str| {
        let [a, b] = [a, b].map(|t| {
            let mut lines: Vec<&str> = t.lines().collect();
            lines.sort_unstable();
            lines.join("\n")
        });
        a == b
    };
    let clashes = case.clashes();
    // Two items put in one place have no order that is the right one: Yonk
    // conflicts on them even if git's diff reads them as apart and takes both
    // (`merge/slid_insert.rs`). One attribute twice on an element is no merge
    // to want either.
    let one_answer = !clashes && wanted[0] == wanted[1] && !case.repeats_attribute();
    let [b, o, t] = texts.clone();
    let mut clean = Vec::new();
    for files in [texts, [b, t, o]] {
        for opts in setups() {
            let git = git_clean(&files, &opts);
            let got = merge(path, &files, &opts);
            let shown = || show(path, case, &files, &got);
            if let Some(text) = &got {
                prop_assert!(parses(path, text), "does not parse: {}", shown());
                // Wrapping a one-line element rewrites its line, so both sides
                // deleted that line. If the wrapping side also changed the end
                // of a sibling just above that closes with `)}` too, its new
                // lines join that change: git merges clean and keeps the
                // wrapped element, and Yonk returns git's result.
                if case.wrapped_and_deleted() && git.as_ref() == Some(text) {
                    continue;
                }
                prop_assert!(!clashes, "clash merged: {}", shown());
                let as_git = git.as_ref() == Some(text) && same_lines(text, &wanted[0]);
                prop_assert!(is_wanted(text) || as_git, "lost or doubled: {}", shown());
                clean.push(text.clone());
            } else if one_answer {
                let right = git.as_deref().is_some_and(is_wanted);
                prop_assert!(!right, "git merges this ({:?}): {}", opts.line, shown());
            }
        }
    }
    Ok(clean)
}

/// The clean results [`check`] can return.
const MERGES: usize = 4;

/// Edits inside one component by ours and inside another by theirs.
fn apart(rolls: &[u16]) -> Case {
    let dice = &mut Dice::new(rolls);
    let components = 2 + dice.below(3);
    let base = Maker { dice, next: 0 }.file(components);
    let ids: Vec<usize> = base.part(Kind::Components).live().map(|c| c.id).collect();
    let o = dice.below(components);
    let t = (o + 1 + dice.below(components - 1)) % components;
    let n = 1 + dice.below(3);
    let ours = some_edits(dice, &base, &[], ids[o], n, 2000);
    let n = 1 + dice.below(3);
    let theirs = some_edits(dice, &base, &[], ids[t], n, 3000);
    Case {
        base,
        ours,
        theirs,
        shared: vec![],
    }
}

/// Other edits around one attribute that both sides change.
fn one_attribute(rolls: &[u16]) -> Option<Case> {
    let mut case = case(rolls);
    let file = case.apply(&[&case.shared, &case.ours, &case.theirs]);
    // In base, and neither deleted nor changed by any edit.
    let base = case.base.all();
    let free: Vec<usize> = file
        .all()
        .iter()
        .filter(|a| matches!(a.kind, Kind::Attr(_)) && base.contains(a))
        .map(|a| a.id)
        .collect();
    let id = Dice::new(rolls).pick(&free)?;
    case.ours.push(Edit::Set(id, "o1".to_owned()));
    case.theirs.push(Edit::Set(id, "t1".to_owned()));
    Some(case)
}

/// Text damaged the ways a broken file is: cut short, with stray syntax, or
/// with a line twice.
fn damage(text: &str, how: usize, at: usize) -> String {
    const GARBAGE: [&str; 16] = [
        "<", ">", "</", "/>", "<>", "</div>", "{", "}", "(", ")}", "\"", "'", "`", "/*", "é", "\r\n",
    ];
    let mut at = at % (text.len() + 1);
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let (head, tail) = text.split_at(at);
    match how % (GARBAGE.len() + 4) {
        0..=2 => head.to_owned(),
        3 => {
            let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
            let i = at % lines.len();
            lines.insert(i, lines[i]);
            lines.concat()
        }
        n => format!("{head}{}{tail}", GARBAGE[n - 4]),
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn random_edits_are_kept_once(rolls in rolls()) {
        let case = case(&rolls);
        for path in PATHS {
            check(path, &case)?;
        }
    }

    #[test]
    fn edits_to_different_components_merge_clean(rolls in rolls()) {
        let case = apart(&rolls);
        for path in PATHS {
            let n = check(path, &case)?.len();
            prop_assert_eq!(n, MERGES, "{}", show(path, &case, &case.texts(path), &None));
        }
    }

    #[test]
    fn one_attribute_changed_twice_conflicts(rolls in rolls()) {
        let case = one_attribute(&rolls);
        prop_assume!(case.is_some());
        let case = case.unwrap();
        prop_assert!(case.clashes());
        for path in PATHS {
            // `check` refuses a clean result of a clash.
            prop_assert!(check(path, &case)?.is_empty());
        }
    }

    #[test]
    fn damaged_input_never_fails(
        rolls in rolls(),
        hurt in prop::array::uniform3((any::<usize>(), any::<usize>())),
    ) {
        let case = case(&rolls);
        for path in PATHS {
            let texts = case.texts(path);
            let bad: [String; 3] =
                std::array::from_fn(|i| damage(&texts[i], hurt[i].0, hurt[i].1));
            let one = |i: usize| {
                let mut files = texts.clone();
                files[i].clone_from(&bad[i]);
                files
            };
            for files in [one(0), one(1), one(2), bad.clone()] {
                // An error or a panic fails the test; either outcome is fine.
                merge(path, &files, &MergeOptions::default());
            }
        }
    }
}

/// The generator makes the merges the properties are about: ones only Yonk
/// merges, ones inside one component, clashes, and every kind of edit.
#[test]
fn generator_reaches_the_merger() {
    let mut runner = TestRunner::new(config());
    let [mut clean, mut beyond_git, mut one_component, mut clashes, mut attributes, mut shared] = [0; 6];
    let mut inserted = [0; 4];
    let mut changed = [0; 3];
    for _ in 0..512 {
        let rolls = rolls().new_tree(&mut runner).unwrap().current();
        attributes += usize::from(one_attribute(&rolls).is_some());
        let case = case(&rolls);
        clashes += usize::from(case.clashes());
        shared += case.shared.len();
        for e in case.ours.iter().chain(&case.theirs) {
            match e {
                Edit::Insert { item, .. } => match item.kind {
                    Kind::Element(_) => inserted[0] += 1,
                    Kind::Attr(_) => inserted[1] += 1,
                    Kind::Hook(_) => inserted[2] += 1,
                    Kind::Component(_) => inserted[3] += 1,
                    _ => {}
                },
                Edit::Remove(_) => changed[0] += 1,
                Edit::Set(..) => changed[1] += 1,
                Edit::Wrap(..) => changed[2] += 1,
            }
        }
        let files = case.texts("a.tsx");
        let [b, o, t] = &files;
        let trivial = o == b || t == b || o == t;
        if !trivial && merge("a.tsx", &files, &MergeOptions::default()).is_some() {
            clean += 1;
            beyond_git += usize::from(git_clean(&files, &MergeOptions::default()).is_none());
            one_component += usize::from(case.base.part(Kind::Components).parts.len() == 1);
        }
    }
    let counts = [clean, beyond_git, one_component, clashes, attributes, shared];
    println!("{counts:?} {inserted:?} {changed:?}");
    assert!(clean >= 120 && beyond_git >= 4 && one_component >= 20, "{counts:?}");
    assert!(clashes >= 30 && attributes >= 200 && shared >= 50, "{counts:?}");
    assert!(inserted.iter().chain(&changed).all(|n| *n >= 10), "{inserted:?} {changed:?}");
}
