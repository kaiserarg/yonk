//! `yonk outline <path>... [--rev <rev>] [--json]`: list a file's entities
//! (kind, name, line range) in a few tokens, so an agent reads only the lines
//! it needs instead of the whole file. Bead yonk-5ns.10.
//!
//! Each file is parsed once with the existing language packs
//! ([`yonk_core::parse::parse_entities`]). Class members are listed indented
//! under their class; a class's range covers its members and closing brace.
//! Files in an unsupported language, or that don't parse, get one line saying
//! so with their line count.
//!
//! The loading and line-range helpers ([`load`], [`outline`], [`Item`]) are
//! shared with `yonk show`.

use std::path::Path;
use std::process::{Command, ExitCode};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::parse::{parse_entities, ParseError};
use yonk_core::{Entity, EntityKind, Language};

#[derive(Args, Debug)]
pub struct OutlineArgs {
    /// Files to outline.
    #[arg(required = true)]
    pub paths: Vec<String>,
    /// Read the files at this git revision instead of the working tree.
    #[arg(long)]
    pub rev: Option<String>,
    /// Print the outline as JSON.
    #[arg(long)]
    pub json: bool,
}

pub fn run(args: OutlineArgs) -> Result<ExitCode> {
    let (out, git_bytes) = output_and_git_bytes(&args)?;
    print!("{out}");
    crate::stats_cmd::record_view("outline", out.len(), git_bytes);
    Ok(ExitCode::SUCCESS)
}

/// What `yonk outline` prints (shared with the MCP `yonk_outline` tool).
pub(crate) fn output(args: &OutlineArgs) -> Result<String> {
    output_and_git_bytes(args).map(|(out, _)| out)
}

/// [`output`], plus what reading the files whole would have printed (the
/// tokens-saved meter's git equivalent).
fn output_and_git_bytes(args: &OutlineArgs) -> Result<(String, u64)> {
    let mut files = Vec::with_capacity(args.paths.len());
    let mut git_bytes = 0;
    for path in &args.paths {
        let src = load(path, args.rev.as_deref())?;
        git_bytes += yonk_core::stats::git_file_bytes(&src);
        let outline = outline(Language::from_path(Path::new(path)), &src);
        files.push((path.as_str(), outline));
    }
    let out = render_files(args, &files);
    Ok((out, git_bytes))
}

fn render_files(args: &OutlineArgs, files: &[(&str, Outline)]) -> String {
    if args.json {
        let files: Vec<Value> = files.iter().map(|(p, o)| o.to_json(p)).collect();
        format!(
            "{}\n",
            crate::json_out::stamp("outline", json!({ "files": files }))
        )
    } else {
        let many = files.len() > 1;
        let mut out = String::new();
        for (path, o) in files {
            o.render(path, many, &mut out);
        }
        out
    }
}

/// Read `path` from the working tree, or at `rev` from git. A relative path
/// is relative to the current directory in both cases.
pub(crate) fn load(path: &str, rev: Option<&str>) -> Result<String> {
    let Some(rev) = rev else {
        return std::fs::read_to_string(path).with_context(|| format!("reading {path}"));
    };
    let spec = if Path::new(path).is_absolute() {
        let top = git(&["rev-parse", "--show-toplevel"]).context("not inside a git repository")?;
        let top = Path::new(top.trim())
            .canonicalize()
            .unwrap_or_else(|_| top.trim().into());
        let abs = Path::new(path);
        let parent = abs.parent().unwrap_or(abs);
        let abs = match (parent.canonicalize(), abs.file_name()) {
            (Ok(dir), Some(name)) => dir.join(name),
            _ => abs.to_path_buf(),
        };
        let rel = abs
            .strip_prefix(&top)
            .with_context(|| format!("{path} is outside the repository"))?;
        format!("{rev}:{}", rel.to_string_lossy().replace('\\', "/"))
    } else {
        format!("{rev}:./{}", path.replace('\\', "/"))
    };
    git(&["show", &spec]).with_context(|| format!("reading {path} at {rev}"))
}

fn git(args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .args(args)
        .output()
        .context("running git")?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    String::from_utf8(out.stdout).context("file is not UTF-8")
}

/// One named entity with its line range (1-based, inclusive).
#[derive(Debug, Clone)]
pub(crate) struct Item {
    pub kind: EntityKind,
    /// What `outline`, `find` and `show` print as its kind: [`kind_label`],
    /// or the language's finer label (`interface`, `enum` for a TypeScript
    /// type keyed as a class, `field` or `member` for its members; see
    /// [`Language::container_label`] and [`Language::member_label`]).
    pub label: &'static str,
    /// Full entity name, as the merge engine keys it (`Counter.inc`).
    pub name: String,
    /// Display name: the member part for class members (`inc`).
    pub short: String,
    /// `name` as `outline`, `find` and `show` print it: the key, or the
    /// language's readable form ([`Language::display_name`]: a TS/JS test
    /// suite or case with its key's escapes undone). `show` accepts both.
    pub display: String,
    /// `short` printed the same way.
    pub display_short: String,
    pub start: usize,
    pub end: usize,
    /// Byte range of the lines `start..=end`.
    pub bytes: std::ops::Range<usize>,
    /// Class members, in source order.
    pub members: Vec<Item>,
}

/// A file's outline.
#[derive(Debug)]
pub(crate) enum Outline {
    Entities {
        lang: Language,
        lines: usize,
        items: Vec<Item>,
    },
    Unsupported {
        lines: usize,
    },
    Unparsed {
        lang: Language,
        lines: usize,
        error: String,
    },
}

/// Outline `src`, written in `lang` (`None`: unsupported). Parses once.
pub(crate) fn outline(lang: Option<Language>, src: &str) -> Outline {
    let index = LineIndex::new(src);
    let lines = index.count;
    let Some(lang) = lang else {
        return Outline::Unsupported { lines };
    };
    match parse_entities(lang, src) {
        Ok(entities) => Outline::Entities {
            lang,
            lines,
            items: items(lang, &entities, src, &index),
        },
        Err(err) => {
            let error = match err {
                ParseError::Syntax { offset, .. } => {
                    format!("syntax error at line {}", index.line_of(offset))
                }
                other => other.to_string(),
            };
            Outline::Unparsed { lang, lines, error }
        }
    }
}

impl Outline {
    fn render(&self, path: &str, header: bool, out: &mut String) {
        use std::fmt::Write;
        match self {
            Outline::Entities { items, .. } => {
                if header {
                    let _ = writeln!(out, "# {path}");
                }
                for item in items {
                    let _ = writeln!(out, "{}", line(item));
                    for m in &item.members {
                        let _ = writeln!(out, "  {}", line(m));
                    }
                }
            }
            Outline::Unsupported { lines } => {
                let _ = writeln!(
                    out,
                    "{path}: unsupported language, {lines} lines (no outline)"
                );
            }
            Outline::Unparsed { error, lines, .. } => {
                let _ = writeln!(out, "{path}: {error}, {lines} lines (no outline)");
            }
        }
    }

    fn to_json(&self, path: &str) -> Value {
        match self {
            Outline::Entities { lang, lines, items } => json!({
                "path": path,
                "language": lang.name(),
                "lines": lines,
                "entities": items.iter().map(item_json).collect::<Vec<_>>(),
            }),
            Outline::Unsupported { lines } => json!({
                "path": path,
                "language": null,
                "lines": lines,
                "error": "unsupported language",
                "entities": [],
            }),
            Outline::Unparsed { lang, lines, error } => json!({
                "path": path,
                "language": lang.name(),
                "lines": lines,
                "error": error,
                "entities": [],
            }),
        }
    }
}

fn line(item: &Item) -> String {
    if item.kind == EntityKind::Import {
        format!("imports {}-{}", item.start, item.end)
    } else {
        format!(
            "{} {} {}-{}",
            item.label, item.display_short, item.start, item.end
        )
    }
}

fn item_json(item: &Item) -> Value {
    let mut v = json!({
        "kind": item.label,
        "name": item.name,
        "start": item.start,
        "end": item.end,
    });
    if item.display != item.name {
        v["display"] = json!(item.display);
    }
    if !item.members.is_empty() {
        v["members"] = Value::Array(item.members.iter().map(item_json).collect());
    }
    v
}

pub(crate) fn kind_label(kind: EntityKind) -> &'static str {
    match kind {
        EntityKind::Function => "fn",
        EntityKind::Class => "class",
        EntityKind::Method => "method",
        EntityKind::Type => "type",
        EntityKind::Constant => "const",
        EntityKind::Import => "import",
        EntityKind::Statement => "stmt",
        EntityKind::Interstitial => "other",
    }
}

/// Group the tiled entities into items: interstitials dropped, `Method`
/// entities named `<Class>.<member>` right after their class nested in it.
fn items(lang: Language, entities: &[Entity], src: &str, index: &LineIndex) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    // Index into `out` of the class whose members may still follow.
    let mut open: Option<usize> = None;
    // Braces the open Rust container's header left open.
    let mut open_braces = 0;
    // Braces the last member's header left open (a method split into arms).
    let mut member_braces = 0;
    for (i, e) in entities.iter().enumerate() {
        match e.kind {
            EntityKind::Interstitial => continue,
            EntityKind::Method => {
                if let Some(c) = open {
                    let class = &mut out[c];
                    if let Some(short) = e
                        .name
                        .strip_prefix(class.name.as_str())
                        .and_then(|rest| rest.strip_prefix('.'))
                    {
                        let mut member = item(lang, e, short, src, index);
                        if let Some(label) = src
                            .get(e.span.clone())
                            .and_then(|t| lang.member_label(class.label, t))
                        {
                            member.label = label;
                            display(lang, &mut member);
                        }
                        if class.label == "suite" {
                            // A split suite's closers come after its last
                            // member: close each enclosing nested suite, then
                            // the suite itself.
                            let mut levels: Vec<usize> = (0..class.members.len())
                                .filter(|&k| {
                                    short
                                        .strip_prefix(class.members[k].short.as_str())
                                        .is_some_and(|rest| rest.starts_with('.'))
                                })
                                .collect();
                            levels
                                .sort_by_key(|&k| std::cmp::Reverse(class.members[k].short.len()));
                            let ends = suite_closers(entities.get(i + 1), src, levels.len() + 1);
                            for (j, end) in ends.into_iter().enumerate() {
                                match levels.get(j) {
                                    Some(&k) => extend(&mut class.members[k], end, src, index),
                                    None => extend(class, end, src, index),
                                }
                            }
                            class.members.push(member);
                            extend(class, e.span.end, src, index);
                            continue;
                        }
                        // An arm of a method's match (`run.Cmd::A`): the
                        // method's range runs to its own closing brace.
                        if let Some(method) = class.members.iter_mut().rev().find(|m| {
                            short
                                .strip_prefix(m.short.as_str())
                                .is_some_and(|rest| rest.starts_with('.'))
                        }) {
                            let end = balanced_close(member_braces, entities.get(i + 1), src)
                                .unwrap_or(e.span.end)
                                .max(e.span.end);
                            extend(method, end, src, index);
                        } else {
                            member_braces = src.get(e.span.clone()).map_or(0, depth);
                        }
                        class.members.push(member);
                        let end = match class.kind {
                            EntityKind::Class => closing_brace(entities.get(i + 1), src),
                            // A Rust enum or struct (variants, fields) or a
                            // function (its match's arms): up to the brace
                            // that closes the header's last open one.
                            _ => balanced_close(open_braces, entities.get(i + 1), src),
                        }
                        .unwrap_or(e.span.end)
                        .max(e.span.end);
                        extend(class, end, src, index);
                        continue;
                    }
                }
                open = None;
                out.push(item(lang, e, &e.name, src, index));
            }
            EntityKind::Class => {
                let mut class = item(lang, e, &e.name, src, index);
                if let Some(end) = closing_brace(entities.get(i + 1), src) {
                    extend(&mut class, end, src, index);
                }
                out.push(class);
                open = Some(out.len() - 1);
            }
            // A Go struct or interface split into members (`T.x`), up to
            // its closing brace (`T }`).
            EntityKind::Type if go_member(open.and_then(|c| out.get(c)), &e.name).is_some() => {
                let Some(class) = open.and_then(|c| out.get_mut(c)) else {
                    continue;
                };
                if let Some(Some(short)) = go_member(Some(class), &e.name) {
                    let member = item(lang, e, short, src, index);
                    class.members.push(member);
                } else {
                    open = None;
                }
                extend(class, e.span.end, src, index);
            }
            kind => {
                // A Rust enum, struct or function split into members (its
                // variants, fields, or a match's arms) leaves braces open.
                open_braces = src.get(e.span.clone()).map_or(0, depth);
                let container = matches!(kind, EntityKind::Type | EntityKind::Function);
                out.push(item(lang, e, &e.name, src, index));
                open = (container && open_braces > 0).then(|| out.len() - 1);
            }
        }
    }
    out
}

/// Whether `name` is a member (`Some(Some(member))`) or the closing brace
/// (`Some(None)`) of the Go struct or interface `open`, split as `T`,
/// `T.member`... `T }`.
fn go_member<'a>(open: Option<&Item>, name: &'a str) -> Option<Option<&'a str>> {
    let open = open.filter(|o| o.kind == EntityKind::Type)?;
    match name.strip_prefix(open.name.as_str())? {
        " }" => Some(None),
        rest => rest.strip_prefix('.').map(Some),
    }
}

/// Opening minus closing braces in `t`.
fn depth(t: &str) -> i64 {
    t.bytes().fold(0, |d, b| match b {
        b'{' => d + 1,
        b'}' => d - 1,
        _ => d,
    })
}

/// The end of the line in `next` (an interstitial) where the `open` braces
/// a container's header left open close again. `None` if they don't.
fn balanced_close(mut open: i64, next: Option<&Entity>, src: &str) -> Option<usize> {
    let next = next.filter(|n| n.kind == EntityKind::Interstitial)?;
    let text = src.get(next.span.clone())?;
    let mut pos = next.span.start;
    for l in text.split_inclusive('\n') {
        open += depth(l);
        pos += l.len();
        if open <= 0 {
            return Some(pos);
        }
    }
    None
}

/// Whether `t` is a non-empty line of only closers and separators.
fn closer_only(t: &str) -> bool {
    let t = t.trim();
    !t.is_empty() && t.chars().all(|c| "})];, \t".contains(c))
}

/// Line ends of the first `levels` closing braces in the interstitial `next`,
/// innermost first. Stops at the first line that is not only closers.
fn suite_closers(next: Option<&Entity>, src: &str, levels: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let Some(next) = next.filter(|n| n.kind == EntityKind::Interstitial) else {
        return out;
    };
    let Some(text) = src.get(next.span.clone()) else {
        return out;
    };
    let mut pos = next.span.start;
    for l in text.split_inclusive('\n') {
        pos += l.len();
        let t = l.trim();
        if t.is_empty() {
            continue;
        }
        if !closer_only(t) {
            break;
        }
        for _ in t.bytes().filter(|&b| b == b'}') {
            if out.len() < levels {
                out.push(pos);
            }
        }
        if out.len() >= levels {
            break;
        }
    }
    out
}

/// The end of the first non-blank line of `next` when it is an interstitial
/// starting with `}`: the class's closing brace.
fn closing_brace(next: Option<&Entity>, src: &str) -> Option<usize> {
    let next = next.filter(|n| n.kind == EntityKind::Interstitial)?;
    let text = src.get(next.span.clone())?;
    let mut pos = next.span.start;
    for l in text.split_inclusive('\n') {
        let t = l.trim();
        if t.is_empty() {
            pos += l.len();
            continue;
        }
        return t.starts_with('}').then_some(pos + l.len());
    }
    None
}

fn extend(item: &mut Item, end: usize, src: &str, index: &LineIndex) {
    let (_, last) = trimmed_lines(item.bytes.start, end, src, index);
    if last > item.end {
        item.end = last;
        item.bytes.end = index.line_end(last, src);
    }
}

fn item(lang: Language, e: &Entity, short: &str, src: &str, index: &LineIndex) -> Item {
    let (start, end) = trimmed_lines(e.span.start, e.span.end, src, index);
    let text = src.get(e.span.clone()).unwrap_or("");
    let mut item = Item {
        kind: e.kind,
        label: lang
            .container_label(e.kind, text)
            .unwrap_or_else(|| kind_label(e.kind)),
        name: e.name.clone(),
        short: short.to_string(),
        display: String::new(),
        display_short: String::new(),
        start,
        end,
        bytes: index.line_start(start)..index.line_end(end, src),
        members: Vec::new(),
    };
    display(lang, &mut item);
    item
}

/// Set `item`'s display names from its key and label
/// ([`Language::display_name`]).
fn display(lang: Language, item: &mut Item) {
    let show = |key: &str| {
        lang.display_name(item.label, key)
            .unwrap_or_else(|| key.to_string())
    };
    item.display = show(&item.name);
    item.display_short = show(&item.short);
}

/// First and last line of `start..end` with surrounding blank lines dropped.
fn trimmed_lines(start: usize, end: usize, src: &str, index: &LineIndex) -> (usize, usize) {
    let text = src.get(start..end).unwrap_or("");
    let lead = text.len() - text.trim_start().len();
    let trail = text.len() - text.trim_end().len();
    if lead == text.len() {
        let l = index.line_of(start);
        return (l, l);
    }
    let first = index.line_of(start + lead);
    let last = index.line_of(end - trail - 1);
    (first, last)
}

/// Byte offsets of line starts, for offset-to-line lookups.
struct LineIndex {
    starts: Vec<usize>,
    count: usize,
}

impl LineIndex {
    fn new(src: &str) -> Self {
        let mut starts = vec![0];
        starts.extend(src.match_indices('\n').map(|(i, _)| i + 1));
        let count = if src.is_empty() {
            0
        } else if src.ends_with('\n') {
            starts.len() - 1
        } else {
            starts.len()
        };
        LineIndex { starts, count }
    }

    /// 1-based line holding byte `offset`.
    fn line_of(&self, offset: usize) -> usize {
        self.starts.partition_point(|&s| s <= offset).max(1)
    }

    fn line_start(&self, line: usize) -> usize {
        self.starts.get(line - 1).copied().unwrap_or(0)
    }

    /// Byte just past line `line`, its newline included.
    fn line_end(&self, line: usize, src: &str) -> usize {
        self.starts.get(line).copied().unwrap_or(src.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(path: &str, src: &str) -> String {
        let mut out = String::new();
        outline(Language::from_path(Path::new(path)), src).render(path, false, &mut out);
        out
    }

    #[test]
    fn split_suite_reaches_own_closer() {
        let src = "describe('res', function(){\n  it('a', function(){\n  })\n  describe('inner', function(){\n    it('b', function(){\n    })\n  })\n})\n";
        for path in ["a.js", "a.ts"] {
            assert_eq!(
                render(path, src),
                "suite describe('res') 1-8\n  case it('a') 2-3\n  suite describe('inner') 4-7\n  case describe('inner').it('b') 5-6\n",
                "{path}"
            );
            let Outline::Entities { items, .. } =
                outline(Language::from_path(Path::new(path)), src)
            else {
                panic!("no outline");
            };
            assert_eq!(&src[items[0].bytes.clone()], src);
        }
    }

    #[test]
    fn split_suite_three_levels_and_odd_closers() {
        let src = "describe('a', function(){\n  describe('b', function(){\n    describe('c', function(){\n      it('d', function(){\n      });\n    });\n\n  });\n});\n";
        for path in ["a.js", "a.ts"] {
            let out = render(path, src);
            assert!(out.starts_with("suite describe('a') 1-9\n"), "{out}");
            assert!(out.contains("suite describe('b') 2-8\n"), "{out}");
            assert!(
                out.contains("suite describe('b').describe('c') 3-6\n"),
                "{out}"
            );
        }
        // Two closers on one line: both levels end on that line.
        let text = "  }) })\n})\n";
        let inter = Entity {
            kind: EntityKind::Interstitial,
            name: String::new(),
            span: 0..text.len(),
        };
        assert_eq!(suite_closers(Some(&inter), text, 3), [8, 8, 11]);
        assert_eq!(suite_closers(Some(&inter), text, 1), [8]);
        // A non-closer line stops the walk.
        let text = "  })\n  // c\n})\n";
        let inter = Entity {
            span: 0..text.len(),
            ..inter
        };
        assert_eq!(suite_closers(Some(&inter), text, 2), [5]);
        // A comment between closers: no level extended past it.
        let src = "describe('a', function(){\n  describe('b', function(){\n    it('d', function(){\n    })\n  })\n  // c\n})\n";
        let out = render("a.js", src);
        assert!(out.contains("suite describe('b') 2-5\n"), "{out}");
    }

    #[test]
    fn ts_class_range_covers_members_and_brace() {
        let src = "import { x } from \"x\";\n\nexport class A {\n  f = 1;\n\n  m() {\n    return x;\n  }\n}\n\nfunction g() {}\n";
        assert_eq!(
            render("a.ts", src),
            "imports 1-1\nclass A 3-9\n  method f 4-4\n  method m 6-8\nfn g 11-11\n"
        );
    }

    /// TypeScript interfaces, enums and object aliases are labelled by their
    /// keyword, split into members or not; a class stays a `class`.
    #[test]
    fn ts_interfaces_and_enums_get_their_own_label() {
        let src = "export interface Shape {\n  w: number;\n  area(): number;\n}\n\ninterface Tag { id: string }\n\nenum Color {\n  Red = 1,\n}\n\ntype P = {\n  x: number;\n};\n\nclass C {\n  f = 1;\n}\n";
        // Their members too: `field`, `method` or (enum) `member`; class
        // members stay `method`.
        assert_eq!(
            render("a.ts", src),
            "interface Shape 1-4\n  field w 2-2\n  method area 3-3\n\
             interface Tag 6-6\n\
             enum Color 8-10\n  member Red 9-9\n\
             type P 12-14\n  field x 13-13\n\
             class C 16-18\n  method f 17-17\n"
        );
        let Outline::Entities { items, .. } = outline(Some(Language::TypeScript), src) else {
            panic!("no outline");
        };
        let json: Vec<_> = items.iter().map(|i| item_json(i)["kind"].clone()).collect();
        assert_eq!(json, ["interface", "interface", "enum", "type", "class"]);
        let members: Vec<_> = items[0]
            .members
            .iter()
            .map(|m| item_json(m)["kind"].clone())
            .collect();
        assert_eq!(members, ["field", "method"]);
        // The merge's kind is untouched: a split interface is still a class,
        // its members still methods.
        assert_eq!(items[0].kind, EntityKind::Class);
        assert_eq!(items[0].members[0].kind, EntityKind::Method);
        assert_eq!(items[2].members[0].kind, EntityKind::Method);
    }

    /// A TS/JS test suite split into its cases is a `suite`, its members
    /// `suite` or `case`, with their names unescaped; the JSON keeps the
    /// key and adds the display name. A suite kept whole stays a `stmt`.
    #[test]
    fn test_suites_and_cases_get_their_own_label() {
        let src = "describe('res', function(){\n  describe('.send(body)', function(){\n    it('a/b', function(){\n      x();\n    })\n  })\n\n  it.only('works', () => {\n    ok();\n  })\n})\n\ndescribe('x', function(){\n  before(f);\n})\n\nclass C {\n  m() {}\n}\n";
        for path in ["a.js", "a.ts"] {
            assert_eq!(
                render(path, src),
                "suite describe('res') 1-11\n\
                 \x20 suite describe('.send(body)') 2-6\n\
                 \x20 case describe('.send(body)').it('a/b') 3-5\n\
                 \x20 case it.only('works') 8-10\n\
                 stmt describe('x') 13-15\n\
                 class C 17-19\n  method m 18-18\n",
                "{path}"
            );
        }
        let Outline::Entities { items, .. } = outline(Some(Language::JavaScript), src) else {
            panic!("no outline");
        };
        let json = item_json(&items[0]);
        assert_eq!(json["kind"], "suite");
        assert_eq!(json["name"], "describe('res')");
        assert!(json.get("display").is_none());
        let case = &json["members"][1];
        assert_eq!(case["kind"], "case");
        assert_eq!(
            case["name"],
            "describe('res').describe('%2Esend(body)').it('a%2Fb')"
        );
        assert_eq!(
            case["display"],
            "describe('res').describe('.send(body)').it('a/b')"
        );
        // The merge's kinds are untouched.
        assert_eq!(items[0].kind, EntityKind::Class);
        assert_eq!(items[0].members[1].kind, EntityKind::Method);
        assert_eq!(item_json(&items[2])["kind"], "class");
        assert!(item_json(&items[2]).get("display").is_none());
    }

    /// Rust enums, structs and dispatch functions list their variants,
    /// fields and arms; their range runs to their own closing brace.
    #[test]
    fn rust_members_nest_under_their_item() {
        let src = "enum Cmd {\n    A(a::Args),\n    B,\n}\n\nstruct S {\n    x: u8,\n}\n\nfn run(c: Cmd) -> u8 {\n    match c {\n        Cmd::A(_) => a(),\n        Cmd::B => b(),\n    }\n    0\n}\n\nfn g() {}\n";
        // A struct field is keyed `field <name>`, apart from a getter `x`.
        assert_eq!(
            render("a.rs", src),
            "type Cmd 1-4\n  method A 2-2\n  method B 3-3\ntype S 6-8\n  method field x 7-7\nfn run 10-16\n  method Cmd::A 12-12\n  method Cmd::B 13-13\nfn g 18-18\n"
        );
        // A method of an `impl` lists its arms after it and runs to its
        // own closing brace.
        let src = "impl A {\n    fn run(&self, c: Cmd) -> u8 {\n        match c {\n            Cmd::A => 1,\n            Cmd::B => 2,\n        }\n    }\n\n    fn g() {}\n}\n";
        assert_eq!(
            render("a.rs", src),
            "class A 1-10\n  method run 2-7\n  method run.Cmd::A 4-4\n  method run.Cmd::B 5-5\n  method g 9-9\n"
        );
        // Go types and their methods stay apart.
        let go = "package p\n\ntype T struct {\n\tx int\n}\n\nfunc (t T) M() {}\n";
        assert_eq!(
            render("a.go", go),
            "type T 3-5\n  type x 4-4\nmethod T.M 7-7\n"
        );
        let go = "package p\n\ntype I interface {\n\tio.Reader\n\tM()\n}\n\ntype E struct {\n}\n";
        assert_eq!(
            render("a.go", go),
            "type I 3-6\n  type Reader 4-4\n  type M 5-5\ntype E 8-9\n"
        );
    }

    #[test]
    fn line_index_counts_lines() {
        assert_eq!(LineIndex::new("").count, 0);
        assert_eq!(LineIndex::new("a").count, 1);
        assert_eq!(LineIndex::new("a\n").count, 1);
        assert_eq!(LineIndex::new("a\nb").count, 2);
    }

    #[test]
    fn unsupported_and_syntax_error() {
        assert_eq!(
            render("notes.txt", "a\nb\n"),
            "notes.txt: unsupported language, 2 lines (no outline)\n"
        );
        assert_eq!(
            render("a.py", "def f(:\n  pass\n"),
            "a.py: syntax error at line 1, 2 lines (no outline)\n"
        );
    }
}
