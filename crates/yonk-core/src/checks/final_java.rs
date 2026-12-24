//! A Java local, parameter or field one side makes `final` while the other
//! adds an assignment to it: the texts merge clean, and the merged code does
//! not compile (bead yonk-dou28).
//!
//! Names are resolved by scope within one version. A write is bad when the
//! innermost binding of its name is `final` and no rule of the language could
//! allow the write there. A name is reported when the merged file has a bad
//! write and base and both sides have none. Every doubt means no finding.
//!
//! Not seen, on purpose:
//!
//! - a write in another file, or through anything but `t` and `this.t`;
//! - a write of a field in a nested or anonymous class, which may inherit a
//!   field of that name, or in a constructor or initializer, which may set a
//!   blank `final`;
//! - a second write of a local declared without a value, as that takes flow
//!   analysis;
//! - a write in a lambda or class to a local around it, which never compiled;
//! - a varargs parameter, a `try` resource and a pattern variable;
//! - a declaration or write split over lines, if its name is on another line
//!   than `final` or the operator.
//!
//! The kind is [`FindingKind::MissingField`], the one for code out of step
//! with a changed declaration: the merge acts on a `BrokenReference` as if the
//! name were gone, and `--fix` on an `ArityMismatch`.

use super::{
    node_field, unwrapped, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS,
    THEIRS,
};
use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// A name with more bindings times writes than this (generated code) is not
/// looked at.
const MAX_LOOKUPS: usize = 1_000_000;
/// The longest write a message quotes, in characters.
const MAX_SNIPPET: usize = 60;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files {
        // A merge that took one side whole added nothing of its own.
        if f.lang.name() != "java"
            || f.src[MERGED] == f.src[OURS]
            || f.src[MERGED] == f.src[THEIRS]
            || !(0..4).all(|v| f.tree_ok(v))
        {
            continue;
        }
        let scans: [OnceCell<Option<Scan>>; 4] = Default::default();
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let other = side.other().version();
            let names = candidates(f.src[BASE], f.src[side.version()], f.src[other]);
            if !names.is_empty() {
                check_side(f, side, &names, &scans, out);
            }
        }
    }
}

/// Report the writes to those of `names` that `side` made `final` in `f`.
/// `scans` holds the versions scanned so far.
fn check_side<'a>(
    f: &FileAnalysis<'a>,
    side: MergeSide,
    names: &BTreeSet<&str>,
    scans: &[OnceCell<Option<Scan<'a>>>; 4],
    out: &mut Vec<Finding>,
) -> Option<()> {
    let get = |v: usize| {
        scans[v]
            .get_or_init(|| Some(scan(&*f.tree(v)?, f.src[v])))
            .as_ref()
    };
    let (base, x) = (get(BASE)?, get(side.version())?);
    for &name in names {
        let (in_base, in_x) = (base.counts(name), x.counts(name));
        if in_x.constant <= in_base.constant || in_x.mutable >= in_base.mutable {
            continue;
        }
        let (y, merged) = (get(side.other().version())?, get(MERGED)?);
        if y.counts(name).mutable < in_base.mutable {
            continue;
        }
        let Some(bad) = merged.bad_writes(name).filter(|bad| !bad.is_empty()) else {
            continue;
        };
        let sound = |s: &Scan| s.bad_writes(name).is_some_and(|bad| bad.is_empty());
        if ![base, x, y].into_iter().all(sound) {
            continue;
        }
        let count = |s: &Scan, text: &str| {
            let same = |w: &&Write| w.name == name && w.text == text;
            s.writes.iter().filter(same).count()
        };
        let Some(write) = bad
            .into_iter()
            .find(|w| count(y, w.text) > count(base, w.text))
        else {
            continue;
        };
        out.push(Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: name.to_string(),
            side: Some(side),
            message: format!(
                "{} made `{name}` final, but {} added `{}`",
                side.name(),
                side.other().name(),
                snippet(write.text)
            ),
        });
    }
    Some(())
}

/// The words that may be a name `side` made `final` and `other` added a write
/// of. Reads only the text, so that a merge without such a change costs no
/// parse and no walk.
fn candidates<'a>(base: &'a str, side: &'a str, other: &'a str) -> BTreeSet<&'a str> {
    let mut names = BTreeSet::new();
    if side == base || other == base || !side.contains("final") {
        return names;
    }
    let lines = changed_lines(base, side);
    let added = lines.iter().filter(|(_, n)| **n > 0).map(|(line, _)| *line);
    for line in added.filter(|line| words(line).any(|w| w == "final")) {
        names.extend(words(line));
    }
    let removed = lines.iter().filter(|(_, n)| **n < 0).map(|(line, _)| *line);
    keep_words_of(&mut names, removed);
    if names.is_empty() {
        return names;
    }
    let lines = changed_lines(base, other);
    let added = lines.iter().filter(|(_, n)| **n > 0).map(|(line, _)| *line);
    let writes = added.filter(|line| ["=", "++", "--"].iter().any(|op| line.contains(op)));
    keep_words_of(&mut names, writes);
    names
}

/// How much more often `side` has each line than `base`, whatever its indent.
fn changed_lines<'a>(base: &'a str, side: &'a str) -> HashMap<&'a str, isize> {
    let mut lines = HashMap::new();
    for (text, step) in [(base, -1), (side, 1)] {
        for line in text.lines() {
            *lines.entry(line.trim()).or_insert(0) += step;
        }
    }
    lines
}

/// Drop the `names` that are in none of `lines`.
fn keep_words_of<'a>(names: &mut BTreeSet<&'a str>, lines: impl Iterator<Item = &'a str>) {
    if !names.is_empty() {
        let found: BTreeSet<&str> = lines.flat_map(words).collect();
        names.retain(|name| found.contains(name));
    }
}

/// The names and keywords in `line`, but no numbers.
fn words(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .filter(|w| !w.is_empty() && !w.starts_with(|c: char| c.is_ascii_digit()))
}

/// A write as a message shows it: on one line, and cut if it is long.
fn snippet(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(MAX_SNIPPET) {
        Some((end, _)) => format!("{}...", line.get(..end).unwrap_or_default()),
        None => line,
    }
}

/// How a name is bound.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `final`, with a value from the start.
    Final,
    /// `final`, to be assigned once later.
    BlankFinal,
    Mutable,
    /// A record component, an enum constant, a pattern variable or the like.
    Other,
}

struct Binding<'a> {
    name: &'a str,
    /// The code the name is bound in.
    range: Range<usize>,
    field: bool,
    kind: Kind,
}

/// How many bindings of a name a version has.
struct Counts {
    constant: usize,
    mutable: usize,
}

/// An assignment to `t` or `this.t`.
struct Write<'a> {
    name: &'a str,
    at: usize,
    /// The whole expression.
    text: &'a str,
    via_this: bool,
    /// The body of the innermost class around it.
    class: Option<Range<usize>>,
    /// It is in a method of that class, not in a constructor or initializer.
    in_method: bool,
    /// Where the innermost lambda or class body around it starts: it can't
    /// assign a local declared before that.
    barrier: usize,
}

/// What one version binds and writes.
#[derive(Default)]
struct Scan<'a> {
    bindings: Vec<Binding<'a>>,
    writes: Vec<Write<'a>>,
}

impl<'a> Scan<'a> {
    fn counts(&self, name: &str) -> Counts {
        let count = |kinds: &[Kind]| {
            let same = |b: &&Binding| b.name == name && kinds.contains(&b.kind);
            self.bindings.iter().filter(same).count()
        };
        Counts {
            constant: count(&[Kind::Final, Kind::BlankFinal]),
            mutable: count(&[Kind::Mutable]),
        }
    }

    /// The writes of `name` that surely hit a `final`, in order; `None` if
    /// there is too much to look up.
    fn bad_writes(&self, name: &str) -> Option<Vec<&Write<'a>>> {
        let bindings: Vec<&Binding> = self.bindings.iter().filter(|b| b.name == name).collect();
        let writes: Vec<&Write> = self.writes.iter().filter(|w| w.name == name).collect();
        if bindings.len().saturating_mul(writes.len()) > MAX_LOOKUPS {
            return None;
        }
        let bad = |w: &&Write| {
            let own_field = |b: &Binding| b.field && w.class.as_ref() == Some(&b.range);
            // Scopes nest, so the smallest one around the write is innermost.
            let around = || {
                bindings
                    .iter()
                    .filter(|b| b.range.contains(&w.at) && (!w.via_this || own_field(b)))
            };
            let Some(inner) = around().map(|b| b.range.len()).min() else {
                return false;
            };
            let mut bound = around().filter(|b| b.range.len() == inner);
            let (Some(b), None) = (bound.next(), bound.next()) else {
                return false;
            };
            match b.kind {
                Kind::Final | Kind::BlankFinal if b.field => own_field(b) && w.in_method,
                Kind::Final => w.barrier <= b.range.start,
                _ => false,
            }
        };
        Some(writes.into_iter().filter(bad).collect())
    }

    /// Bind the name at `node`, if it is one (`_` is not).
    fn bind(&mut self, node: Option<Node>, src: &'a str, range: &Range<usize>, kind: Kind) {
        self.bind_as(node, src, range, kind, false);
    }

    fn bind_as(
        &mut self,
        node: Option<Node>,
        src: &'a str,
        range: &Range<usize>,
        kind: Kind,
        field: bool,
    ) {
        let node = node.filter(|n| n.kind() == "identifier");
        if let Some(name) = node.and_then(|n| src.get(n.byte_range())) {
            self.bindings.push(Binding {
                name,
                range: range.clone(),
                field,
                kind,
            });
        }
    }

    /// Bind the parameters of `owner`: a method, constructor, lambda or record.
    fn bind_parameters(&mut self, owner: Node, src: &'a str) {
        let Some(list) = owner.child_by_field_name("parameters") else {
            return;
        };
        let range = owner.byte_range();
        // A lambda's `t -> ..`.
        self.bind(Some(list), src, &range, Kind::Other);
        let mut c = list.walk();
        for p in list.named_children(&mut c) {
            match p.kind() {
                "formal_parameter" => {
                    let kind = if owner.kind() == "record_declaration" {
                        Kind::Other
                    } else {
                        declared(p)
                    };
                    self.bind(p.child_by_field_name("name"), src, &range, kind);
                }
                "spread_parameter" => {
                    let mut c = p.walk();
                    for d in p.named_children(&mut c) {
                        self.bind(d.child_by_field_name("name"), src, &range, Kind::Other);
                    }
                }
                // A lambda's `(t, u) -> ..`.
                _ => self.bind(Some(p), src, &range, Kind::Other),
            }
        }
    }

    /// Note that the expression `node` writes `target`.
    fn write(&mut self, node: Node, target: Option<Node>, src: &'a str, frames: &Frames) {
        let Some(target) = target.map(unwrapped) else {
            return;
        };
        let (name, via_this) = match target.kind() {
            "identifier" => (src.get(target.byte_range()), false),
            "field_access" => {
                let object = target.child_by_field_name("object");
                if object.map(|o| o.kind()) != Some("this") {
                    return;
                }
                (node_field(target, "field", src), true)
            }
            _ => return,
        };
        let (Some(name), Some(text)) = (name, src.get(node.byte_range())) else {
            return;
        };
        self.writes.push(Write {
            name,
            at: target.start_byte(),
            text,
            via_this,
            class: frames.class(),
            in_method: frames.in_method(),
            barrier: frames.barrier(),
        });
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Frame {
    /// The body of a class, interface, enum or annotation.
    Class,
    Method,
    Constructor,
    Lambda,
    Block,
}

impl Frame {
    fn of(kind: &str) -> Option<Self> {
        Some(match kind {
            "class_body" | "enum_body" | "interface_body" | "annotation_type_body" => Frame::Class,
            "method_declaration" => Frame::Method,
            "constructor_declaration" | "compact_constructor_declaration" => Frame::Constructor,
            "lambda_expression" => Frame::Lambda,
            "block"
            | "constructor_body"
            | "switch_block"
            | "switch_rule"
            | "for_statement"
            | "enhanced_for_statement"
            | "try_with_resources_statement"
            | "catch_clause"
            | "record_declaration" => Frame::Block,
            _ => return None,
        })
    }
}

/// The scopes around the node a walk is at.
#[derive(Default)]
struct Frames(Vec<(Range<usize>, Frame)>);

impl Frames {
    fn innermost(&self, want: impl Fn(Frame) -> bool) -> Option<Range<usize>> {
        let found = self.0.iter().rev().find(|(_, frame)| want(*frame));
        found.map(|(range, _)| range.clone())
    }

    fn class(&self) -> Option<Range<usize>> {
        self.innermost(|f| f == Frame::Class)
    }

    /// The method, constructor or lambda around it, else the class body.
    fn callable(&self) -> Option<Range<usize>> {
        self.innermost(|f| f != Frame::Block)
    }

    fn in_method(&self) -> bool {
        let inner = self.0.iter().rev().map(|(_, frame)| *frame);
        inner
            .take_while(|f| *f != Frame::Class)
            .any(|f| f == Frame::Method)
    }

    fn barrier(&self) -> usize {
        self.innermost(|f| matches!(f, Frame::Lambda | Frame::Class))
            .map_or(0, |range| range.start)
    }
}

/// Everything `tree` binds and writes.
fn scan<'a>(tree: &Tree, src: &'a str) -> Scan<'a> {
    let mut out = Scan::default();
    let mut frames = Frames::default();
    walk(tree, |node| {
        if !node.is_named() {
            return;
        }
        let start = node.start_byte();
        while frames.0.last().is_some_and(|(r, _)| r.end <= start) {
            frames.0.pop();
        }
        let frame = Frame::of(node.kind());
        if let Some(frame) = frame {
            frames.0.push((node.byte_range(), frame));
        }
        let name = || node.child_by_field_name("name");
        let mut c = node.walk();
        match node.kind() {
            "method_declaration"
            | "constructor_declaration"
            | "lambda_expression"
            | "record_declaration" => out.bind_parameters(node, src),
            "local_variable_declaration" => {
                let Some(scope) = frames.innermost(|_| true) else {
                    return;
                };
                // Lombok's `val` is final without the word.
                let val = matches!(node_field(node, "type", src), Some("val" | "lombok.val"));
                for d in node.children_by_field_name("declarator", &mut c) {
                    let kind = match declared(node) {
                        _ if val => Kind::Other,
                        Kind::Final if d.child_by_field_name("value").is_none() => Kind::BlankFinal,
                        kind => kind,
                    };
                    let range = d.start_byte()..scope.end;
                    out.bind(d.child_by_field_name("name"), src, &range, kind);
                }
            }
            "field_declaration" | "constant_declaration" => {
                let Some(class) = frames.class() else {
                    return;
                };
                let kind = match node.kind() {
                    "field_declaration" => declared(node),
                    _ => Kind::Other,
                };
                for d in node.children_by_field_name("declarator", &mut c) {
                    out.bind_as(d.child_by_field_name("name"), src, &class, kind, true);
                }
            }
            "enum_constant" => {
                if let Some(class) = frames.class() {
                    out.bind_as(name(), src, &class, Kind::Other, true);
                }
            }
            "enhanced_for_statement" => {
                out.bind(name(), src, &node.byte_range(), declared(node));
            }
            "catch_formal_parameter" | "resource" => {
                if let Some(scope) = frames.innermost(|_| true) {
                    out.bind(name(), src, &scope, Kind::Other);
                }
            }
            "instanceof_expression" => {
                if let Some(scope) = frames.callable() {
                    out.bind(name(), src, &scope, Kind::Other);
                }
            }
            "type_pattern" | "record_pattern_component" => {
                if let Some(scope) = frames.callable() {
                    for n in node.named_children(&mut c) {
                        out.bind(Some(n), src, &scope, Kind::Other);
                    }
                }
            }
            "assignment_expression" => {
                out.write(node, node.child_by_field_name("left"), src, &frames);
            }
            "update_expression" => out.write(node, node.named_child(0), src, &frames),
            _ => {}
        }
    });
    out
}

/// Whether the declaration `node` has the modifier `final`. An annotation in
/// its modifiers may contain the word, so the text is not searched.
fn declared(node: Node) -> Kind {
    let mut c = node.walk();
    let modifiers = node.children(&mut c).find(|n| n.kind() == "modifiers");
    let is_final = modifiers.is_some_and(|m| {
        let mut c = m.walk();
        let found = m.children(&mut c).any(|n| n.kind() == "final");
        found
    });
    if is_final {
        Kind::Final
    } else {
        Kind::Mutable
    }
}

#[cfg(test)]
mod tests {
    use super::{candidates, snippet};

    /// Without such a change nothing is parsed or walked.
    #[test]
    fn only_a_new_final_and_a_new_write_of_one_name_pass_the_text_gate() {
        let base = "int t = n;\nf();\n";
        let made = "final int t = n;\nf();\n";
        let wrote = "int t = n;\nf();\nt += 1;\n";
        for (base, side, other, want) in [
            (base, made, wrote, &["t"][..]),
            (base, made, "int t = n;\nf();\nt++;\n", &["t"]),
            (base, made, "int t = n;\nf();\n--t;\n", &["t"]),
            (
                "int é = n;\n",
                "final int é = n;\n",
                "int é = n;\né = 1;\n",
                &["é"],
            ),
            // Neither side, or only one, changed anything.
            (base, base, wrote, &[]),
            (base, made, base, &[]),
            // No `final`.
            (base, "int t = 2;\nf();\n", wrote, &[]),
            // A brand-new declaration.
            (base, "int t = n;\nf();\nfinal int t = 3;\n", wrote, &[]),
            // A new indent.
            (
                "final int t = n;\n",
                "  final int t = n;\n",
                "final int t = n;\nt = 1;\n",
                &[],
            ),
            // `final` removed.
            (made, base, "final int t = n;\nf();\nt = 1;\n", &[]),
            // Not the word.
            (base, "int t = finalize();\nf();\n", wrote, &[]),
            (base, "int t = éfinal;\nf();\n", wrote, &[]),
            // No write, or of another name or a number.
            (base, made, "int t = n;\nf();\ng(t);\n", &[]),
            (base, made, "int t = n;\nf();\ntt = 1;\n", &[]),
            (
                "int t = 1;\n",
                "final int t = 1;\n",
                "int t = 1;\nu = 1;\n",
                &[],
            ),
        ] {
            let found: Vec<&str> = candidates(base, side, other).into_iter().collect();
            assert_eq!(found, want, "{base:?} -> {side:?} and {other:?}");
        }
    }

    #[test]
    fn a_snippet_is_one_short_line() {
        assert_eq!(snippet("a  =\n\tb"), "a = b");
        assert_eq!(snippet(&"é".repeat(60)), "é".repeat(60));
        assert_eq!(snippet(&"é".repeat(61)), format!("{}...", "é".repeat(60)));
    }
}
